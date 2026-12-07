// ============================================================
// RheniumOS System Info
// ============================================================
//
// A read-only panel that reports the operating system's name,
// version and build. Everything is drawn in Ring 3: rectangles go
// straight into the shared window buffer and the text is
// rasterized by the ABI's font module.
//
// The window has no controls; it stays open until the title bar's
// close button is used.
//
// ============================================================

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use rhenium_abi::{
    syscalls,
    ui::{
        Color,
        Dimensions,
        Position,
        Window,
    },
};

// ============================================================
// System identity
// ============================================================
//
// Keep these in step with the kernel's Cargo version and the
// newest entry in versionlogs.md.

const OS_NAME: &str = "RheniumOS";

const OS_VERSION: &str = env!("CARGO_PKG_VERSION");

const OS_BUILD: &str = "BUILD 7";

const OS_KIND: &str = "X86_64 HOBBY DESKTOP";

// ============================================================
// Window
// ============================================================

const WIDTH: usize = 440;

const HEIGHT: usize = 250;

const WINDOW_X: i32 = 370;

const WINDOW_Y: i32 = 185;

const HEADER_HEIGHT: usize = 64;

const MARGIN: usize = 16;

const LINE_HEIGHT: usize = 34;

const FIRST_ROW_Y: usize = 92;

// ============================================================
// Colors
// ============================================================

const BACKGROUND: Color = Color::rgb(0x1E, 0x1E, 0x26);

const HEADER: Color = Color::rgb(0x24, 0x36, 0x5A);

const RULE: Color = Color::rgb(0x6A, 0x6A, 0x82);

const VALUE_X: usize = 150;

// ============================================================
// Drawing
// ============================================================

fn draw(
    window: &mut Window,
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
        12,
        "SYSTEM INFO",
        2,
    );

    window.draw_string(
        MARGIN,
        44,
        OS_KIND,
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
    // Name, version and build
    // --------------------------------------------------------

    let rows: [(&str, &str); 3] = [
        ("NAME", OS_NAME),
        ("VERSION", OS_VERSION),
        ("BUILD", OS_BUILD),
    ];

    for (index, (label, value)) in rows.iter().enumerate() {
        let y = FIRST_ROW_Y + index * LINE_HEIGHT;

        window.draw_string(
            MARGIN,
            y,
            label,
            1,
        );

        window.draw_string(
            VALUE_X,
            y,
            value,
            1,
        );

        window.fill_rect(
            MARGIN,
            y + 22,
            WIDTH - MARGIN * 2,
            1,
            RULE,
        );
    }

    // --------------------------------------------------------
    // Footer
    // --------------------------------------------------------

    window.draw_string(
        MARGIN,
        HEIGHT - 30,
        "README.TXT HAS THE FULL FEATURE LIST",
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
        syscalls::stderr(
            "Failed to create RheniumOS system info window!\n",
        );

        syscalls::exit(1);
    }

    window.set_title("System Info");

    syscalls::stdout("RheniumOS: System Info started\n");

    draw(&mut window);

    window.present();

    // The desktop closes the window (and the process) from the
    // title bar, so the app only has to stay alive.

    loop {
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
