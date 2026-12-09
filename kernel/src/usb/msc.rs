// ============================================================
// USB mass storage (Bulk-Only Transport)
// ============================================================
//
// A mass storage device exposes class 8 / subclass 6 (SCSI) / protocol 0x50
// (Bulk-Only Transport) with one bulk IN and one bulk OUT endpoint. Every
// command is a Command Block Wrapper on the OUT pipe, an optional data stage,
// and a Command Status Wrapper on the IN pipe:
//
//     CBW (31 bytes)  ->  data (IN or OUT, 0..dCBWDataTransferLength)
//                     ->  CSW (13 bytes)
//
// The SCSI commands implemented here are the ones a FAT volume needs:
// INQUIRY (identity), TEST UNIT READY, READ CAPACITY(10) and READ/WRITE(10)
// on 512-byte logical blocks. Sector access is synchronous: the driver waits
// for each transfer, so an endpoint ring only ever has one TRB in flight.
//
// Reference: USB Mass Storage Class Bulk-Only Transport 1.0, SCSI Primary
// Commands 4 (INQUIRY, REQUEST SENSE) and SCSI Block Commands 3 (READ/WRITE).
// ============================================================

use alloc::string::String;
use alloc::vec::Vec;

use crate::delay;
use crate::serial;
use crate::usb::device;
use crate::usb::dma::DmaBuffer;
use crate::usb::xhci::ring::TrbRing;
use crate::usb::xhci::{DeviceLocation, Error, Result, Xhci};

// ============================================================
// Protocol constants
// ============================================================

pub const INTERFACE_CLASS_MASS_STORAGE: u8 = 0x08;
pub const SUBCLASS_SCSI: u8 = 0x06;
pub const PROTOCOL_BULK_ONLY: u8 = 0x50;

/// "USBC" / "USBS" as little-endian words.
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;

const CBW_LENGTH: usize = 31;
const CSW_LENGTH: usize = 13;

/// Logical block size the filesystem driver uses.
pub const BLOCK_SIZE: usize = 512;

/// Data stage buffer size: eight blocks per transfer.
const DATA_LENGTH: usize = BLOCK_SIZE * 8;

/// How often TEST UNIT READY is retried while the drive spins up.
const READY_RETRIES: usize = 20;

const SCSI_TEST_UNIT_READY: u8 = 0x00;
const SCSI_REQUEST_SENSE: u8 = 0x03;
const SCSI_INQUIRY: u8 = 0x12;
const SCSI_READ_CAPACITY_10: u8 = 0x25;
const SCSI_READ_10: u8 = 0x28;
const SCSI_WRITE_10: u8 = 0x2A;
const SCSI_READ_CAPACITY_16: u8 = 0x9E;

/// Class-specific Bulk-Only Mass Storage Reset (BOT 3.1).
const BOT_RESET_REQUEST: u8 = 0xFF;

// ============================================================
// Interface descriptor
// ============================================================

/// The bulk-only interface of a configuration descriptor.
#[derive(Clone, Copy)]
pub struct StorageInterface {
    pub number: u8,
    pub in_address: u8,
    pub out_address: u8,
    pub in_max_packet: u16,
    pub out_max_packet: u16,
}

/// Find the mass storage interface and its two bulk endpoints.
pub fn find_interface(configuration: &[u8]) -> Option<StorageInterface> {
    let mut current = false;
    let mut info = StorageInterface {
        number: 0,
        in_address: 0,
        out_address: 0,
        in_max_packet: 0,
        out_max_packet: 0,
    };

    let mut offset = 0usize;

    while offset + 2 <= configuration.len() {
        let descriptor_length = configuration[offset] as usize;

        if descriptor_length < 2 || offset + descriptor_length > configuration.len() {
            break;
        }

        let descriptor_type = configuration[offset + 1];

        match descriptor_type {
            // Interface
            4 if descriptor_length >= 9 => {
                let class = configuration[offset + 5];
                let subclass = configuration[offset + 6];
                let protocol = configuration[offset + 7];
                let alternate = configuration[offset + 3];

                current = alternate == 0
                    && class == INTERFACE_CLASS_MASS_STORAGE
                    && subclass == SUBCLASS_SCSI
                    && protocol == PROTOCOL_BULK_ONLY;

                if current {
                    info.number = configuration[offset + 2];
                }
            }

            // Endpoint
            5 if descriptor_length >= 7 && current => {
                let address = configuration[offset + 2];
                let attributes = configuration[offset + 3];
                let max_packet = u16::from_le_bytes([
                    configuration[offset + 4],
                    configuration[offset + 5],
                ]) & 0x07FF;

                // Transfer type 2 is bulk.
                if attributes & 0x03 == 2 {
                    if address & 0x80 != 0 {
                        if info.in_address == 0 {
                            info.in_address = address;
                            info.in_max_packet = max_packet;
                        }
                    } else if info.out_address == 0 {
                        info.out_address = address;
                        info.out_max_packet = max_packet;
                    }
                }
            }

            _ => {}
        }

        offset += descriptor_length;
    }

    if info.in_address == 0 || info.out_address == 0 {
        return None;
    }

    if info.in_max_packet == 0 || info.out_max_packet == 0 {
        return None;
    }

    Some(info)
}

