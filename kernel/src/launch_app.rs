#![no_std]

use crate::{
    process,
    user,
};

// ============================================================
// Application spawning
// ============================================================
//
// Every application runs in its own Ring 3 process with its own
// address space. The process manager schedules several of them
// alongside each other, so an application can be started while
// another one is already on screen.
//
// `spawn` builds a Ready process and returns its PID. It does not
// switch to it: the caller keeps running, and the scheduler picks
// the new process up on the next yield.

/// Load an embedded ELF into a fresh address space and create a
/// Ready process for it.
///
/// Returns the PID, or `None` when the ELF cannot be loaded.
pub fn spawn(
    elf: &[u8],
) -> Option<u64> {
    // ========================================================
    // Process manager
    // ========================================================

    process::init();

    // ========================================================
    // Address space
    // ========================================================
    //
    // Created while the kernel mapping is still reachable: user
    // address spaces copy the kernel mappings, so the kernel heap
    // stays available for later process creation.

    let mut user_space =
        user::UserAddressSpace::new();

    // ========================================================
    // Load the ELF
    // ========================================================

    let loaded =
        match crate::elf::load_elf(
            elf,
            &mut user_space,
        ) {
            Ok(loaded) => loaded,

            Err(error) => {
                crate::serial::write_str(
                    "LAUNCH: load_elf FAILED: ",
                );

                match error {
                    crate::elf::ElfError::ParseError(
                        message,
                    ) => {
                        crate::serial::write_str(
                            message,
                        );
                    }

                    crate::elf::ElfError::InvalidFormat(
                        message,
                    ) => {
                        crate::serial::write_str(
                            message,
                        );
                    }

                    crate::elf::ElfError::AllocationFailed => {
                        crate::serial::write_str(
                            "allocation failed",
                        );
                    }
                }

                crate::serial::write_str("\n");

                return None;
            }
        };

    // ========================================================
    // User stack
    // ========================================================

    user_space.map_user_stack(
        user::address_space::USER_STACK_ADDRESS,
    );

    // ========================================================
    // Create the process
    // ========================================================

    let selectors =
        crate::cpu::gdt::init();

    let pid =
        process::create_elf_process(
            user_space,
            loaded.entry_point,
            selectors,
        );

    crate::serial::write_str(
        "LAUNCH: process ready pid=",
    );

    crate::serial::write_usize(
        pid as usize,
    );

    crate::serial::write_str(
        " entry=",
    );

    crate::serial::write_hex(
        loaded.entry_point,
    );

    crate::serial::write_str("\n");

    Some(pid)
}

/// Start the application named by a Start menu or taskbar request.
pub fn spawn_request(
    request: crate::wm::compositor::LaunchRequest,
) -> Option<u64> {
    let (
        name,
        elf,
    ) =
        match request {
            crate::wm::compositor::LaunchRequest::Terminal => {
                ("Terminal", crate::desktop::TERMINAL_ELF)
            }

            crate::wm::compositor::LaunchRequest::Explorer => {
                ("Explorer", crate::desktop::EXPLORER_ELF)
            }

            crate::wm::compositor::LaunchRequest::Notepad => {
                ("Notepad", crate::desktop::NOTEPAD_ELF)
            }

            crate::wm::compositor::LaunchRequest::Tetris => {
                ("Tetris", crate::desktop::TETRIS_ELF)
            }

            crate::wm::compositor::LaunchRequest::Pictures => {
                ("Pictures", crate::desktop::PICTURES_ELF)
            }

            crate::wm::compositor::LaunchRequest::ControlPanel => {
                (
                    "Control Panel",
                    crate::desktop::CONTROL_PANEL_ELF,
                )
            }

            crate::wm::compositor::LaunchRequest::SystemInfo => {
                (
                    "System Info",
                    crate::desktop::SYSTEM_INFO_ELF,
                )
            }

            crate::wm::compositor::LaunchRequest::UsbDebug => {
                (
                    "USB Debug",
                    crate::desktop::USB_DEBUG_ELF,
                )
            }

            crate::wm::compositor::LaunchRequest::BootLog => {
                (
                    "Boot Log",
                    crate::desktop::BOOT_LOG_ELF,
                )
            }
        };

    crate::serial::write_str(
        "LAUNCH: starting ",
    );

    crate::serial::write_str(name);

    crate::serial::write_str("\n");

    spawn(elf)
}

// ============================================================
// First application
// ============================================================
//
// Used by the idle desktop when no process is left: spawn the
// application and enter it. Later applications are spawned by the
// syscall path, which never leaves the kernel.

pub fn run(
    selectors: process::Selectors,
    elf: &[u8],
) -> ! {
    process::init();

    // Everything below switches CR3 to a user address space. Keeping
    // the boot table lets the idle desktop switch back after the last
    // process exits, so the dead page tables can be released.

    process::remember_kernel_page_table();

    let pid =
        match spawn(elf) {
            Some(pid) => pid,

            None => {
                crate::serial::write_str(
                    "LAUNCH: ELF could not be loaded, desktop stays idle\n",
                );

                loop {
                    core::hint::spin_loop();
                }
            }
        };

    if !process::set_current(
        pid,
    ) {
        crate::serial::write_str(
            "LAUNCH: set_current FAILED\n",
        );

        loop {
            core::hint::spin_loop();
        }
    }

    crate::serial::write_str(
        "ELF LAUNCH: entering ring3\n",
    );

    unsafe {
        process::enter_current(
            selectors,
        );
    }
}
