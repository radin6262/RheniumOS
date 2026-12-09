use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, Ordering};

use x86_64::{PrivilegeLevel, VirtAddr, structures::idt::InterruptDescriptorTable};

use crate::graphics::Color;
use crate::process::{SavedUserContext, ScheduleResult};

// ============================================================
// Syscall numbers
// ============================================================

pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_GETPID: u64 = 2;
pub const SYS_TEST: u64 = 3;
pub const SYS_WRITE: u64 = 4;
pub const SYS_READ: u64 = 5;
pub const SYS_SLEEP: u64 = 6;

// Primitive Window UI Syscalls
pub const SYS_FILL_RECT: u64 = 7;
pub const SYS_DRAW_STRING: u64 = 8;
pub const SYS_DRAW_RECT: u64 = 9;

// Window Manager Syscalls
pub const SYS_CREATE_WINDOW: u64 = 100;
pub const SYS_UPDATE_WINDOW: u64 = 101;
pub const SYS_FLUSH_SCREEN: u64 = 102;
pub const SYS_CLICK: u64 = 103;
pub const SYS_DESTROY_WINDOW: u64 = 104;
pub const SYS_LAUNCH_APP: u64 = 105;
pub const SYS_CLICK_RECT: u64 = 106;

// Returns the virtual address of a window's shared pixel buffer.
pub const SYS_WINDOW_BUFFER: u64 = 107;

// Sets the title the compositor shows in the window's title bar.
pub const SYS_SET_WINDOW_TITLE: u64 = 108;

// ============================================================
// Filesystem syscalls
// ============================================================

// Writes "name<TAB>size<LF>" for every root entry of the mounted FAT
// volume into the user buffer (rdi, rsi = buffer, length).
// Returns the number of bytes written, or u64::MAX on error.
pub const SYS_FS_LIST: u64 = 200;

// Reads a file from the mounted FAT volume.
// rdi, rsi = path, path length
// rdx, rcx = destination buffer, buffer length
// Returns the number of bytes read, or u64::MAX on error.
pub const SYS_FS_READ: u64 = 201;

// Writes "name<TAB>size<LF>" for every entry of a directory into the user
// buffer. Directory names end with a slash.
// rdi, rsi = path, path length (0 or empty for the volume root)
// rdx, rcx = buffer, buffer length
// Returns the number of bytes written, or u64::MAX on error.
pub const SYS_FS_LIST_DIR: u64 = 202;

// Returns the screen origin of a window, so an application can keep
// hit-testing its own clicks after the window was dragged.
//
// rdi = window id
// Returns (y << 32) | x with both halves two's complement i32, or
// u64::MAX when the window does not exist.
pub const SYS_WINDOW_ORIGIN: u64 = 203;

// Milliseconds since boot.
//
// The PIT tick runs at 1 kHz, so the tick count is already a
// millisecond clock. Applications that keep time (a game, a clock)
// have no other source.
pub const SYS_UPTIME: u64 = 204;

// Creates or replaces a file in the mounted FAT volume.
//
// rdi, rsi = path, path length
// rdx, rcx = data, data length
// Returns the number of bytes written, or u64::MAX on error.
//
// The volume lives in the boot ramdisk, so the data is kept until
// the machine is switched off and the image is regenerated on the
// next build.
pub const SYS_FS_WRITE: u64 = 205;

// Copies the serial log of this boot into the user buffer.
// rdi, rsi = buffer, length
// Returns the number of bytes written.
pub const SYS_BOOT_LOG: u64 = 206;

// Writes a text report of every USB mass storage drive, its filesystem
// and the bulk-only transport / SCSI errors recorded this boot.
// rdi, rsi = buffer, length
// Returns the number of bytes written.
pub const SYS_USB_REPORT: u64 = 207;

/// Longest window title the compositor stores.
const MAX_WINDOW_TITLE_LENGTH: usize = 64;

// ============================================================
// Legacy drawing syscall diagnostics
// ============================================================
//
// Rectangle drawing moved to the shared window buffer, so an
// application that draws correctly never reaches these syscalls.
// The first call from userspace is reported once so the serial log
// shows whether an application still draws one rectangle per
// syscall.

static FILL_RECT_SYSCALL_SEEN: AtomicBool =
    AtomicBool::new(false);

static DRAW_RECT_SYSCALL_SEEN: AtomicBool =
    AtomicBool::new(false);

fn report_legacy_rect_syscall(
    seen: &AtomicBool,
    name: &str,
    window_id: u64,
) {
    if seen.swap(
        true,
        Ordering::AcqRel,
    ) {
        return;
    }

    crate::serial::write_str(
        "SHARED MEM: ",
    );

    crate::serial::write_str(
        name,
    );

    crate::serial::write_str(
        " syscall used by userspace, window=",
    );

    crate::serial::write_usize(
        window_id as usize,
    );

    crate::serial::write_str(
        "\n",
    );
}

const ENOSYS: u64 = u64::MAX;
const SUCCESS: u64 = 0;

const SYSCALL_SWITCH: u64 = u64::MAX - 1;

const SYSCALL_HALT: u64 = u64::MAX - 2;

// ============================================================
// Saved register frame
// ============================================================

#[repr(C)]
pub struct SyscallFrame {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
}

// ============================================================
// User interrupt frame
// ============================================================