// ============================================================
// Device state
// ============================================================

pub struct MscDevice {
    pub slot: u8,
    pub port: u8,
    pub route: u32,
    pub interface: u8,
    in_address: u8,
    out_address: u8,
    in_dci: u8,
    out_dci: u8,
    in_ring: TrbRing,
    out_ring: TrbRing,
    /// Data stage buffer (CBW/CSW use the small command/status buffers).
    data: DmaBuffer,
    command: DmaBuffer,
    status: DmaBuffer,
    tag: u32,
    pub block_count: u64,
    pub block_size: u32,
    vendor: String,
    product: String,
}

impl MscDevice {
    /// Configure the bulk pipes and probe the drive.
    pub fn new(
        xhci: &mut Xhci,
        slot: u8,
        location: DeviceLocation,
        info: &StorageInterface,
    ) -> Option<Self> {
        let out_dci = (info.out_address & 0x0F) as u8 * 2;
        let in_dci = (info.in_address & 0x0F) as u8 * 2 + 1;

        let out_ring = TrbRing::new()?;
        let in_ring = TrbRing::new()?;

        if let Err(error) = xhci.configure_bulk(
            slot,
            out_dci,
            info.out_max_packet,
            false,
            out_ring.physical(),
        ) {
            device::log_error("Configure bulk OUT", error);
            return None;
        }

        if let Err(error) = xhci.configure_bulk(
            slot,
            in_dci,
            info.in_max_packet,
            true,
            in_ring.physical(),
        ) {
            device::log_error("Configure bulk IN", error);
            return None;
        }

        let data = DmaBuffer::new(DATA_LENGTH, 64)?;
        let command = DmaBuffer::new(64, 64)?;
        let status = DmaBuffer::new(64, 64)?;

        let mut device = Self {
            slot,
            port: location.root_port,
            route: location.route,
            interface: info.number,
            in_address: info.in_address,
            out_address: info.out_address,
            in_dci,
            out_dci,
            in_ring,
            out_ring,
            data,
            command,
            status,
            tag: 0,
            block_count: 0,
            block_size: BLOCK_SIZE as u32,
            vendor: String::new(),
            product: String::new(),
        };

        if !device.probe(xhci) {
            serial::write_str("USB: mass storage probe failed\n");

            crate::usb::log_storage_error(
                "mass storage probe failed: TEST UNIT READY / INQUIRY / READ CAPACITY",
            );

            return None;
        }

        Some(device)
    }

    // --------------------------------------------------------
    // SCSI commands
    // --------------------------------------------------------

    /// Identify the drive and learn its geometry.
    fn probe(&mut self, xhci: &mut Xhci) -> bool {
        let mut ready = false;

        for attempt in 0..READY_RETRIES {
            let cdb = [SCSI_TEST_UNIT_READY, 0, 0, 0, 0, 0];

            if self.command(xhci, &cdb, 0, true).is_ok() {
                ready = true;
                break;
            }

            // A drive that has just been powered on answers NOT READY until
            // its medium is up; a REQUEST SENSE clears the condition.
            self.request_sense(xhci);

            delay::delay_ms(50);

            if attempt == READY_RETRIES - 1 {
                break;
            }
        }

        if !ready {
            return false;
        }

        self.inquiry(xhci);
        self.read_capacity(xhci)
    }

