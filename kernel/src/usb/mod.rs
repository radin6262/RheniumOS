#![allow(dead_code)]

// ============================================================
// USB subsystem
// ============================================================
//
// Layers:
//
//     crate::usb::pci      find xHCI controllers and map their BARs
//     crate::usb::xhci     controller, rings, ports, slots, transfers
//     crate::usb::hid      HID boot enumeration and report polling
//     crate::usb::keyboard HID usage -> crate::input::Key decoding
//
// Every xHCI controller found on the PCI bus is driven independently. The
// driver runs in polled mode: crate::usb::poll() is called from the syscall
// entry path, drains each controller's event ring, decodes completed HID
// reports and re-arms one interrupt transfer per device. Decoded input is
// pushed into the same crate::input queues used by the PS/2 driver, so the
// compositor and applications do not know which backend produced an event.
// ============================================================

pub mod device;
pub mod dma;
pub mod hid;
pub mod hub;
pub mod keyboard;
pub mod msc;
pub mod pci;
pub mod report;
pub mod xhci;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, Ordering};

use spin::Mutex;

use crate::serial;

use hid::{HidDevice, HidKind};
use msc::MscDevice;
use xhci::trb::{Trb, TRB_PORT_STATUS_CHANGE, TRB_TRANSFER_EVENT};
use xhci::Xhci;

// ============================================================
// Global state
// ============================================================

/// One xHCI controller with the devices it owns.
struct ControllerState {
    xhci: Xhci,
    devices: Vec<HidDevice>,
    storage: Vec<MscDevice>,
    /// Every slot owned by this controller, with the root port it belongs to.
    slots: Vec<(u8, u8)>,
    /// Ports whose status changed and that need to be re-examined.
    rescan: [bool; 256],
}

struct UsbState {
    controllers: Vec<ControllerState>,
}

static USB_STATE: Mutex<Option<UsbState>> = Mutex::new(None);
static INITIALIZED: AtomicBool = AtomicBool::new(false);

// ============================================================
// Storage error log
// ============================================================
//
// Every bulk-only transport and SCSI failure is kept here so the USB
// debug application can show what went wrong during this boot. The
// serial log already carries the same lines; this copy exists because
// userspace cannot read the serial port.

/// Longest retained error text.
const STORAGE_ERROR_CAPACITY: usize = 8 * 1024;

static STORAGE_ERRORS: Mutex<Option<String>> = Mutex::new(None);

fn append_storage_error(line: &str) {
    let mut guard = STORAGE_ERRORS.lock();

    let log = guard.get_or_insert_with(String::new);

    // Keep the newest lines when the log would grow past its bound.
    if log.len() + line.len() + 1 > STORAGE_ERROR_CAPACITY {
        let excess = log.len() + line.len() + 1 - STORAGE_ERROR_CAPACITY;

        let cut = log
            .char_indices()
            .map(|(index, _)| index)
            .find(|index| *index >= excess)
            .unwrap_or(log.len());

        log.drain(..cut);
    }

    log.push_str(line);
    log.push('\n');
}

/// Record one USB mass storage error.
pub fn log_storage_error(message: &str) {
    append_storage_error(message);
}

/// Record one USB mass storage error with a detail from the driver.
pub fn log_storage_error_line(prefix: &str, detail: &str) {
    let line = alloc::format!("{}: {}", prefix, detail);

    append_storage_error(&line);
}

/// Record why a mass storage device could not be used.
pub fn log_storage_unsupported(reason: &str) {
    let line = alloc::format!("mass storage unsupported: {}", reason);

    append_storage_error(&line);
}

// ============================================================
// Initialization
// ============================================================

pub fn init() {
    if INITIALIZED.load(Ordering::Acquire) {
        return;
    }

    let Some(state) = initialize() else {
        return;
    };

            let (keyboards, mice, storage, controllers) = state.counts();

    state.refresh_presence();

    *USB_STATE.lock() = Some(state);
    INITIALIZED.store(true, Ordering::Release);

    serial::write_str("USB: subsystem initialized, keyboards=");
    serial::write_usize(keyboards);
    serial::write_str(" mice=");
    serial::write_usize(mice);
    serial::write_str(" storage=");
    serial::write_usize(storage);
    serial::write_str(" controllers=");
    serial::write_usize(controllers);
    serial::write_str("\n");
}