#[repr(C)]
pub struct UserInterruptFrame {
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

// ============================================================
// Save context
// ============================================================

fn save_context(frame: &SyscallFrame, interrupt: &UserInterruptFrame) -> SavedUserContext {
    SavedUserContext {
        rax: frame.rax,
        rbx: frame.rbx,
        rcx: frame.rcx,
        rdx: frame.rdx,
        rsi: frame.rsi,
        rdi: frame.rdi,
        rbp: frame.rbp,
        r8: frame.r8,
        r9: frame.r9,
        r10: frame.r10,
        r11: frame.r11,
        r12: frame.r12,
        r13: frame.r13,
        r14: frame.r14,
        r15: frame.r15,

        rip: interrupt.rip,
        cs: interrupt.cs,
        rflags: interrupt.rflags,
        rsp: interrupt.rsp,
        ss: interrupt.ss,
    }
}

// ============================================================
// Load context
// ============================================================

fn load_context(
    context: SavedUserContext,
    frame: &mut SyscallFrame,
    interrupt: &mut UserInterruptFrame,
) {
    frame.rax = context.rax;
    frame.rbx = context.rbx;
    frame.rcx = context.rcx;
    frame.rdx = context.rdx;
    frame.rsi = context.rsi;
    frame.rdi = context.rdi;
    frame.rbp = context.rbp;
    frame.r8 = context.r8;
    frame.r9 = context.r9;
    frame.r10 = context.r10;
    frame.r11 = context.r11;
    frame.r12 = context.r12;
    frame.r13 = context.r13;
    frame.r14 = context.r14;
    frame.r15 = context.r15;

    interrupt.rip = context.rip;

    interrupt.cs = context.cs;

    interrupt.rflags = context.rflags;

    interrupt.rsp = context.rsp;

    interrupt.ss = context.ss;
}

// ============================================================
// Syscall assembly entry
// ============================================================

global_asm!(
    r#"
    .global rhenium_syscall_entry
    .type rhenium_syscall_entry, @function

rhenium_syscall_entry:
    // --------------------------------------------------------
    // Save registers in reverse order.
    //
    // RSP points directly at saved RAX.
    // --------------------------------------------------------

    push r15
    push r14
    push r13
    push r12
    push r11
    push r10
    push r9
    push r8
    push rbp
    push rdi
    push rsi
    push rdx
    push rcx
    push rbx
    push rax

    // --------------------------------------------------------
    // R12 = SyscallFrame*
    // --------------------------------------------------------

    mov r12, rsp

    // --------------------------------------------------------
    // Align stack for Rust.
    // --------------------------------------------------------

    and rsp, -16

    // First argument:
    //     SyscallFrame*
    //
    mov rdi, r12

    // Second argument:
    //     UserInterruptFrame*
    //
    // 15 saved registers * 8 bytes = 120 bytes.
    //
    lea rsi, [r12 + 120]

    call rhenium_syscall_dispatch

    // --------------------------------------------------------
    // A process was switched.
    // --------------------------------------------------------

    cmp rax, 0xFFFFFFFFFFFFFFFE
    je rhenium_syscall_switch

    // --------------------------------------------------------
    // No process remains.
    // --------------------------------------------------------

    cmp rax, 0xFFFFFFFFFFFFFFFD
    je rhenium_syscall_halt

    // --------------------------------------------------------
    // Normal syscall return.
    // --------------------------------------------------------

    mov rsp, r12

    mov [rsp], rax

    pop rax
    pop rbx
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    pop rbp
    pop r8
    pop r9
    pop r10
    pop r11
    pop r12
    pop r13
    pop r14
    pop r15

    iretq

    // --------------------------------------------------------
    // Process switch.
    //
    // Rust has already replaced the saved register frame
    // and IRET frame with the next process's context.
    // --------------------------------------------------------

rhenium_syscall_switch:
    mov rsp, r12

    pop rax
    pop rbx
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    pop rbp
    pop r8
    pop r9
    pop r10
    pop r11
    pop r12
    pop r13
    pop r14
    pop r15

    iretq

    // --------------------------------------------------------
    // No process remains.
    // --------------------------------------------------------

rhenium_syscall_halt:
    cli

    // No userspace process is left: hand control to the idle
    // desktop, which keeps input and compositing alive and can
    // relaunch Terminal from the Start button.
    call rhenium_desktop_idle

rhenium_syscall_halt_loop:
    hlt
    jmp rhenium_syscall_halt_loop
"#
);

unsafe extern "C" {
    fn rhenium_syscall_entry();
}

// ============================================================
// Dispatcher
// ============================================================

#[unsafe(no_mangle)]
extern "C" fn rhenium_syscall_dispatch(
    frame: *mut SyscallFrame,
    interrupt: *mut UserInterruptFrame,
) -> u64 {
    // --------------------------------------------------------
    // Service input backends.
    //
    // PS/2 input arrives through IRQ1/IRQ12. USB is polled: draining the
    // xHCI event ring here decodes completed HID reports, pushes them into
    // the same input queues, and re-arms the interrupt transfers. The
    // compositor then consumes the queued mouse events and updates only the
    // cursor region.
    // --------------------------------------------------------

    crate::usb::poll();

    service_mouse();

    // --------------------------------------------------------
    // Start menu / taskbar launch request.
    //
    // Spawning here is what allows several applications to run at
    // the same time: the request becomes a Ready process and the
    // running application keeps executing.
    // --------------------------------------------------------

    if let Some(request) = crate::wm::take_launch_request() {
        crate::launch_app::spawn_request(request);
    }

    let frame = unsafe { &mut *frame };

    let interrupt = unsafe { &mut *interrupt };

    // --------------------------------------------------------
    // The desktop may have closed this process's window while the
    // mouse was serviced. Quit before the syscall itself runs so the
    // application never touches its released buffers again.
    // --------------------------------------------------------

    if crate::process::current_exited() {
        return match crate::process::exit_current(0) {
            ScheduleResult::Switched(context) => {
                load_context(context, frame, interrupt);

                SYSCALL_SWITCH
            }

            ScheduleResult::NoProcess => SYSCALL_HALT,
        };
    }

    let syscall_number = frame.rax;

    let result = match syscall_number {
        SYS_EXIT => syscall_exit(frame, interrupt),

        SYS_YIELD => syscall_yield(frame, interrupt),

        SYS_GETPID => syscall_getpid(),

        SYS_TEST => syscall_test(frame.rdi),

        SYS_WRITE => syscall_write(frame),

        SYS_READ => syscall_read(frame, interrupt),

        SYS_SLEEP => syscall_sleep(frame),

        SYS_FILL_RECT => syscall_fill_rect(frame),

        SYS_DRAW_STRING => syscall_draw_string(frame),

        SYS_DRAW_RECT => syscall_draw_rect(frame),

        SYS_CREATE_WINDOW => syscall_create_window(frame),

        SYS_UPDATE_WINDOW => syscall_update_window(frame),

        SYS_FLUSH_SCREEN => syscall_flush_screen(),

        SYS_CLICK => syscall_click(frame),

        SYS_DESTROY_WINDOW => syscall_destroy_window(frame),

        SYS_LAUNCH_APP => syscall_launch_app(frame),

        SYS_CLICK_RECT => syscall_click_rect(frame),

        SYS_WINDOW_BUFFER => syscall_window_buffer(frame),

        SYS_SET_WINDOW_TITLE => syscall_set_window_title(frame),

        SYS_FS_LIST => syscall_fs_list(frame),

        SYS_FS_READ => syscall_fs_read(frame),

        SYS_FS_LIST_DIR => syscall_fs_list_dir(frame),

        SYS_FS_WRITE => syscall_fs_write(frame),

        SYS_BOOT_LOG => syscall_boot_log(frame),

        SYS_USB_REPORT => syscall_usb_report(frame),

        SYS_WINDOW_ORIGIN => syscall_window_origin(frame),

        SYS_UPTIME => crate::timer::ticks(),

        _ => ENOSYS,
    };

    // --------------------------------------------------------
    // Cooperative scheduling point.
    //
    // The input and sleep syscalls are the points where an
    // application waits for something. Handing the CPU to another
    // process here is what lets two windows stay alive at once.
    // --------------------------------------------------------

    match syscall_number {
        SYS_CLICK | SYS_CLICK_RECT | SYS_SLEEP => cooperative_yield(frame, interrupt, result),

        _ => result,
    }
}

// ============================================================
// SYS_EXIT
// ============================================================

/// Give another Ready process a turn, keeping this syscall's result
/// in RAX so the caller sees it when it is scheduled again.
fn cooperative_yield(
    frame: &mut SyscallFrame,
    interrupt: &mut UserInterruptFrame,
    result: u64,
) -> u64 {
    if !crate::process::another_ready() {
        return result;
    }

    frame.rax = result;

    let current_context = save_context(frame, interrupt);

    match crate::process::yield_current(current_context) {
        ScheduleResult::Switched(context) => {
            load_context(context, frame, interrupt);

            SYSCALL_SWITCH
        }

        ScheduleResult::NoProcess => result,
    }
}

fn syscall_exit(frame: &mut SyscallFrame, interrupt: &mut UserInterruptFrame) -> u64 {
    let status = frame.rdi;

    match crate::process::exit_current(status) {
        ScheduleResult::Switched(context) => {
            load_context(context, frame, interrupt);

            SYSCALL_SWITCH
        }

        ScheduleResult::NoProcess => SYSCALL_HALT,
    }
}

// ============================================================
// SYS_YIELD
// ============================================================

fn syscall_yield(frame: &mut SyscallFrame, interrupt: &mut UserInterruptFrame) -> u64 {
    // --------------------------------------------------------
    // IMPORTANT:
    //
    // DO NOT call wm.draw() here.
    //
    // SYS_YIELD is used constantly by userspace programs.
    // Redrawing here would recomposite the entire desktop and
    // copy the entire framebuffer on every scheduler yield.
    //
    // Mouse movement is already handled by service_mouse()
    // at the beginning of rhenium_syscall_dispatch(), which uses
    // update_cursor_only().
    // --------------------------------------------------------

    let current_context = save_context(frame, interrupt);

    match crate::process::yield_current(current_context) {
        ScheduleResult::Switched(context) => {
            load_context(context, frame, interrupt);

            SYSCALL_SWITCH
        }

        ScheduleResult::NoProcess => SUCCESS,
    }
}

// ============================================================
// SYS_GETPID
// ============================================================

fn syscall_getpid() -> u64 {
    match crate::process::current_pid() {
        Some(pid) => {
            crate::serial::write_str("sys_getpid() -> ");

            crate::serial::write_usize(pid as usize);

            crate::serial::write_str("\n");

            pid
        }

        None => {
            crate::serial::write_str("sys_getpid() -> no current process\n");

            0
        }
    }
}

// ============================================================
// SYS_TEST
// ============================================================

fn syscall_test(value: u64) -> u64 {
    crate::serial::write_str("sys_test(");

    crate::serial::write_usize(value as usize);

    crate::serial::write_str(")\n");

    value
}

// ============================================================
// SYS_WRITE
// fd  = rdi
// buf = rsi
// len = rdx
//
// Writes `len` bytes to a standard stream. The FAT volume is mounted
// read-only, so both streams land in the kernel log (serial, and the
// on-screen log window when screen logging is enabled):
//
//     fd 1  stdout, the normal program output
//     fd 2  stderr, diagnostics
//
// Returns the number of bytes written, or u64::MAX on error.
// ============================================================

/// Normal program output.
const STDOUT: u64 = 1;

/// Diagnostic output.
const STDERR: u64 = 2;

fn syscall_write(frame: &SyscallFrame) -> u64 {
    let fd = frame.rdi;

    let address = frame.rsi;

    let length = match usize::try_from(frame.rdx) {
        Ok(length) => length,

        Err(_) => return u64::MAX,
    };

    if fd != STDOUT && fd != STDERR {
        crate::serial::write_str("sys_write: unsupported file descriptor\n");

        return u64::MAX;
    }

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            address,
            length,
            false,
        )
    } {
        crate::serial::write_str("sys_write: invalid user memory range or unmapped page\n");

        return u64::MAX;
    }

    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, length) };

    for &byte in bytes {
        crate::serial::write_byte(byte);
    }

    length as u64
}