    fn inquiry(&mut self, xhci: &mut Xhci) {
        let cdb = [SCSI_INQUIRY, 0, 0, 0, 36, 0];

        let Ok(actual) = self.command(xhci, &cdb, 36, true) else {
            return;
        };

        if actual < 36 {
            return;
        }

        let mut data = [0u8; 36];
        self.data.read_bytes(0, &mut data);

        self.vendor = trim_ascii(&data[8..16]);
        self.product = trim_ascii(&data[16..32]);
    }

    fn read_capacity(&mut self, xhci: &mut Xhci) -> bool {
        let cdb = [SCSI_READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0];

        let Ok(actual) = self.command(xhci, &cdb, 8, true) else {
            return false;
        };

        if actual < 8 {
            return false;
        }

        let mut data = [0u8; 8];
        self.data.read_bytes(0, &mut data);

        let last_lba = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let block_size = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);

        // A READ CAPACITY(10) of 0xFFFFFFFF means "ask again with (16)".
        if last_lba == u32::MAX {
            return self.read_capacity_16(xhci);
        }

        self.block_count = last_lba as u64 + 1;
        self.block_size = block_size;

        self.log_geometry();

        true
    }

    /// READ CAPACITY(16) for media larger than 2 TiB, where the (10) form
    /// saturates at 0xFFFFFFFF.
    fn read_capacity_16(&mut self, xhci: &mut Xhci) -> bool {
        let mut cdb = [0u8; 16];
        cdb[0] = SCSI_READ_CAPACITY_16;
        cdb[1] = 0x10; // SERVICE ACTION(16) = READ CAPACITY(16).
        cdb[13] = 32; // Allocation length: the full 32-byte parameter data.

        let Ok(actual) = self.command(xhci, &cdb, 32, true) else {
            return false;
        };

        if actual < 32 {
            return false;
        }

        let mut data = [0u8; 32];
        self.data.read_bytes(0, &mut data);

        let last_lba = u64::from_be_bytes([
            data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
        ]);
        let block_size =
            u32::from_be_bytes([data[8], data[9], data[10], data[11]]);

        self.block_count = last_lba.saturating_add(1);
        self.block_size = block_size;

        self.log_geometry();

        true
    }

    /// INQUIRY vendor string.
    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    /// INQUIRY product string.
    pub fn product(&self) -> &str {
        &self.product
    }

    /// Logical block size reported by READ CAPACITY.
    pub fn block_size(&self) -> u32 {
        self.block_size
    }

    fn log_geometry(&self) {
        serial::write_str("USB: mass storage ");
        serial::write_str(&self.vendor);
        serial::write_str(" ");
        serial::write_str(&self.product);
        serial::write_str(" blocks=");
        serial::write_usize(self.block_count as usize);
        serial::write_str(" block_size=");
        serial::write_usize(self.block_size as usize);
        serial::write_str("\n");
    }

    fn request_sense(&mut self, xhci: &mut Xhci) {
        let cdb = [SCSI_REQUEST_SENSE, 0, 0, 0, 18, 0];

        let _ = self.command(xhci, &cdb, 18, true);
    }

    // --------------------------------------------------------
    // Block access
    // --------------------------------------------------------

    /// Read `count` logical blocks starting at `lba` into `out`.
    pub fn read_blocks(
        &mut self,
        xhci: &mut Xhci,
        lba: u64,
        count: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        let mut done = 0usize;

        while done < count {
            let chunk = (count - done).min(DATA_LENGTH / BLOCK_SIZE);

            let mut cdb = [0u8; 10];
            cdb[0] = SCSI_READ_10;
            cdb[2] = (((lba + done as u64) >> 24) & 0xFF) as u8;
            cdb[3] = (((lba + done as u64) >> 16) & 0xFF) as u8;
            cdb[4] = (((lba + done as u64) >> 8) & 0xFF) as u8;
            cdb[5] = ((lba + done as u64) & 0xFF) as u8;
            cdb[7] = ((chunk >> 8) & 0xFF) as u8;
            cdb[8] = (chunk & 0xFF) as u8;

            let length = chunk * BLOCK_SIZE;

            let actual = self.command(xhci, &cdb, length, true)?;

            self.data.read_bytes(0, &mut out[done * BLOCK_SIZE..done * BLOCK_SIZE + actual]);

            if actual < length {
                return Ok((done * BLOCK_SIZE) + actual);
            }

            done += chunk;
        }

        Ok(done * BLOCK_SIZE)
    }

    /// Write `data` (a whole number of blocks) starting at `lba`.
    pub fn write_blocks(
        &mut self,
        xhci: &mut Xhci,
        lba: u64,
        data: &[u8],
    ) -> Result<usize> {
        let mut done = 0usize;
        let blocks = data.len() / BLOCK_SIZE;

        while done < blocks {
            let chunk = (blocks - done).min(DATA_LENGTH / BLOCK_SIZE);

            let mut cdb = [0u8; 10];
            cdb[0] = SCSI_WRITE_10;
            cdb[2] = (((lba + done as u64) >> 24) & 0xFF) as u8;
            cdb[3] = (((lba + done as u64) >> 16) & 0xFF) as u8;
            cdb[4] = (((lba + done as u64) >> 8) & 0xFF) as u8;
            cdb[5] = ((lba + done as u64) & 0xFF) as u8;
            cdb[7] = ((chunk >> 8) & 0xFF) as u8;
            cdb[8] = (chunk & 0xFF) as u8;

            let length = chunk * BLOCK_SIZE;

            self.data.write_bytes(
                0,
                &data[done * BLOCK_SIZE..done * BLOCK_SIZE + length],
            );

            self.command(xhci, &cdb, length, false)?;

            done += chunk;
        }

        Ok(done * BLOCK_SIZE)
    }

    // --------------------------------------------------------
    // Bulk-Only Transport
    // --------------------------------------------------------

    /// Run one bulk-only command: CBW, optional data stage, CSW.
    ///
    /// Returns the number of data bytes transferred. `direction_in` selects
    /// the data direction; the CSW always comes back on the IN pipe.
    fn command(
        &mut self,
        xhci: &mut Xhci,
        cdb: &[u8],
        data_length: usize,
        direction_in: bool,
    ) -> Result<usize> {
        let length = cdb.len().min(16);

        self.tag = self.tag.wrapping_add(1).max(1);

        let mut cbw = [0u8; CBW_LENGTH];
        cbw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        cbw[4..8].copy_from_slice(&self.tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(data_length as u32).to_le_bytes());
        cbw[12] = if direction_in { 0x80 } else { 0x00 };
        cbw[13] = 0; // Logical unit number.
        cbw[14] = length as u8;
        cbw[15..15 + length].copy_from_slice(&cdb[..length]);

        self.command.write_bytes(0, &cbw);

        let command_address = self.command.physical();
        let command_size = self.command.size();

        if let Err(error) = self.bulk(xhci, false, command_address, command_size, CBW_LENGTH) {
            self.recover(xhci, error);
            return Err(error);
        }

        let mut actual = 0usize;

        if data_length > 0 {
            let data_address = self.data.physical();
            let data_size = self.data.size();

            match self.bulk(xhci, direction_in, data_address, data_size, data_length) {
                Ok(transferred) => actual = transferred,
                Err(error) => {
                    self.recover(xhci, error);
                    return Err(error);
                }
            }
        }

        let status_address = self.status.physical();
        let status_size = self.status.size();

        if let Err(error) = self.bulk(xhci, true, status_address, status_size, CSW_LENGTH) {
            self.recover(xhci, error);
            return Err(error);
        }

        let mut csw = [0u8; CSW_LENGTH];
        self.status.read_bytes(0, &mut csw);

        let signature = u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]);
        let tag = u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]);
        let residue = u32::from_le_bytes([csw[8], csw[9], csw[10], csw[11]]);
        let status = csw[12];

        if signature != CSW_SIGNATURE || tag != self.tag {
            serial::write_str("USB: mass storage bad CSW\n");

            crate::usb::log_storage_error(
                "BOT: invalid command status wrapper (bad signature or tag)",
            );

            let error = Error::Transfer(0);
            self.recover(xhci, error);

            return Err(error);
        }

        if status != 0 {
            // 1: command failed, 2: phase error. Both need reset recovery
            // before the next command.
            let error = Error::Transfer(status);

            crate::usb::log_storage_error(if status == 1 {
                "BOT: SCSI command failed (CSW status 1)"
            } else {
                "BOT: SCSI phase error (CSW status 2)"
            });

            self.recover(xhci, error);

            return Err(error);
        }

        let _ = residue;

        if direction_in && data_length > 0 {
            return Ok(actual);
        }

        Ok(data_length.saturating_sub(residue as usize))
    }

    fn bulk(
        &mut self,
        xhci: &mut Xhci,
        direction_in: bool,
        buffer: u64,
        buffer_size: usize,
        length: usize,
    ) -> Result<usize> {
        let slot = self.slot;

        if direction_in {
            let dci = self.in_dci;
            let ring = &mut self.in_ring;

            xhci.bulk_transfer(slot, dci, ring, buffer, buffer_size, length, true)
        } else {
            let dci = self.out_dci;
            let ring = &mut self.out_ring;

            xhci.bulk_transfer(slot, dci, ring, buffer, buffer_size, length, false)
        }
    }

    /// Reset recovery (BOT 5.3.4).
    ///
    /// The order is fixed by the specification: issue the class-specific
    /// Bulk-Only Mass Storage Reset to the interface, then clear the halt
    /// condition on both bulk pipes. The xHCI endpoint reset/rewind is done
    /// between the two so the host-side rings match the device.
    fn recover(&mut self, xhci: &mut Xhci, error: Error) {
        serial::write_str("USB: mass storage command failed: ");
        serial::write_str(error.name());
        serial::write_str("\n");

        crate::usb::log_storage_error_line(
            "BOT: transfer failed",
            error.name(),
        );

        // 1. Bulk-Only Mass Storage Reset: class request to the interface.
        let reset = device::setup(
            0x21,
            BOT_RESET_REQUEST,
            0,
            self.interface as u16,
            0,
        );
        let _ = xhci.control(self.slot, reset, None);

        // 2. Reset the controller-side endpoints and rewind their rings so
        //    the host and device start a new bulk transaction at DATA0.
        let in_dci = self.in_dci;
        let out_dci = self.out_dci;

        for dci in [in_dci, out_dci] {
            let ring = if dci == in_dci {
                &mut self.in_ring
            } else {
                &mut self.out_ring
            };

            let _ = xhci.recover_endpoint(self.slot, dci, ring);
        }

        // 3. CLEAR_FEATURE(ENDPOINT_HALT) on both endpoints resets the
        //    device-side data toggle.
        for address in [self.in_address, self.out_address] {
            let request = device::setup(0x02, 0x01, 0, address as u16, 0);
            let _ = xhci.control(self.slot, request, None);
        }
    }
}

