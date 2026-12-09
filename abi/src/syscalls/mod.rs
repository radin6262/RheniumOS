use core::arch::asm;

// ============================================================
// Syscalls
// ============================================================

pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_GETPID: u64 = 2;
pub const SYS_TEST: u64 = 3;
pub const SYS_WRITE: u64 = 4;
pub const SYS_READ: u64 = 5;

pub const SYS_SLEEP: u64 = 6;

pub const SYS_FILL_RECT: u64 = 7;
pub const SYS_DRAW_STRING: u64 = 8;
pub const SYS_DRAW_RECT: u64 = 9;

pub const SYS_CREATE_WINDOW: u64 = 100;
pub const SYS_UPDATE_WINDOW: u64 = 101;
pub const SYS_FLUSH_SCREEN: u64 = 102;

pub const SYS_CLICK: u64 = 103;
pub const SYS_DESTROY_WINDOW: u64 = 104;
pub const SYS_LAUNCH_APP: u64 = 105;
pub const SYS_CLICK_RECT: u64 = 106;

// Returns the virtual address of a window's shared pixel buffer.
pub const SYS_WINDOW_BUFFER: u64 = 107;

// Sets the title shown in the window's title bar.
pub const SYS_SET_WINDOW_TITLE: u64 = 108;

// ============================================================
// Filesystem
// ============================================================

// Reads a file from the boot volume into the caller's buffer.
pub const SYS_FS_READ: u64 = 201;

// Lists a directory of the boot volume as "name<TAB>size<LF>" lines.
pub const SYS_FS_LIST_DIR: u64 = 202;

// Creates or replaces a file in the boot volume.
pub const SYS_FS_WRITE: u64 = 205;

// Copies the serial log of this boot into the caller's buffer.
pub const SYS_BOOT_LOG: u64 = 206;

// Writes a report of the attached USB mass storage drives, their
// filesystems, and the storage errors recorded this boot.
pub const SYS_USB_REPORT: u64 = 207;

// Screen origin of a window, so an application can keep hit-testing
// its own clicks after the window was dragged.
pub const SYS_WINDOW_ORIGIN: u64 = 203;

// ============================================================
// Raw syscalls
// ============================================================

#[inline(always)]
unsafe fn syscall0(
    number: u64,
) -> u64 {
    let result: u64;

    unsafe {
        asm!(
        "int 0x80",
        in("rax") number,
        lateout("rax") result,
        options(nostack),
        );
    }

    result
}

#[inline(always)]
unsafe fn syscall1(
    number: u64,
    arg1: u64,
) -> u64 {
    let result: u64;

    unsafe {
        asm!(
        "int 0x80",
        in("rax") number,
        in("rdi") arg1,
        lateout("rax") result,
        options(nostack),
        );
    }

    result
}

#[inline(always)]
unsafe fn syscall2(
    number: u64,
    arg1: u64,
    arg2: u64,
) -> u64 {
    let result: u64;

    unsafe {
        asm!(
        "int 0x80",
        in("rax") number,
        in("rdi") arg1,
        in("rsi") arg2,
        lateout("rax") result,
        options(nostack),
        );
    }

    result
}

#[inline(always)]
unsafe fn syscall3(
    number: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
) -> u64 {
    let result: u64;

    unsafe {
        asm!(
        "int 0x80",
        in("rax") number,
        in("rdi") arg1,
        in("rsi") arg2,
        in("rdx") arg3,
        lateout("rax") result,
        options(nostack),
        );
    }

    result
}

#[inline(always)]
unsafe fn syscall4(
    number: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    arg4: u64,
) -> u64 {
    let result: u64;

    unsafe {
        asm!(
        "int 0x80",
        in("rax") number,
        in("rdi") arg1,
        in("rsi") arg2,
        in("rdx") arg3,
        in("r10") arg4,
        lateout("rax") result,
        options(nostack),
        );
    }

    result
}

// ============================================================
// Process
// ============================================================

#[inline]
pub fn exit(
    status: u64,
) -> ! {
    unsafe {
        asm!(
        "int 0x80",
        in("rax") SYS_EXIT,
        in("rdi") status,
        options(
        noreturn,
        nostack,
        ),
        )
    }
}

#[inline]
pub fn yield_now() {
    unsafe {
        syscall0(
            SYS_YIELD,
        );
    }
}

#[inline]
pub fn getpid() -> u64 {
    unsafe {
        syscall0(
            SYS_GETPID,
        )
    }
}