// ============================================================
// SYS_READ
// fd  = rdi
// buf = rsi
// len = rdx
//
// Reads keyboard input from the kernel input event queue.
//
// Returns:
//   1  = one byte read
//   0  = no input available / yielded
//   u64::MAX = error
// ============================================================

/// File descriptor for a non-blocking stdin poll.
///
/// `SYS_READ` on descriptor 0 sleeps the process until a key arrives, so
/// an application that also watches the mouse (a Save button) has no
/// chance to poll while it waits. Reading descriptor 3 instead returns 0
/// immediately when there is no key.
pub const STDIN_NONBLOCK: u64 = 3;

fn syscall_read(frame: &mut SyscallFrame, interrupt: &mut UserInterruptFrame) -> u64 {
    let fd = frame.rdi;
    let address = frame.rsi;

    let length = match usize::try_from(frame.rdx) {
        Ok(length) => length,
        Err(_) => {
            return u64::MAX;
        }
    };

    // --------------------------------------------------------
    // stdin
    // --------------------------------------------------------

    if fd != 0 && fd != STDIN_NONBLOCK {
        crate::serial::write_str("sys_read: unsupported file descriptor\n");

        return u64::MAX;
    }

    // --------------------------------------------------------
    // Nothing to read.
    // --------------------------------------------------------

    if length == 0 {
        return 0;
    }

    // --------------------------------------------------------
    // Validate userspace destination.
    // --------------------------------------------------------

    if !unsafe {
        crate::memory::validate_user_range(crate::memory::current_level_4_frame(), address, 1, true)
    } {
        crate::serial::write_str(
            "sys_read: invalid user memory range, unmapped page, or read-only destination\n",
        );

        return u64::MAX;
    }

    // --------------------------------------------------------
    // Only the application in front receives keystrokes.
    //
    // Several applications can sit in SYS_READ at the same time, so
    // without this check the first one to poll would take keys that
    // were meant for the window the user is typing into.
    //
    // A background application must NOT get an immediate `0` here:
    // its read loop would call SYS_READ again straight away and spin
    // through userspace forever, starving every other process. A
    // blocking read therefore still blocks below, it just never
    // consumes a key.
    // --------------------------------------------------------

    let keys_allowed = match (
        crate::wm::focused_owner_pid(),
        crate::process::current_pid(),
    ) {
        (Some(focused), Some(current)) => focused == current,

        _ => true,
    };

    // --------------------------------------------------------
    // Look for a keyboard event.
    //
    // The new input system uses:
    //
    //     InputEvent::KeyDown
    //     InputEvent::KeyUp
    //
    // We only want KeyDown here.
    // --------------------------------------------------------

    while keys_allowed
        && let Some(event) = crate::input::poll_keyboard_event()
    {
        match event {
            crate::input::InputEvent::KeyDown { key, modifiers } => {
                let ascii = key_to_ascii(key, modifiers);

                if ascii == 0 {
                    // Non-printable key.
                    //
                    // Keep looking for another keyboard event.
                    continue;
                }

                unsafe {
                    *(address as *mut u8) = ascii;
                }

                return 1;
            }

            // KeyUp is not input for stdin.
            crate::input::InputEvent::KeyUp { .. } => {
                continue;
            }

            // Mouse events are not stdin data.
            //
            // NOTE:
            // With the current single InputEvent queue, consuming
            // these here means they are removed from the queue.
            // The compositor should therefore not compete with
            // SYS_READ for the same queue.
            crate::input::InputEvent::MouseMove { .. } => {
                continue;
            }

            crate::input::InputEvent::MouseButtonDown(_) => {
                continue;
            }

            crate::input::InputEvent::MouseButtonUp(_) => {
                continue;
            }

            crate::input::InputEvent::MouseWheel { .. } => {
                continue;
            }
        }
    }

    // --------------------------------------------------------
    // No keyboard input available.
    //
    // A non-blocking poll simply reports "nothing to read" and lets
    // the caller get on with its work.
    // --------------------------------------------------------

    if fd == STDIN_NONBLOCK {
        return 0;
    }

    // --------------------------------------------------------
    // Blocking read: rewind RIP so that when this process is
    // scheduled again, the same INT 0x80 SYS_READ instruction
    // executes again.
    // --------------------------------------------------------

    let original_rip = interrupt.rip;

    interrupt.rip = interrupt.rip.checked_sub(2).unwrap_or(interrupt.rip);

    let current_context = save_context(frame, interrupt);

    match crate::process::yield_current(current_context) {
        ScheduleResult::Switched(context) => {
            load_context(context, frame, interrupt);

            SYSCALL_SWITCH
        }

        ScheduleResult::NoProcess => {
            // Nothing else to schedule.
            // Restore the original RIP so we do not accidentally
            // re-execute the INT 0x80 instruction.
            interrupt.rip = original_rip;

            0
        }
    }
}