fn initialize() -> Option<UsbState> {
    let discovered = pci::find_all_xhci();

    if discovered.is_empty() {
        serial::write_str("USB: no xHCI controller found\n");
        return None;
    }

    serial::write_str("USB: xHCI controllers found=");
    serial::write_usize(discovered.len());
    serial::write_str("\n");

    let mut controllers = Vec::new();

    for controller_pci in discovered.iter() {
        serial::write_str("USB: xHCI controller at ");
        serial::write_usize(controller_pci.bus as usize);
        serial::write_str(":");
        serial::write_usize(controller_pci.device as usize);
        serial::write_str(".");
        serial::write_usize(controller_pci.function as usize);
        serial::write_str(" BAR0=");
        serial::write_hex(controller_pci.mmio_base as u64);
        serial::write_str("\n");

        let controller = match Xhci::new(controller_pci) {
            Ok(controller) => controller,
            Err(error) => {
                serial::write_str("USB: xHCI initialization failed: ");
                serial::write_str(error.name());
                serial::write_str("\n");
                continue;
            }
        };

        controllers.push(ControllerState::bring_up(controller));
    }

    if controllers.is_empty() {
        return None;
    }

    Some(UsbState {
        controllers,
    })
}

// ============================================================
// Polling
// ============================================================

pub fn poll() {
    if !INITIALIZED.load(Ordering::Acquire) {
        return;
    }

    let mut guard = USB_STATE.lock();

    if let Some(state) = guard.as_mut() {
        state.poll();
    }
}

// ============================================================
// Storage access
// ============================================================
//
// The filesystem driver reaches the first mass storage drive through these
// helpers. They take the USB lock for the duration of the transfer, so the
// polled driver and a sector read never interleave on the same rings.

/// True once at least one mass storage drive is attached.
pub fn storage_present() -> bool {
    let guard = USB_STATE.lock();

    guard
        .as_ref()
        .map(|state| state.controllers.iter().any(|c| !c.storage.is_empty()))
        .unwrap_or(false)
}

/// Number of 512-byte blocks on the first storage drive.
pub fn storage_blocks() -> Option<u64> {
    let guard = USB_STATE.lock();

    let state = guard.as_ref()?;

    for controller in state.controllers.iter() {
        if let Some(device) = controller.storage.first() {
            return Some(device.block_count);
        }
    }

    None
}

/// Read `count` 512-byte blocks starting at `lba` into `out`.
pub fn read_sectors(lba: u64, count: usize, out: &mut [u8]) -> bool {
    if out.len() < count * msc::BLOCK_SIZE {
        return false;
    }

    let mut guard = USB_STATE.lock();

    let Some(state) = guard.as_mut() else {
        return false;
    };

    for controller in state.controllers.iter_mut() {
        let ControllerState { xhci, storage, .. } = controller;

        if let Some(device) = storage.first_mut() {
            return device.read_blocks(xhci, lba, count, out).is_ok();
        }
    }

    false
}

/// Write whole 512-byte blocks starting at `lba` from `data`.
pub fn write_sectors(lba: u64, data: &[u8]) -> bool {
    if data.is_empty() || data.len() % msc::BLOCK_SIZE != 0 {
        return false;
    }

    let mut guard = USB_STATE.lock();

    let Some(state) = guard.as_mut() else {
        return false;
    };

    for controller in state.controllers.iter_mut() {
        let ControllerState { xhci, storage, .. } = controller;

        if let Some(device) = storage.first_mut() {
            return device.write_blocks(xhci, lba, data).is_ok();
        }
    }

    false
}

// ============================================================
// Diagnostic report
// ============================================================

