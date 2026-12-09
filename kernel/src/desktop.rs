// ============================================================
// Idle desktop
// ============================================================
//
// The compositor is serviced from syscall entry, which means the
// desktop froze as soon as the last userspace process exited.
//
// This loop takes over on the syscall HALT path:
//
//     - it sleeps in `hlt` and wakes on the periodic kernel tick
//     - once per tick it polls USB HID and services the compositor, so
//       the cursor, taskbar hover states and window controls keep working
//     - clicking the Start button starts a fresh Terminal
//
// The tick is what lets the desktop sleep at all: USB is polled rather
// than interrupt driven, so without a periodic wake-up an `hlt` would
// never read another USB report. PS/2 reports still wake it sooner.
//
// The kernel page table is already active again by the time this
// runs, so the dead process's memory has been handed back.
//
// ============================================================

/// Embedded applications the idle desktop can start.
pub static TERMINAL_ELF: &[u8] =
    include_bytes!("../../user/terminal/Terminal");

pub static EXPLORER_ELF: &[u8] =
    include_bytes!("../../user/explorer/Explorer");

pub static NOTEPAD_ELF: &[u8] =
    include_bytes!("../../user/notepad/Notepad");

pub static TETRIS_ELF: &[u8] =
    include_bytes!("../../user/tetris/Tetris");

pub static PICTURES_ELF: &[u8] =
    include_bytes!("../../user/pictures/Pictures");

pub static CONTROL_PANEL_ELF: &[u8] =
    include_bytes!("../../user/control/ControlPanel");

pub static SYSTEM_INFO_ELF: &[u8] =
    include_bytes!("../../user/sysinfo/SystemInfo");

pub static USB_DEBUG_ELF: &[u8] =
    include_bytes!("../../user/usbdebug/UsbDebug");

pub static BOOT_LOG_ELF: &[u8] =
    include_bytes!("../../user/bootlog/BootLog");

#[unsafe(no_mangle)]
pub extern "C" fn rhenium_desktop_idle() -> ! {
    crate::serial::write_str("DESKTOP: idle\n");

    // The syscall halt path arrives with interrupts disabled.
    crate::interrupts::enable();

    // Present the final state once: the exiting process may have owned
    // windows that were removed without a composite.
    {
        let mut wm_lock =
            crate::wm::WM.lock();

        if let Some(compositor) =
            wm_lock.as_mut()
        {
            compositor.draw();
        }
    }

    loop {
        // ----------------------------------------------------
        // Input
        // ----------------------------------------------------
        //
        // Service input on every wake-up. The APIC timer (with the PIT as a
        // fallback) guarantees a wake-up even when no PS/2 interrupt arrives,
        // because USB HID is polled and the xHCI driver leaves its interrupter
        // disabled. Servicing unconditionally also means a PS/2 report wakes
        // the loop even if the timer tick is unavailable.
        //
        // Interrupts are disabled while the input queues are touched: an IRQ
        // arriving in the middle of a poll would try to take the same locks.

        crate::interrupts::disable();

        crate::syscall::service_idle_input();

        crate::interrupts::enable();

        let launch =
            match crate::wm::WM.lock().as_mut() {
                Some(compositor) =>
                    compositor.take_launch_request(),

                None =>
                    None,
            };

        if let Some(request) = launch {
            let (name, elf) =
                match request {
                    crate::wm::compositor::LaunchRequest::Terminal => {
                        ("DESKTOP: launching terminal\n", TERMINAL_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::Explorer => {
                        ("DESKTOP: launching explorer\n", EXPLORER_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::Notepad => {
                        ("DESKTOP: launching notepad\n", NOTEPAD_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::Tetris => {
                        ("DESKTOP: launching tetris\n", TETRIS_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::Pictures => {
                        ("DESKTOP: launching pictures\n", PICTURES_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::ControlPanel => {
                        ("DESKTOP: launching control panel\n", CONTROL_PANEL_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::SystemInfo => {
                        ("DESKTOP: launching system info\n", SYSTEM_INFO_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::UsbDebug => {
                        ("DESKTOP: launching usb debug\n", USB_DEBUG_ELF)
                    }

                    crate::wm::compositor::LaunchRequest::BootLog => {
                        ("DESKTOP: launching boot log\n", BOOT_LOG_ELF)
                    }
                };

            crate::serial::write_str(
                name,
            );

            crate::launch_app::run(
                crate::cpu::gdt::init(),
                elf,
            );
        }

        // ----------------------------------------------------
        // Sleep
        // ----------------------------------------------------
        //
        // `hlt` until the next interrupt: the kernel tick within a
        // millisecond, or a PS/2 report sooner. No busy polling.

        unsafe {
            core::arch::asm!("hlt", options(nomem, nostack));
        }
    }
}