// ============================================================
// Convert a physical keyboard key + modifiers into ASCII.
//
// Returns 0 when the key has no ASCII representation.
// ============================================================

fn key_to_ascii(key: crate::input::Key, modifiers: crate::input::Modifiers) -> u8 {
    let shift = modifiers.left_shift || modifiers.right_shift;

    let uppercase = shift != modifiers.caps_lock;

    match key {
        crate::input::Key::A => {
            if uppercase {
                b'A'
            } else {
                b'a'
            }
        }

        crate::input::Key::B => {
            if uppercase {
                b'B'
            } else {
                b'b'
            }
        }

        crate::input::Key::C => {
            if uppercase {
                b'C'
            } else {
                b'c'
            }
        }

        crate::input::Key::D => {
            if uppercase {
                b'D'
            } else {
                b'd'
            }
        }

        crate::input::Key::E => {
            if uppercase {
                b'E'
            } else {
                b'e'
            }
        }

        crate::input::Key::F => {
            if uppercase {
                b'F'
            } else {
                b'f'
            }
        }

        crate::input::Key::G => {
            if uppercase {
                b'G'
            } else {
                b'g'
            }
        }

        crate::input::Key::H => {
            if uppercase {
                b'H'
            } else {
                b'h'
            }
        }

        crate::input::Key::I => {
            if uppercase {
                b'I'
            } else {
                b'i'
            }
        }

        crate::input::Key::J => {
            if uppercase {
                b'J'
            } else {
                b'j'
            }
        }

        crate::input::Key::K => {
            if uppercase {
                b'K'
            } else {
                b'k'
            }
        }

        crate::input::Key::L => {
            if uppercase {
                b'L'
            } else {
                b'l'
            }
        }

        crate::input::Key::M => {
            if uppercase {
                b'M'
            } else {
                b'm'
            }
        }

        crate::input::Key::N => {
            if uppercase {
                b'N'
            } else {
                b'n'
            }
        }

        crate::input::Key::O => {
            if uppercase {
                b'O'
            } else {
                b'o'
            }
        }

        crate::input::Key::P => {
            if uppercase {
                b'P'
            } else {
                b'p'
            }
        }

        crate::input::Key::Q => {
            if uppercase {
                b'Q'
            } else {
                b'q'
            }
        }

        crate::input::Key::R => {
            if uppercase {
                b'R'
            } else {
                b'r'
            }
        }

        crate::input::Key::S => {
            if uppercase {
                b'S'
            } else {
                b's'
            }
        }

        crate::input::Key::T => {
            if uppercase {
                b'T'
            } else {
                b't'
            }
        }

        crate::input::Key::U => {
            if uppercase {
                b'U'
            } else {
                b'u'
            }
        }

        crate::input::Key::V => {
            if uppercase {
                b'V'
            } else {
                b'v'
            }
        }

        crate::input::Key::W => {
            if uppercase {
                b'W'
            } else {
                b'w'
            }
        }

        crate::input::Key::X => {
            if uppercase {
                b'X'
            } else {
                b'x'
            }
        }

        crate::input::Key::Y => {
            if uppercase {
                b'Y'
            } else {
                b'y'
            }
        }

        crate::input::Key::Z => {
            if uppercase {
                b'Z'
            } else {
                b'z'
            }
        }

        // Whitespace, control and symbol keys reach userspace through the
        // same byte channel as the letters.
        _ => non_letter_ascii(key, shift),
    }
}

// ============================================================
// Number / punctuation keys
// ============================================================
//
// Returns the byte produced by a key that is not a letter, or 0 when the key
// has no ASCII output. `shift` selects the upper symbol on keys that carry one.
//
// ============================================================

fn non_letter_ascii(key: crate::input::Key, shift: bool) -> u8 {
    use crate::input::Key;

    match key {
        // Whitespace and control keys. The terminal app expects 0x08 for
        // backspace and '\n' for enter.
        Key::Space => b' ',
        Key::Tab => b'\t',
        Key::Enter => b'\n',
        Key::Backspace => 0x08,

        // Arrow keys. Text surfaces have no glyph for these control
        // codes; the games read them as movement. Left..Up map to
        // DC1..DC4.
        Key::Left => 0x11,
        Key::Right => 0x12,
        Key::Down => 0x13,
        Key::Up => 0x14,

        // Top row digits.
        Key::Num1 => if shift { b'!' } else { b'1' },
        Key::Num2 => if shift { b'@' } else { b'2' },
        Key::Num3 => if shift { b'#' } else { b'3' },
        Key::Num4 => if shift { b'$' } else { b'4' },
        Key::Num5 => if shift { b'%' } else { b'5' },
        Key::Num6 => if shift { b'^' } else { b'6' },
        Key::Num7 => if shift { b'&' } else { b'7' },
        Key::Num8 => if shift { b'*' } else { b'8' },
        Key::Num9 => if shift { b'(' } else { b'9' },
        Key::Num0 => if shift { b')' } else { b'0' },

        // Punctuation.
        Key::Minus => if shift { b'_' } else { b'-' },
        Key::Equal => if shift { b'+' } else { b'=' },
        Key::LeftBracket => if shift { b'{' } else { b'[' },
        Key::RightBracket => if shift { b'}' } else { b']' },
        Key::Backslash => if shift { b'|' } else { b'\\' },
        Key::Semicolon => if shift { b':' } else { b';' },
        Key::Apostrophe => if shift { b'"' } else { b'\'' },
        Key::Grave => if shift { b'~' } else { b'`' },
        Key::Comma => if shift { b'<' } else { b',' },
        Key::Dot => if shift { b'>' } else { b'.' },
        Key::Slash => if shift { b'?' } else { b'/' },

        _ => 0,
    }
} // ============================================================
// SYS_SLEEP
// ============================================================