// ============================================================
// Enumeration
// ============================================================

/// Bring up the mass storage interface in a configuration descriptor.
pub fn enumerate(
    xhci: &mut Xhci,
    slot: u8,
    location: DeviceLocation,
    configuration: &[u8],
) -> Vec<MscDevice> {
    let Some(info) = find_interface(configuration) else {
        return Vec::new();
    };

    serial::write_str("USB: mass storage interface=");
    serial::write_usize(info.number as usize);
    serial::write_str(" in=");
    serial::write_hex(info.in_address as u64);
    serial::write_str(" out=");
    serial::write_hex(info.out_address as u64);
    serial::write_str(" maxpacket=");
    serial::write_usize(info.in_max_packet as usize);
    serial::write_str("/");
    serial::write_usize(info.out_max_packet as usize);
    serial::write_str("\n");

    match MscDevice::new(xhci, slot, location, &info) {
        Some(device) => {
            serial::write_str("USB: mass storage ready on port ");
            serial::write_usize(location.root_port as usize);
            serial::write_str(" route=");
            serial::write_hex(location.route as u64);
            serial::write_str("\n");

            alloc::vec![device]
        }

        None => Vec::new(),
    }
}

// ============================================================
// Helpers
// ============================================================

/// Trim trailing spaces and NULs from an INQUIRY string field.
fn trim_ascii(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != b' ' && *byte != 0)
        .map(|index| index + 1)
        .unwrap_or(0);

    let mut text = String::new();

    for byte in &bytes[..end] {
        text.push(*byte as char);
    }

    text
}