#[inline]
pub fn test(
    value: u64,
) -> u64 {
    unsafe {
        syscall1(
            SYS_TEST,
            value,
        )
    }
}

// ============================================================
// Standard I/O
// ============================================================

/// Standard output.
pub const STDOUT: u64 = 1;

/// Standard error.
pub const STDERR: u64 = 2;

/// Write `buffer` to a standard stream.
///
/// `STDOUT` and `STDERR` both go to the kernel log (serial, and the
/// on-screen log window when screen logging is enabled). `STDERR` is
/// the stream for diagnostics. Files in the FAT volume are written
/// with [`fs_write`].
///
/// Returns the number of bytes written, or `u64::MAX` when the file
/// descriptor or the buffer is invalid.
#[inline]
pub fn write(
    fd: u64,
    buffer: &[u8],
) -> u64 {
    unsafe {
        let result: u64;

        asm!(
        "int 0x80",
        in("rax") SYS_WRITE,
        in("rdi") fd,
        in("rsi") buffer.as_ptr() as u64,
        in("rdx") buffer.len() as u64,
        lateout("rax") result,
        options(nostack),
        );

        result
    }
}

#[inline]
pub fn stdout(
    text: &str,
) -> u64 {
    write(
        STDOUT,
        text.as_bytes(),
    )
}

#[inline]
pub fn stderr(
    text: &str,
) -> u64 {
    write(
        STDERR,
        text.as_bytes(),
    )
}

/// Write a string to an explicit stream.
#[inline]
pub fn write_str(
    fd: u64,
    text: &str,
) -> u64 {
    write(
        fd,
        text.as_bytes(),
    )
}

/// File descriptor that polls stdin without waiting.
///
/// Reading descriptor 0 sleeps the process until a key arrives, which
/// means an application cannot do anything else (such as watch a button)
/// while it waits. Reading descriptor [`STDIN_NONBLOCK`] instead returns
/// `0` at once when there is no key.
pub const STDIN_NONBLOCK: u64 = 3;

/// Poll stdin without blocking.
///
/// Returns `1` and one byte when a key is waiting, `0` when there is no
/// input, or `u64::MAX` on error.
#[inline]
pub fn read_nonblock(
    fd: u64,
    buffer: &mut [u8],
) -> u64 {
    read(
        fd,
        buffer,
    )
}

#[inline]
pub fn read(
    fd: u64,
    buffer: &mut [u8],
) -> u64 {
    unsafe {
        let result: u64;

        asm!(
        "int 0x80",
        in("rax") SYS_READ,
        in("rdi") fd,
        in("rsi") buffer.as_mut_ptr() as u64,
        in("rdx") buffer.len() as u64,
        lateout("rax") result,
        options(nostack),
        );

        result
    }
}

// ============================================================
// UI
// ============================================================

#[inline]
pub fn create_window(
    x: i32,
    y: i32,
    width: usize,
    height: usize,
) -> u64 {
    unsafe {
        let result: u64;

        asm!(
        "int 0x80",
        in("rax") SYS_CREATE_WINDOW,
        in("rdi") x as u64,
        in("rsi") y as u64,
        in("rdx") width as u64,
        in("r10") height as u64,
        lateout("rax") result,
        options(nostack),
        );

        result
    }
}

#[inline]
pub fn destroy_window(
    window: u64,
) -> bool {
    unsafe {
        syscall1(
            SYS_DESTROY_WINDOW,
            window,
        ) != 0
    }
}

#[inline]
pub fn fill_rect(
    window: u64,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    color: u32,
) -> u64 {
    unsafe {
        let result: u64;

        asm!(
        "int 0x80",
        in("rax") SYS_FILL_RECT,
        in("rdi") window,
        in("rsi") x as u64,
        in("rdx") y as u64,
        in("r10") width as u64,
        in("r8") height as u64,
        in("r9") color as u64,
        lateout("rax") result,
        options(nostack),
        );

        result
    }
}

#[inline]
pub fn draw_rect(
    window: u64,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    color: u32,
) -> u64 {
    unsafe {
        let result: u64;

        asm!(
        "int 0x80",
        in("rax") SYS_DRAW_RECT,
        in("rdi") window,
        in("rsi") x as u64,
        in("rdx") y as u64,
        in("r10") width as u64,
        in("r8") height as u64,
        in("r9") color as u64,
        lateout("rax") result,
        options(nostack),
        );

        result
    }
}