fn syscall_sleep(_frame: &SyscallFrame) -> u64 {
    SUCCESS
}

// ============================================================
// SYS_FILL_RECT (#7)
// rdi = window_id
// rsi = x
// rdx = y
// r10 = width
// r8  = height
// r9  = color
// ============================================================

fn syscall_fill_rect(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    report_legacy_rect_syscall(
        &FILL_RECT_SYSCALL_SEEN,
        "SYS_FILL_RECT",
        window_id,
    );

    let x = frame.rsi as usize;

    let y = frame.rdx as usize;

    let width = frame.r10 as usize;

    let height = frame.r8 as usize;

    let color_argb = frame.r9 as u32;

    let mut wm_lock = crate::wm::WM.lock();

    if let Some(ref mut wm) = *wm_lock {
        if let Some(win) = wm.windows.get_mut(&window_id) {
            win.fill_rect(x, y, width, height, color_argb);

            return 1;
        }
    }

    0
}

// ============================================================
// SYS_DRAW_STRING (#8)
// rdi = window_id
// rsi = x
// rdx = y
// r10 = str_ptr
// r8  = str_len
// r9  = scale
// ============================================================

fn syscall_draw_string(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    let x = frame.rsi as usize;

    let y = frame.rdx as usize;

    let str_ptr = frame.r10;

    let str_len = frame.r8 as usize;

    let scale = frame.r9 as usize;

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            str_ptr,
            str_len,
            false,
        )
    } {
        return 0;
    }

    let bytes = unsafe { core::slice::from_raw_parts(str_ptr as *const u8, str_len) };

    let text = match core::str::from_utf8(bytes) {
        Ok(text) => text,

        Err(_) => return 0,
    };

    let mut wm_lock = crate::wm::WM.lock();

    if let Some(ref mut wm) = *wm_lock {
        if let Some(win) = wm.windows.get_mut(&window_id) {
            win.draw_string(x, y, text, Color::WHITE, scale);

            return 1;
        }
    }

    0
}

// ============================================================
// SYS_DRAW_RECT (#9)
// rdi = window_id
// rsi = x
// rdx = y
// r10 = width
// r8  = height
// r9  = color
// ============================================================

fn syscall_draw_rect(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    report_legacy_rect_syscall(
        &DRAW_RECT_SYSCALL_SEEN,
        "SYS_DRAW_RECT",
        window_id,
    );

    let x = frame.rsi as usize;

    let y = frame.rdx as usize;

    let width = frame.r10 as usize;

    let height = frame.r8 as usize;

    let color_argb = frame.r9 as u32;

    if width == 0 || height == 0 {
        return 0;
    }

    let mut wm_lock = crate::wm::WM.lock();

    if let Some(ref mut wm) = *wm_lock {
        if let Some(win) = wm.windows.get_mut(&window_id) {
            // Draw rectangle outline:
            // top, bottom, left, right.
            win.fill_rect(x, y, width, 1, color_argb);

            win.fill_rect(x, y + height - 1, width, 1, color_argb);

            win.fill_rect(x, y, 1, height, color_argb);

            win.fill_rect(x + width - 1, y, 1, height, color_argb);

            return 1;
        }
    }

    0
}

// ============================================================
// SYS_CREATE_WINDOW
// ============================================================

fn syscall_create_window(frame: &SyscallFrame) -> u64 {
    let x = frame.rdi as i32;

    let y = frame.rsi as i32;

    let width = frame.rdx as usize;

    let height = frame.r10 as usize;

    let owner_pid =
        crate::process::current_pid().unwrap_or(0);

    let window_id = {
        let mut wm_lock = crate::wm::WM.lock();

        match *wm_lock {
            Some(ref mut compositor) =>
                compositor.create_window(
                    x,
                    y,
                    width,
                    height,
                    owner_pid,
                ),

            None =>
                0,
        }
    };

    if window_id == 0 {
        return 0;
    }

    // --------------------------------------------------------
    // Give the calling process a writable mapping of the new
    // window's pixel buffer.
    //
    // Drawing through this mapping needs no syscall, and the
    // compositor reads the very same physical pages when it
    // composites the window.
    // --------------------------------------------------------

    map_window_shared_buffer(
        window_id,
    );

    window_id
}

// ============================================================
// SYS_WINDOW_BUFFER (#107)
// rdi = window_id
// ============================================================
//
// Returns the virtual address of the window's shared pixel buffer
// inside the calling process:
//
//     *[u32]
//
// with exactly `width * height` pixels, row major, one u32 per
// pixel in 0xAARRGGBB layout. The buffer is created as part of
// SYS_CREATE_WINDOW, so this call normally just reports the
// address.
//
// Returns 0 when the window does not exist, when it cannot be
// mapped, or when the address space reserved for shared window
// buffers is exhausted.
//

fn syscall_window_buffer(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    let mapped = {
        let wm_lock = crate::wm::WM.lock();

        match *wm_lock {
            Some(ref compositor) =>
                compositor.window_buffer_va(
                    window_id,
                ),

            None =>
                None,
        }
    };

    if let Some(virtual_address) = mapped {
        return virtual_address;
    }

    // Not mapped yet: the window may have been created before the
    // process asked for its buffer (or by kernel code).
    map_window_shared_buffer(
        window_id,
    )
}

// ============================================================
// SYS_SET_WINDOW_TITLE (#108)
// rdi = window_id
// rsi = title pointer
// rdx = title length
// ============================================================
//
// The compositor draws this text in the window's title bar and on
// its taskbar button, so applications should set it right after
// creating a window.
//

fn syscall_set_window_title(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    let title_address = frame.rsi;

    let title_length = frame.rdx as usize;

    if title_length > MAX_WINDOW_TITLE_LENGTH {
        return 0;
    }

    // --------------------------------------------------------
    // Validate the userspace range before reading it.
    // --------------------------------------------------------

    if title_length > 0
        && !unsafe {
            crate::memory::validate_user_range(
                crate::memory::current_level_4_frame(),
                title_address,
                title_length,
                false,
            )
        }
    {
        return 0;
    }

    let bytes =
        if title_length == 0 {
            &[][..]
        } else {
            unsafe {
                core::slice::from_raw_parts(
                    title_address as *const u8,
                    title_length,
                )
            }
        };

    let Ok(title) =
        core::str::from_utf8(
            bytes,
        )
    else {
        return 0;
    };

    let mut wm_lock =
        crate::wm::WM.lock();

    let Some(ref mut compositor) =
        *wm_lock
    else {
        return 0;
    };

    let Some(window) =
        compositor.windows.get_mut(
            &window_id,
        )
    else {
        return 0;
    };

    window.set_title(
        title,
    );

    1
}

