// ============================================================
// RheniumOS USB Debug
// ============================================================
//
// Shows what the kernel found on the USB bus for mass storage:
//
//     - every attached stick or disk, with its INQUIRY identity,
//       capacity and protocol
//     - the filesystem the kernel mounted from it, if any
//     - whether the drive is supported
//     - every bulk-only transport (BOT) and SCSI error of this boot
//
// The text comes from the kernel through SYS_USB_REPORT. Up and Down
// scroll the report; the window has no other controls.
//
// ============================================================

#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicUsize, Ordering};

use rhenium_abi::{
    syscalls,
    ui::{
        Color,
        Dimensions,
        Position,
        Window,
    },
};

use syscalls::STDIN_NONBLOCK;

// ============================================================
// Window
// ============================================================

const WIDTH: usize = 760;

const HEIGHT: usize = 520;

const WINDOW_X: i32 = 280;

const WINDOW_Y: i32 = 120;

const MARGIN: usize = 18;

const HEADER_HEIGHT: usize = 64;

const LINE_HEIGHT: usize = 16;

const FIRST_ROW_Y: usize = 82;

const FOOTER_HEIGHT: usize = 24;

// ============================================================
// Colors
// ============================================================

const BACKGROUND: Color = Color::rgb(0x14, 0x14, 0x1C);

const HEADER: Color = Color::rgb(0x24, 0x36, 0x5A);

const RULE: Color = Color::rgb(0x6A, 0x6A, 0x82);

// ============================================================
// Report buffer
// ============================================================
//
// The report is read once and kept here; userspace has a 16 KiB
// stack, so the text cannot live in a local array.

const REPORT_CAPACITY: usize = 8 * 1024;

struct ReportBuffer {
    bytes: UnsafeCell<[u8; REPORT_CAPACITY]>,
    length: AtomicUsize,
}

// The kernel is single threaded and this app has one thread.
unsafe impl Sync for ReportBuffer {}

impl ReportBuffer {
    const fn new() -> Self {
        Self {
            bytes: UnsafeCell::new([0; REPORT_CAPACITY]),
            length: AtomicUsize::new(0),
        }
    }

    fn read(&self) -> usize {
        let buffer = unsafe {
            &mut *self.bytes.get()
        };

        let length = syscalls::usb_report(buffer);

        self.length.store(length, Ordering::Release);

        length
    }

    fn bytes(&self) -> &'static [u8] {
        let length = self.length.load(Ordering::Acquire);

        unsafe {
            core::slice::from_raw_parts(
                self.bytes.get() as *const u8,
                length,
            )
        }
    }
}

static REPORT: ReportBuffer = ReportBuffer::new();

// ============================================================
// Drawing
// ============================================================

fn visible_lines() -> usize {
    (HEIGHT - FIRST_ROW_Y - FOOTER_HEIGHT) / LINE_HEIGHT
}

fn line_count(text: &[u8]) -> usize {
    let mut count = 0usize;

    for byte in text {
        if *byte == b'\n' {
            count += 1;
        }
    }

    if text.last().map(|byte| *byte != b'\n').unwrap_or(false) {
        count += 1;
    }

    count
}

fn draw(
    window: &mut Window,
    scroll: usize,
) {
    window.fill(BACKGROUND);

    // --------------------------------------------------------
    // Header
    // --------------------------------------------------------

    window.fill_rect(
        0,
        0,
        WIDTH,
        HEADER_HEIGHT,
        HEADER,
    );

    window.draw_string(
        MARGIN,
        10,
        "USB DEBUG",
        2,
    );

    window.draw_string(
        MARGIN,
        40,
        "MASS STORAGE DRIVES, FILESYSTEMS AND ERRORS",
        1,
    );

    window.fill_rect(
        MARGIN,
        HEADER_HEIGHT,
        WIDTH - MARGIN * 2,
        1,
        RULE,
    );

    // --------------------------------------------------------
    // Report text
    // --------------------------------------------------------

    let text = REPORT.bytes();

    let mut line = 0usize;

    let mut start = 0usize;

    let mut row = 0usize;

    let mut index = 0usize;

    while index <= text.len() && row < visible_lines() {
        let at_end = index == text.len();

        if at_end || text[index] == b'\n' {
            let end = if at_end && start > text.len() {
                start
            } else {
                index
            };

            let bytes = &text[start..end];

            if line >= scroll {
                let shown = match core::str::from_utf8(bytes) {
                    Ok(value) => value,

                    Err(_) => "",
                };

                window.draw_string(
                    MARGIN,
                    FIRST_ROW_Y + row * LINE_HEIGHT,
                    shown,
                    1,
                );

                row += 1;
            }

            line += 1;
            start = index + 1;
        }

        index += 1;
    }

    // --------------------------------------------------------
    // Footer
    // --------------------------------------------------------

    window.fill_rect(
        MARGIN,
        HEIGHT - FOOTER_HEIGHT,
        WIDTH - MARGIN * 2,
        1,
        RULE,
    );

    window.draw_string(
        MARGIN,
        HEIGHT - 18,
        "UP/DOWN SCROLL   ENTER REFRESH",
        1,
    );
}

// ============================================================
// Entry point
// ============================================================

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut window = Window::create(
        Position::new(WINDOW_X, WINDOW_Y),
        Dimensions::new(WIDTH, HEIGHT),
    );

    if window.id() == 0 {
        syscalls::stderr("Failed to create RheniumOS USB debug window!\n");

        syscalls::exit(1);
    }

    window.set_title("USB Debug");

    syscalls::stdout("RheniumOS: USB Debug started\n");

    REPORT.read();

    let mut scroll = 0usize;

    draw(&mut window, scroll);

    window.present();

    loop {
        let mut key = [0u8; 1];

        let read = syscalls::read_nonblock(STDIN_NONBLOCK, &mut key);

        if read == 1 {
            let total = line_count(REPORT.bytes());

            let page = visible_lines();

            let max_scroll = total.saturating_sub(page);

            match key[0] {
                0x14 => scroll = scroll.saturating_sub(1),

                0x13 => scroll = (scroll + 1).min(max_scroll),

                b'\n' => {
                    REPORT.read();
                    scroll = 0;
                }

                _ => continue,
            }

            draw(&mut window, scroll);

            window.present();
        }

        syscalls::yield_now();
    }
}

// ============================================================
// Panic handler
// ============================================================

#[panic_handler]
fn panic(
    _info: &PanicInfo,
) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