#[inline]
pub fn draw_string(
    window: u64,
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
) -> u64 {
    unsafe {
        let result: u64;

        asm!(
        "int 0x80",
        in("rax") SYS_DRAW_STRING,
        in("rdi") window,
        in("rsi") x as u64,
        in("rdx") y as u64,
        in("r10") text.as_ptr() as u64,
        in("r8") text.len() as u64,
        in("r9") scale as u64,
        lateout("rax") result,
        options(nostack),
        );

        result
    }
}

#[inline]
pub fn flush_screen() -> u64 {
    unsafe {
        syscall0(
            SYS_FLUSH_SCREEN,
        )
    }
}

// ============================================================
// Window position
// ============================================================

/// Screen origin of `window` as `(x, y)`.
///
/// The compositor lets the user drag a window, so click hit-testing
/// must ask for the current origin instead of assuming the position
/// the window was created at. Returns `None` when the window does not
/// exist.
#[inline]
pub fn window_origin(
    window: u64,
) -> Option<(i32, i32)> {
    let result = unsafe {
        syscall1(
            SYS_WINDOW_ORIGIN,
            window,
        )
    };

    if result == u64::MAX {
        return None;
    }

    let x = (result & 0xFFFF_FFFF) as u32 as i32;

    let y = (result >> 32) as u32 as i32;

    Some((x, y))
}

// ============================================================
// Files
// ============================================================

/// Read a file from the boot volume into `buffer`.
///
/// `path` is a path relative to the volume root, as an ASCII byte
/// string such as `b"DOCS/HELLO.TXT"`. The read stops when the
/// file ends or the buffer is full.
///
/// Returns the number of bytes read, or `None` when the volume is
/// not mounted or the file cannot be opened.
#[inline]
pub fn fs_read(
    path: &[u8],
    buffer: &mut [u8],
) -> Option<usize> {
    // The filesystem syscalls take their fourth argument in RCX, not
    // R10 like the UI syscalls, so they are issued here directly.
    let result: u64;

    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_FS_READ,
            in("rdi") path.as_ptr() as u64,
            in("rsi") path.len() as u64,
            in("rdx") buffer.as_mut_ptr() as u64,
            in("rcx") buffer.len() as u64,
            lateout("rax") result,
            options(nostack),
        );
    }

    if result == u64::MAX {
        None
    } else {
        Some(result as usize)
    }
}

/// List a directory of the boot volume into `buffer`.
///
/// Writes `name<TAB>size<LF>` for every entry; directory names end
/// with a `/`. `path` is relative to the volume root, and an empty
/// path lists the root itself.
///
/// Returns the number of bytes written, or `None` when the volume
/// is not mounted or the directory does not exist.
#[inline]
pub fn fs_list_dir(
    path: &[u8],
    buffer: &mut [u8],
) -> Option<usize> {
    let result: u64;

    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_FS_LIST_DIR,
            in("rdi") path.as_ptr() as u64,
            in("rsi") path.len() as u64,
            in("rdx") buffer.as_mut_ptr() as u64,
            in("rcx") buffer.len() as u64,
            lateout("rax") result,
            options(nostack),
        );
    }

    if result == u64::MAX {
        None
    } else {
        Some(result as usize)
    }
}

/// Create or replace a file in the boot volume with `data`.
///
/// The volume lives in the boot ramdisk, so the file is kept until the
/// machine is switched off. An existing file is replaced whole.
///
/// Returns the number of bytes written, or `None` when the volume is
/// not mounted or the write failed.
#[inline]
pub fn fs_write(
    path: &[u8],
    data: &[u8],
) -> Option<usize> {
    let result: u64;

    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_FS_WRITE,
            in("rdi") path.as_ptr() as u64,
            in("rsi") path.len() as u64,
            in("rdx") data.as_ptr() as u64,
            in("rcx") data.len() as u64,
            lateout("rax") result,
            options(nostack),
        );
    }

    if result == u64::MAX {
        None
    } else {
        Some(result as usize)
    }
}

// ============================================================
// Diagnostics
// ============================================================

/// Copy the serial log of this boot into `buffer`.
///
/// The newest bytes are kept when the log is longer than the buffer.
/// Returns the number of bytes written.
#[inline]
pub fn boot_log(
    buffer: &mut [u8],
) -> usize {
    let result: u64;

    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_BOOT_LOG,
            in("rdi") buffer.as_mut_ptr() as u64,
            in("rsi") buffer.len() as u64,
            lateout("rax") result,
            options(nostack),
        );
    }

    if result == u64::MAX {
        0
    } else {
        result as usize
    }
}