// ============================================================
// SYS_FS_LIST (#200)
// rdi = buffer pointer
// rsi = buffer length
// ============================================================
//
// Writes "name<TAB>size<LF>" for every entry in the root directory of the
// FAT volume mounted by the kernel. Returns the number of bytes written.
//

fn syscall_fs_list(frame: &SyscallFrame) -> u64 {
    let address = frame.rdi;

    let Ok(length) = usize::try_from(frame.rsi) else {
        return u64::MAX;
    };

    if length == 0 {
        return 0;
    }

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            address,
            length,
            true,
        )
    } {
        crate::serial::write_str("SYS_FS_LIST: invalid user buffer\n");

        return u64::MAX;
    }

    let buffer =
        unsafe { core::slice::from_raw_parts_mut(address as *mut u8, length) };

    match crate::fs::list(buffer) {
        Ok(written) => {
            crate::serial::write_str("SYS_FS_LIST: bytes=");
            crate::serial::write_usize(written);
            crate::serial::write_str("\n");

            written as u64
        }

        Err(_) => u64::MAX,
    }
}

// ============================================================
// SYS_FS_READ (#201)
// rdi = path pointer
// rsi = path length
// rdx = destination buffer
// rcx = buffer length
// ============================================================
//
// Reads a file from the mounted FAT volume into userspace. Returns the number
// of bytes read, which is short when the file ends or the buffer fills.
//

fn syscall_fs_read(frame: &SyscallFrame) -> u64 {
    let path_address = frame.rdi;

    let Ok(path_length) = usize::try_from(frame.rsi) else {
        return u64::MAX;
    };

    let buffer_address = frame.rdx;

    let Ok(buffer_length) = usize::try_from(frame.rcx) else {
        return u64::MAX;
    };

    if path_length == 0 || path_length > crate::fs::MAX_PATH_LENGTH || buffer_length == 0 {
        return u64::MAX;
    }

    let level_4 = crate::memory::current_level_4_frame();

    if !unsafe {
        crate::memory::validate_user_range(
            level_4,
            path_address,
            path_length,
            false,
        )
    } || !unsafe {
        crate::memory::validate_user_range(
            level_4,
            buffer_address,
            buffer_length,
            true,
        )
    } {
        crate::serial::write_str("SYS_FS_READ: invalid user range\n");

        return u64::MAX;
    }

    let path_bytes =
        unsafe { core::slice::from_raw_parts(path_address as *const u8, path_length) };

    let Ok(path) = core::str::from_utf8(path_bytes) else {
        return u64::MAX;
    };

    let buffer =
        unsafe { core::slice::from_raw_parts_mut(buffer_address as *mut u8, buffer_length) };

    let result = crate::fs::read_file(path, buffer);

    crate::serial::write_str("SYS_FS_READ: ");
    crate::serial::write_str(path);
    crate::serial::write_str(" bytes=");

    match result {
        Ok(read) => {
            crate::serial::write_usize(read);
            crate::serial::write_str("\n");

            read as u64
        }

        Err(_) => {
            crate::serial::write_str("error\n");

            u64::MAX
        }
    }
}

// ============================================================
// SYS_FS_LIST_DIR (#202)
// rdi = path pointer
// rsi = path length (0 for the volume root)
// rdx = destination buffer
// rcx = buffer length
// ============================================================
//
// Lists any directory of the mounted volume, which is what the File Explorer
// uses to walk the tree. Directory entries end with `/` in the listing.
//

fn syscall_fs_list_dir(frame: &SyscallFrame) -> u64 {
    let path_address = frame.rdi;

    let Ok(path_length) = usize::try_from(frame.rsi) else {
        return u64::MAX;
    };

    let buffer_address = frame.rdx;

    let Ok(buffer_length) = usize::try_from(frame.rcx) else {
        return u64::MAX;
    };

    if path_length > crate::fs::MAX_PATH_LENGTH || buffer_length == 0 {
        return u64::MAX;
    }

    let level_4 = crate::memory::current_level_4_frame();

    if path_length > 0
        && !unsafe {
            crate::memory::validate_user_range(level_4, path_address, path_length, false)
        }
    {
        crate::serial::write_str("SYS_FS_LIST_DIR: invalid path range\n");

        return u64::MAX;
    }

    if !unsafe {
        crate::memory::validate_user_range(level_4, buffer_address, buffer_length, true)
    } {
        crate::serial::write_str("SYS_FS_LIST_DIR: invalid user buffer\n");

        return u64::MAX;
    }

    let path_bytes = if path_length == 0 {
        &[][..]
    } else {
        unsafe { core::slice::from_raw_parts(path_address as *const u8, path_length) }
    };

    let Ok(path) = core::str::from_utf8(path_bytes) else {
        return u64::MAX;
    };

    let buffer =
        unsafe { core::slice::from_raw_parts_mut(buffer_address as *mut u8, buffer_length) };

    match crate::fs::list_dir(path, buffer) {
        Ok(written) => {
            crate::serial::write_str("SYS_FS_LIST_DIR: ");

            if path.is_empty() {
                crate::serial::write_str("/");
            } else {
                crate::serial::write_str(path);
            }

            crate::serial::write_str(" bytes=");

            crate::serial::write_usize(written);

            crate::serial::write_str("\n");

            written as u64
        }

        Err(_) => {
            crate::serial::write_str("SYS_FS_LIST_DIR: error\n");

            u64::MAX
        }
    }
}

// ============================================================
// SYS_FS_WRITE (#205)
// rdi = path pointer
// rsi = path length
// rdx = data pointer
// rcx = data length
// ============================================================
//
// Creates a file in the mounted volume, or replaces an existing one, with
// the bytes userspace passes in. This is what lets an application keep
// state across launches, such as a game's high score.
//

fn syscall_fs_write(frame: &SyscallFrame) -> u64 {
    let path_address = frame.rdi;

    let Ok(path_length) = usize::try_from(frame.rsi) else {
        return u64::MAX;
    };

    let data_address = frame.rdx;

    let Ok(data_length) = usize::try_from(frame.rcx) else {
        return u64::MAX;
    };

    if path_length == 0
        || path_length > crate::fs::MAX_PATH_LENGTH
        || data_length > crate::fs::MAX_WRITE_LENGTH
    {
        return u64::MAX;
    }

    let level_4 = crate::memory::current_level_4_frame();

    if !unsafe {
        crate::memory::validate_user_range(level_4, path_address, path_length, false)
    } || (data_length > 0
        && !unsafe {
            crate::memory::validate_user_range(level_4, data_address, data_length, false)
        })
    {
        crate::serial::write_str("SYS_FS_WRITE: invalid user range\n");

        return u64::MAX;
    }

    let path_bytes =
        unsafe { core::slice::from_raw_parts(path_address as *const u8, path_length) };

    let Ok(path) = core::str::from_utf8(path_bytes) else {
        return u64::MAX;
    };

    let data = if data_length == 0 {
        &[][..]
    } else {
        unsafe { core::slice::from_raw_parts(data_address as *const u8, data_length) }
    };

    crate::serial::write_str("SYS_FS_WRITE: ");
    crate::serial::write_str(path);

    match crate::fs::write_file(path, data) {
        Ok(written) => {
            crate::serial::write_str(" bytes=");
            crate::serial::write_usize(written);
            crate::serial::write_str("\n");

            written as u64
        }

        Err(_) => {
            crate::serial::write_str(" error\n");

            u64::MAX
        }
    }
}

