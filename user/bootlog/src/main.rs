// ============================================================
// RheniumOS Boot Log
// ============================================================
//
// Shows every line the kernel logged during this boot, from the
// first "Rhenium kernel started" message to the latest line. The
// kernel keeps the log in memory and SYS_BOOT_LOG copies it here.
//
// Up and Down scroll the log; Enter reloads it. The window has no
// other controls.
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

const HEIGHT: usize = 540;

const WINDOW_X: i32 = 280;

const WINDOW_Y: i32 = 110;

const MARGIN: usize = 18;

const HEADER_HEIGHT: usize = 64;

const LINE_HEIGHT: usize = 16;

const FIRST_ROW_Y: usize = 82;

const FOOTER_HEIGHT: usize = 24;

// ============================================================
// Colors
// ============================================================

const BACKGROUND: Color = Color::rgb(0x10, 0x12, 0x10);

const HEADER: Color = Color::rgb(0x1E, 0x4A, 0x2A);

const RULE: Color = Color::rgb(0x6A, 0x6A, 0x82);

// ============================================================
// Log buffer
// ============================================================
//
// Userspace has a 16 KiB stack, so the log lives in a static buffer.
// The kernel keeps the newest 128 KiB, which is more than a normal
// boot writes; this window shows what fits and scrolls the rest.

const LOG_CAPACITY: usize = 128 * 1024;

struct LogBuffer {
    bytes: UnsafeCell<[u8; LOG_CAPACITY]>,
    length: AtomicUsize,
}

// The kernel is single threaded and this app has one thread.
unsafe impl Sync for LogBuffer {}

impl LogBuffer {
    const fn new() -> Self {
        Self {
            bytes: UnsafeCell::new([0; LOG_CAPACITY]),
            length: AtomicUsize::new(0),
        }
    }

    fn read(&self) -> usize {
        let buffer = unsafe {
            &mut *self.bytes.get()
        };

        let length = syscalls::boot_log(buffer);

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

static LOG: LogBuffer = LogBuffer::new();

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
    total: usize,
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
        "BOOT LOG",
        2,
    );

    window.draw_string(
        MARGIN,
        40,
        "KERNEL LOG OF THIS BOOT",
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
    // Log text
    // --------------------------------------------------------

    let text = LOG.bytes();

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
        if total == 0 {
            "LOG IS EMPTY"
        } else if scroll + visible_lines() >= total {
            "UP/DOWN SCROLL   ENTER REFRESH   END OF LOG"
        } else {
            "UP/DOWN SCROLL   ENTER REFRESH"
        },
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
        syscalls::stderr("Failed to create RheniumOS boot log window!\n");

        syscalls::exit(1);
    }

    window.set_title("Boot Log");

    syscalls::stdout("RheniumOS: Boot Log started\n");

    LOG.read();

    let total = line_count(LOG.bytes());

    // Start at the end: the newest lines are the interesting ones.
    let mut scroll = total.saturating_sub(visible_lines());

    draw(&mut window, scroll, total);

    window.present();

    loop {
        let mut key = [0u8; 1];

        let read = syscalls::read_nonblock(STDIN_NONBLOCK, &mut key);

        if read == 1 {
            let count = line_count(LOG.bytes());

            let page = visible_lines();

            match key[0] {
                0x14 => scroll = scroll.saturating_sub(1),

                0x13 => scroll = (scroll + 1).min(count.saturating_sub(page)),

                b'\n' => {
                    LOG.read();

                    let refreshed = line_count(LOG.bytes());

                    scroll = refreshed.saturating_sub(page);

                    draw(&mut window, scroll, refreshed);

                    window.present();

                    continue;
                }

                _ => continue,
            }

            draw(&mut window, scroll, count);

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