/// Write a text report of every USB mass storage drive, its filesystem,
/// whether the OS supports it, and the storage errors of this boot.
///
/// Returns the number of bytes written, cut on a line boundary when the
/// buffer is too small for the whole report.
pub fn storage_report(buffer: &mut [u8]) -> usize {
    let mut report = String::new();

    let _ = writeln!(report, "USB MASS STORAGE REPORT");
    let _ = writeln!(report, "=====================");

    // --------------------------------------------------------
    // Drives. The USB lock is held only while the device list is read.
    // --------------------------------------------------------

    let mut drives = 0usize;
    let mut controllers = 0usize;

    {
        let guard = USB_STATE.lock();

        if let Some(state) = guard.as_ref() {
            controllers = state.controllers.len();

            let mut index = 0usize;

            for controller in state.controllers.iter() {
                for device in controller.storage.iter() {
                    index += 1;
                    drives += 1;

                    let _ = writeln!(report, "");
                    let _ = writeln!(report, "DRIVE {}", index);
                    let _ = writeln!(report, "  port      = {}", device.port);
                    let _ = writeln!(report, "  route     = 0x{:X}", device.route);
                    let _ = writeln!(report, "  vendor    = {}", device.vendor());
                    let _ = writeln!(report, "  product   = {}", device.product());
                    let _ = writeln!(report, "  blocks    = 0x{:X}", device.block_count);
                    let _ = writeln!(report, "  block size= {} bytes", device.block_size());
                    let _ = writeln!(
                        report,
                        "  size      = {} MiB",
                        device
                            .block_count
                            .saturating_mul(device.block_size() as u64)
                            / (1024 * 1024)
                    );
                    let _ = writeln!(report, "  protocol  = BOT / SCSI (bulk-only)");
                }
            }
        }
    }

    let _ = writeln!(report, "");
    let _ = writeln!(report, "xHCI controllers = {}", controllers);
    let _ = writeln!(report, "storage drives   = {}", drives);

    // --------------------------------------------------------
    // Filesystem
    // --------------------------------------------------------

    let volume = crate::fs::usb_volume_info();

    let _ = writeln!(report, "");
    let _ = writeln!(report, "FILESYSTEM");

    match volume.as_ref() {
        Some(info) => {
            let _ = writeln!(report, "  mounted  = yes");
            let _ = writeln!(report, "  type     = {}", info.fat_type);
            let _ = writeln!(report, "  base LBA = 0x{:X}", info.base_lba);
        }

        None => {
            let _ = writeln!(report, "  mounted  = no");
            let _ = writeln!(report, "  type     = none (no FAT volume found)");
        }
    }

    // --------------------------------------------------------
    // Verdict
    // --------------------------------------------------------

    let _ = writeln!(report, "");

    if drives == 0 {
        let _ = writeln!(report, "RESULT: no USB mass storage drive attached");
    } else if volume.is_some() {
        let _ = writeln!(report, "RESULT: {} drive(s) SUPPORTED, USB: is mounted", drives);
    } else {
        let _ = writeln!(
            report,
            "RESULT: {} drive(s) found, UNSUPPORTED (no readable FAT volume)",
            drives
        );
    }

    // --------------------------------------------------------
    // Errors
    // --------------------------------------------------------

    let _ = writeln!(report, "");
    let _ = writeln!(report, "BOT / SCSI / MASS STORAGE ERRORS");

    let errors = STORAGE_ERRORS.lock().clone().unwrap_or_default();

    if errors.is_empty() {
        let _ = writeln!(report, "  none this boot");
    } else {
        for line in errors.lines() {
            let _ = writeln!(report, "  {}", line);
        }
    }

    let bytes = report.as_bytes();

    let count = truncate_on_line(bytes, buffer.len());

    buffer[..count].copy_from_slice(&bytes[..count]);

    count
}

/// Length of the longest prefix of `bytes` that fits in `limit` and ends
/// on a line boundary.
fn truncate_on_line(bytes: &[u8], limit: usize) -> usize {
    if bytes.len() <= limit {
        return bytes.len();
    }

    match bytes[..limit].iter().rposition(|byte| *byte == b'\n') {
        Some(position) => position + 1,

        None => limit,
    }
}

impl UsbState {
    fn poll(&mut self) {
        for controller in self.controllers.iter_mut() {
            controller.poll();
        }

        // Presence is global: a USB keyboard on any controller is enough.
        self.refresh_presence();
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        let mut keyboards = 0;
        let mut mice = 0;
        let mut storage = 0;

        for controller in self.controllers.iter() {
            for device in controller.devices.iter() {
                match device.kind {
                    HidKind::Keyboard => keyboards += 1,
                    HidKind::Mouse => mice += 1,
                }
            }

            storage += controller.storage.len();
        }

        (keyboards, mice, storage, self.controllers.len())
    }

    fn refresh_presence(&self) {
        let usb_keyboard = self
            .controllers
            .iter()
            .flat_map(|controller| controller.devices.iter())
            .any(|device| device.kind == HidKind::Keyboard);

        let usb_mouse = self
            .controllers
            .iter()
            .flat_map(|controller| controller.devices.iter())
            .any(|device| device.kind == HidKind::Mouse);

        crate::input::set_keyboard_present(
            usb_keyboard || crate::input::ps2::has_keyboard(),
        );

        crate::input::set_mouse_present(usb_mouse || crate::input::ps2::has_mouse());
    }
}