// ============================================================
// SYS_BOOT_LOG (#206)
// rdi = buffer pointer
// rsi = buffer length
// ============================================================

fn syscall_boot_log(frame: &SyscallFrame) -> u64 {
    let address = frame.rdi;

    let Ok(length) = usize::try_from(frame.rsi) else {
        return u64::MAX;
    };

    if length == 0 {
        return 0;
    }

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            address,
            length,
            true,
        )
    } {
        crate::serial::write_str("SYS_BOOT_LOG: invalid user buffer\n");

        return u64::MAX;
    }

    let buffer =
        unsafe { core::slice::from_raw_parts_mut(address as *mut u8, length) };

    crate::serial::boot_log(buffer) as u64
}

// ============================================================
// SYS_USB_REPORT (#207)
// rdi = buffer pointer
// rsi = buffer length
// ============================================================

fn syscall_usb_report(frame: &SyscallFrame) -> u64 {
    let address = frame.rdi;

    let Ok(length) = usize::try_from(frame.rsi) else {
        return u64::MAX;
    };

    if length == 0 {
        return 0;
    }

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            address,
            length,
            true,
        )
    } {
        crate::serial::write_str("SYS_USB_REPORT: invalid user buffer\n");

        return u64::MAX;
    }

    let buffer =
        unsafe { core::slice::from_raw_parts_mut(address as *mut u8, length) };

    crate::usb::storage_report(buffer) as u64
}

// ============================================================
// Window shared buffer mapping
// ============================================================
//
// Maps a window's kernel pixel buffer into the calling process, so
// the application draws by writing memory instead of issuing a
// syscall per rectangle.
//
// Returns the virtual address of the mapping, or 0 when the window
// does not exist or the mapping could not be established and
// verified.
//
// The mapping is verified with a page-table walk before it is
// published: the address is only handed to userspace once every
// page resolves to the window's own physical frame and carries
// PRESENT | WRITABLE | USER_ACCESSIBLE.
//

fn map_window_shared_buffer(window_id: u64) -> u64 {
    let (physical_address, byte_len) = {
        let wm_lock = crate::wm::WM.lock();

        let Some(ref compositor) = *wm_lock else {
            return 0;
        };

        match compositor.shared_buffer_info(window_id) {
            Some(info) => info,

            None => {
                crate::serial::write_str(
                    "SHARED MEM: no such window id=",
                );

                crate::serial::write_usize(window_id as usize);

                crate::serial::write_str("\n");

                return 0;
            }
        }
    };

    // --------------------------------------------------------
    // The buffer must fit inside one slot, otherwise the mapping
    // would spill into the next window's slot.
    // --------------------------------------------------------

    if byte_len as u64
        > crate::user::address_space::USER_FRAMEBUFFER_SLOT_SIZE
    {
        crate::serial::write_str(
            "SHARED MEM: window buffer too large for slot, window=",
        );

        crate::serial::write_usize(window_id as usize);

        crate::serial::write_str("\n");

        return 0;
    }

    let Some(virtual_address) = crate::user::address_space::user_framebuffer_slot(window_id)
    else {
        crate::serial::write_str(
            "SHARED MEM: no slot for window id=",
        );

        crate::serial::write_usize(window_id as usize);

        crate::serial::write_str("\n");

        return 0;
    };

    if !unsafe {
        crate::memory::map_user_buffer(
            virtual_address,
            physical_address,
            byte_len,
        )
    } {
        crate::serial::write_str(
            "SHARED MEM: mapping failed window=",
        );

        crate::serial::write_usize(window_id as usize);

        crate::serial::write_str("\n");

        return 0;
    }

    if !unsafe {
        crate::memory::verify_user_buffer(
            virtual_address,
            physical_address,
            byte_len,
        )
    } {
        crate::serial::write_str(
            "SHARED MEM: verification FAILED window=",
        );

        crate::serial::write_usize(window_id as usize);

        crate::serial::write_str("\n");

        return 0;
    }

    if let Some(ref mut compositor) = *crate::wm::WM.lock() {
        compositor.set_window_buffer_va(
            window_id,
            virtual_address,
        );
    }

    crate::serial::write_str(
        "SHARED MEM: window ",
    );

    crate::serial::write_usize(window_id as usize);

    crate::serial::write_str(" VA=");

    crate::serial::write_hex(virtual_address);

    crate::serial::write_str(" PA=");

    crate::serial::write_hex(physical_address);

    crate::serial::write_str(" bytes=");

    crate::serial::write_usize(byte_len);

    crate::serial::write_str(" BACKED\n");

    virtual_address
}

// ============================================================
// SYS_UPDATE_WINDOW
// ============================================================

fn syscall_update_window(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    let buffer_address = frame.rsi;

    let pixel_count = frame.rdx as usize;

    // Validate that the user buffer is mapped and accessible.
    //
    // u32 = 4 bytes per pixel.
    // Checked multiplication prevents integer overflow.
    let byte_length = match pixel_count.checked_mul(4) {
        Some(length) => length,

        None => {
            crate::serial::write_str("sys_update_window: pixel count overflow\n");

            return 0;
        }
    };

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            buffer_address,
            byte_length,
            false,
        )
    } {
        crate::serial::write_str("sys_update_window: invalid user memory range\n");

        return 0;
    }

    let user_pixels =
        unsafe { core::slice::from_raw_parts(buffer_address as *const u32, pixel_count) };

    let mut wm_lock = crate::wm::WM.lock();

    if let Some(ref mut compositor) = *wm_lock {
        if compositor.update_window_pixels(window_id, user_pixels) {
            1
        } else {
            0
        }
    } else {
        0
    }
}

// ============================================================
// SYS_FLUSH_SCREEN
// ============================================================

fn syscall_flush_screen() -> u64 {
    let mut wm_lock = crate::wm::WM.lock();

    if let Some(ref mut compositor) = *wm_lock {
        compositor.draw();

        1
    } else {
        0
    }
}

// ============================================================
// SYS_WINDOW_ORIGIN (#203)
// rdi = window id
// ============================================================
//
// A window can be moved by dragging its title bar, so the screen
// position it was created at is only the starting point. Applications
// ask here before hit-testing their own clicks.
// ============================================================