/// Write the USB storage report into `buffer`.
///
/// The report lists every mass storage drive, its block geometry, the
/// mounted filesystem and a SUPPORTED or UNSUPPORTED verdict, then the
/// bulk-only transport and SCSI errors recorded this boot.
///
/// Returns the number of bytes written.
#[inline]
pub fn usb_report(
    buffer: &mut [u8],
) -> usize {
    let result: u64;

    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_USB_REPORT,
            in("rdi") buffer.as_mut_ptr() as u64,
            in("rsi") buffer.len() as u64,
            lateout("rax") result,
            options(nostack),
        );
    }

    if result == u64::MAX {
        0
    } else {
        result as usize
    }
}

// ============================================================
// Shared window buffer
// ============================================================

/// Virtual address of a window's shared pixel buffer.
///
/// The buffer holds exactly `width * height` pixels, row major,
/// one `u32` per pixel in 0xAARRGGBB layout. It is the same memory
/// the kernel composites, so writes appear on screen without any
/// further syscall.
///
/// The mapping is created together with the window, which means
/// this returns the existing address and does not need to be
/// called before drawing.
///
/// Returns `0` when the window does not exist or has no shared
/// buffer.
///
/// Example:
///
///     let address = syscalls::window_buffer(window_id);
///
///     let pixels = unsafe {
///         core::slice::from_raw_parts_mut(
///             address as *mut u32,
///             width * height,
///         )
///     };
#[inline]
pub fn window_buffer(
    window: u64,
) -> u64 {
    unsafe {
        syscall1(
            SYS_WINDOW_BUFFER,
            window,
        )
    }
}

// ============================================================
// Window title
// ============================================================

/// Set the title the compositor shows in the window's title bar
/// and in the desktop menu bar.
///
/// Titles are limited to 64 bytes; longer titles are rejected and
/// the call returns `0`.
///
/// Example:
///
///     syscalls::set_window_title(window_id, "Terminal");
#[inline]
pub fn set_window_title(
    window: u64,
    title: &str,
) -> u64 {
    unsafe {
        syscall3(
            SYS_SET_WINDOW_TITLE,
            window,
            title.as_ptr() as u64,
            title.len() as u64,
        )
    }
}

// ============================================================
// Mouse / Input
// ============================================================

/// Checks whether a real hardware left click was detected
/// inside the specified screen-space rectangle.
///
/// This does NOT move the cursor and does NOT generate
/// or simulate a click.
///
/// Rectangle semantics:
///
///     x <= click_x < x + width
///     y <= click_y < y + height
///
/// Returns `true` when a real hardware click occurred inside
/// the requested rectangle.
///
/// Example:
///
///     if sys_click_rect((340, 260, 220, 140)) {
///         // Click happened inside the rectangle.
///     }
#[inline]
pub fn sys_click_rect(
    rect: (usize, usize, usize, usize),
) -> bool {
    unsafe {
        syscall4(
            SYS_CLICK_RECT,
            rect.0 as u64,
            rect.1 as u64,
            rect.2 as u64,
            rect.3 as u64,
        ) != 0
    }
}

/// Checks whether a real hardware left click was detected
/// at the specified screen coordinates.
///
/// This does NOT move the cursor and does NOT generate
/// or simulate a click.
///
/// Returns `true` only when the physical click coordinate
/// exactly matches `(x, y)`.
///
/// For normal GUI hit-testing, prefer `sys_click_rect()`.
#[inline]
pub fn sys_click(
    cords: (usize, usize),
) -> bool {
    unsafe {
        syscall2(
            SYS_CLICK,
            cords.0 as u64,
            cords.1 as u64,
        ) != 0
    }
}

// ============================================================
// Application
// ============================================================

/// Launch an ELF application.
///
/// `elf` must contain a valid RheniumOS ELF image that exists
/// inside the current userspace address space.
///
/// Example:
///
///     let app = include_bytes!("my_app.elf");
///
///     syscalls::launch_app(
///         app,
///     );
///
/// On successful execution this function does not return
/// because the kernel creates the new process and enters
/// Ring 3 for it.
#[inline]
pub fn launch_app(
    elf: &[u8],
) -> ! {
    unsafe {
        syscall2(
            SYS_LAUNCH_APP,
            elf.as_ptr() as u64,
            elf.len() as u64,
        );

        // The kernel's successful implementation enters the
        // newly-created Ring 3 process and never returns.
        //
        // Keep a fallback infinite loop here in case the
        // syscall unexpectedly returns.
        loop {
            core::hint::spin_loop();
        }
    }
}