impl ControllerState {
    /// Scan the controller's root ports and enumerate every HID device.
    fn bring_up(xhci: Xhci) -> Self {
        let mut state = Self {
            xhci,
            devices: Vec::new(),
            storage: Vec::new(),
            slots: Vec::new(),
            rescan: [false; 256],
        };

        for port in 1..=state.xhci.max_ports() {
            if !state.xhci.port_connected(port) {
                continue;
            }

            let usb3 = state.xhci.is_usb3_port(port);

            serial::write_str("USB: port ");
            serial::write_usize(port as usize);
            serial::write_str(" connected (");
            serial::write_str(if usb3 {
                "USB3"
            } else if state.xhci.is_usb2_port(port) {
                "USB2"
            } else {
                "unknown"
            });
            serial::write_str(") PORTSC=");
            serial::write_hex(state.xhci.port_debug(port) as u64);
            serial::write_str("\n");

            let speed = match state.xhci.reset_port(port, usb3) {
                Ok(speed) => speed,
                Err(error) => {
                    serial::write_str("USB: port ");
                    serial::write_usize(port as usize);
                    serial::write_str(" reset failed: ");
                    serial::write_str(error.name());
                    serial::write_str("\n");
                    continue;
                }
            };

            serial::write_str("USB: port ");
            serial::write_usize(port as usize);
            serial::write_str(" ready, speed=");
            serial::write_usize(speed as usize);
            serial::write_str("\n");

            let result = device::attach_root(&mut state.xhci, port, speed);

            state.register(result, port);
        }

        state
    }

    /// Record slots and HID interfaces, or release a slot whose device this
    /// driver cannot use (for example a storage stick).
    fn register(&mut self, result: device::Enumerated, port: u8) {
        if !result.is_hub && result.is_empty() {
            for slot in result.slots {
                self.xhci.disable_slot(slot);
            }

            return;
        }

        for slot in result.slots {
            self.slots.push((slot, port));
        }

        self.devices.extend(result.devices);
        self.storage.extend(result.storage);
    }

    fn poll(&mut self) {
        loop {
            let Some(event) = self.xhci.pop_event() else {
                break;
            };

            self.handle_event(event);
        }

        self.process_rescans();
        self.rearm();
    }

    fn handle_event(&mut self, event: Trb) {
        match event.trb_type() {
            TRB_TRANSFER_EVENT => {
                let slot = event.slot_id();
                let dci = event.endpoint_id();

                for device in self.devices.iter_mut() {
                    if device.slot != slot || device.dci != dci {
                        continue;
                    }

                    if device.in_flight == Some(event.event_pointer()) {
                        device.complete(event);
                    } else {
                        // A completion for a transfer this driver no longer
                        // tracks. Drop it so the endpoint can be re-armed.
                        device.in_flight = None;
                    }

                    break;
                }
            }

            TRB_PORT_STATUS_CHANGE => {
                let port = event.port_id();

                if port != 0 {
                    self.rescan[port as usize] = true;
                }
            }

            _ => {}
        }
    }

    /// Bring newly attached devices up and release devices that disappeared.
    fn process_rescans(&mut self) {
        for port in 1..=self.xhci.max_ports() {
            if !self.rescan[port as usize] {
                continue;
            }

            self.rescan[port as usize] = false;

            if !self.xhci.port_connected(port) {
                self.remove_port(port);
                continue;
            }

            if self.slots.iter().any(|(_, root_port)| *root_port == port) {
                // The port already has a device tree this driver owns.
                // Ignore the duplicate change notification.
                continue;
            }

            let usb3 = self.xhci.is_usb3_port(port);

            serial::write_str("USB: new device on port ");
            serial::write_usize(port as usize);
            serial::write_str("\n");

            let speed = match self.xhci.reset_port(port, usb3) {
                Ok(speed) => speed,
                Err(error) => {
                    serial::write_str("USB: hotplug port reset failed: ");
                    serial::write_str(error.name());
                    serial::write_str("\n");
                    continue;
                }
            };

            let result = device::attach_root(&mut self.xhci, port, speed);

            self.register(result, port);
        }
    }

    fn remove_port(&mut self, port: u8) {
        let mut removed_slots = Vec::new();

        let mut index = 0;

        while index < self.slots.len() {
            if self.slots[index].1 == port {
                removed_slots.push(self.slots[index].0);
                self.slots.remove(index);
            } else {
                index += 1;
            }
        }

        self.devices.retain(|device| device.port != port);
        self.storage.retain(|device| device.port != port);

        // Children were allocated after their hub, so disable in reverse
        // order: endpoints first, hub slot last.
        for slot in removed_slots.iter().rev() {
            // Best effort: the device may already be gone from the bus.
            self.xhci.disable_slot(*slot);
        }

        if !removed_slots.is_empty() {
            serial::write_str("USB: device removed from port ");
            serial::write_usize(port as usize);
            serial::write_str("\n");
        }
    }

    fn rearm(&mut self) {
        let controller = &mut self.xhci;

        for device in self.devices.iter_mut() {
            if device.in_flight.is_some() {
                continue;
            }

            if let Err(error) = device.queue(controller) {
                serial::write_str("USB: failed to re-arm interrupt endpoint: ");
                serial::write_str(error.name());
                serial::write_str("\n");
            }
        }
    }
}