fn syscall_window_origin(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    let wm_lock = crate::wm::WM.lock();

    let Some(ref compositor) = *wm_lock else {
        return u64::MAX;
    };

    let Some(window) = compositor.windows.get(&window_id) else {
        return u64::MAX;
    };

    let x = window.x as u32 as u64;

    let y = window.y as u32 as u64;

    (y << 32) | x
}

// ============================================================
// SYS_CLICK (#103)
// rdi = screen x
// rsi = screen y
// ============================================================

fn syscall_click(frame: &SyscallFrame) -> u64 {
    let x = frame.rdi as usize;

    let y = frame.rsi as usize;

    let mut wm_lock = crate::wm::WM.lock();

    if let Some(ref mut compositor) = *wm_lock {
        if compositor.sys_click(x, y) { 1 } else { 0 }
    } else {
        0
    }
}

// ============================================================
// SYS_CLICK_RECT (#106)
// rdi = screen x
// rsi = screen y
// rdx = width
// r10 = height
// ============================================================
//
// Performs hit-testing against a rectangular screen area.
//
// The click is considered inside when:
//
//     x <= click_x < x + width
//     y <= click_y < y + height
//
// This avoids requiring userspace to predict the exact pixel
// where the physical mouse button was pressed.
//

fn syscall_click_rect(frame: &SyscallFrame) -> u64 {
    let x = frame.rdi as usize;

    let y = frame.rsi as usize;

    let width = frame.rdx as usize;

    let height = frame.r10 as usize;

    let mut wm_lock = crate::wm::WM.lock();

    let Some(ref mut compositor) = *wm_lock else {
        return 0;
    };

    let hit = compositor.sys_click_rect(x, y, width, height);

    if hit { 1 } else { 0 }
}

// ============================================================
// SYS_DESTROY_WINDOW (#104)
// rdi = window_id
// ============================================================

fn syscall_destroy_window(frame: &SyscallFrame) -> u64 {
    let window_id = frame.rdi;

    let mut wm_lock = crate::wm::WM.lock();

    let Some(ref mut wm) = *wm_lock else {
        return 0;
    };

    if wm.destroy_window(window_id) {
        // The window changed, so a full redraw is appropriate
        // here. This is NOT part of SYS_YIELD.
        wm.draw();

        1
    } else {
        0
    }
}

// ============================================================
// SYS_LAUNCH_APP (#105)
// rdi = userspace ELF pointer
// rsi = ELF length
// ============================================================
//
// The userspace process supplies the ELF bytes.
//
// Example userspace ABI:
//
//     rax = SYS_LAUNCH_APP
//     rdi = elf.as_ptr()
//     rsi = elf.len()
//
// On success this function does not return.
// launch_app::run() creates the new process and enters Ring 3.
//
// IMPORTANT:
// This syscall does NOT destroy any specific window.
// Window destruction is handled independently by
// SYS_DESTROY_WINDOW.
//

fn syscall_launch_app(frame: &SyscallFrame) -> ! {
    let elf_address = frame.rdi;

    let elf_length = match usize::try_from(frame.rsi) {
        Ok(length) => length,

        Err(_) => {
            crate::serial::write_str("SYS_LAUNCH_APP: ELF length overflow\n");

            loop {
                core::hint::spin_loop();
            }
        }
    };

    // --------------------------------------------------------
    // Validate ELF buffer.
    // --------------------------------------------------------

    if elf_address == 0 || elf_length == 0 {
        crate::serial::write_str("SYS_LAUNCH_APP: invalid ELF buffer\n");

        loop {
            core::hint::spin_loop();
        }
    }

    if !unsafe {
        crate::memory::validate_user_range(
            crate::memory::current_level_4_frame(),
            elf_address,
            elf_length,
            false,
        )
    } {
        crate::serial::write_str("SYS_LAUNCH_APP: invalid user ELF range\n");

        loop {
            core::hint::spin_loop();
        }
    }

    // --------------------------------------------------------
    // Convert the userspace buffer into an ELF byte slice.
    //
    // The range was validated above against the current
    // process address space.
    // --------------------------------------------------------

    let elf = unsafe { core::slice::from_raw_parts(elf_address as *const u8, elf_length) };

    crate::serial::write_str("SYS_LAUNCH_APP: launching ELF\n");

    // --------------------------------------------------------
    // Obtain the GDT selectors used by Ring 3 processes.
    // --------------------------------------------------------

    let selectors = crate::cpu::gdt::init();

    // --------------------------------------------------------
    // Launch application.
    //
    // launch_app::run() is a diverging function:
    //
    //     -> !
    //
    // It creates the address space, loads the ELF, maps the
    // user stack, creates the process, selects it, and finally
    // enters Ring 3.
    // --------------------------------------------------------

    crate::launch_app::run(selectors, elf);
}

// ============================================================
// Mouse/compositor tick
// ============================================================
//
// IMPORTANT PERFORMANCE PATH:
//
// Mouse movement:
//
//     USB mouse
//         ↓
//     service_mouse()
//         ↓
//     update_mouse()
//         ↓
//     update_cursor_only()
//         ↓
//     restore tiny old cursor region
//         ↓
//     draw tiny cursor
//
// There is NO full-screen compositor redraw here.
//

// ============================================================
// Mouse service
// ============================================================
//
// PS/2 input is interrupt driven:
//
//     IRQ1 / IRQ12
//        ↓
//     i8042 handler
//        ↓
//     InputEvent queue
//        ↓
//     SYS_READ / compositor
//
// SYS_READ can therefore yield when no keyboard event is queued,
// and the next syscall entry will pick up whatever the handlers
// pushed in the meantime.
//

fn service_mouse() {
    let mut exit_pid = None;

    {
        let mut wm_lock = crate::wm::WM.lock();

        let Some(ref mut wm) = *wm_lock else {
            return;
        };

        if wm.update_mouse() {
            // Window controls, focus changes and dock clicks need a
            // real composite; plain pointer motion only repaints the
            // cursor.
            if wm.take_chrome_redraw() {
                wm.draw();
            } else {
                wm.update_cursor_only();
            }
        }

        exit_pid =
            wm.take_exit_pid();
    }

    // Terminating a process releases its address space, so it must
    // happen after the compositor lock is gone.
    if let Some(pid) = exit_pid {
        crate::process::terminate(pid);
    }
}

/// Input tick for the idle desktop, which has no userspace process to
/// poll the mouse and present frames.
pub fn service_idle_input() {
    crate::usb::poll();

    service_mouse();
}

// ============================================================
// Install syscall gate
// ============================================================

pub unsafe fn install(idt: &mut InterruptDescriptorTable) {
    unsafe {
        let entry =
            idt[0x80].set_handler_addr(VirtAddr::from_ptr(rhenium_syscall_entry as *const ()));

        entry.set_privilege_level(PrivilegeLevel::Ring3);
    }
}
