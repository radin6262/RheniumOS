// ============================================================
// RheniumOS Control Panel
// ============================================================
//
// Opens on a home page; the FONTS button switches to the font
// window, which selects the system font. The font files themselves
// live on the boot RAM disk:
//
//     FONTS/<NAME>.TTF
//
// Clicking a row writes its path to FONT.CFG and reloads the face,
// so the preview (and every application started afterwards) uses
// the new font immediately. Applications that are already open keep
// the font they started with until they are restarted.
//
// The window is drawn entirely in Ring 3: rectangles go straight
// into the shared pixel buffer and text is rasterized by the SDK's
// font module.
//
// ============================================================

#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;

use rhenium_sdk::{
    syscalls,
    ui::{
        font,
        Color,
        Dimensions,
        Position,
        Window,
    },
};

// ============================================================
// Layout
// ============================================================

const WIDTH: usize = 560;

const HEIGHT: usize = 400;

const WINDOW_X: i32 = 340;

const WINDOW_Y: i32 = 150;

const HEADER_HEIGHT: usize = 64;

const LIST_X: usize = 16;

const LIST_Y: usize = 78;

const LIST_WIDTH: usize = WIDTH - LIST_X * 2;

const ROW_HEIGHT: usize = 28;

const PREVIEW_HEIGHT: usize = 70;

const MAX_FONTS: usize = 6;

const BUTTON_X: usize = LIST_X;

const BUTTON_Y: usize = 118;

const BUTTON_WIDTH: usize = 240;

const BUTTON_HEIGHT: usize = 104;

const BACK_X: usize = WIDTH - 96;

const BACK_Y: usize = 18;

const BACK_WIDTH: usize = 80;

const BACK_HEIGHT: usize = 30;

const NAME_CAPACITY: usize = 32;

const LISTING_CAPACITY: usize = 1024;

const PATH_CAPACITY: usize = 64;

const PREFIX: &[u8] = b"FONTS/";

// ============================================================
// Colors
// ============================================================

const BACKGROUND: Color = Color::rgb(0x1E, 0x1E, 0x26);

const HEADER: Color = Color::rgb(0x24, 0x36, 0x5A);

const PANEL: Color = Color::rgb(0x2A, 0x2A, 0x36);

const BORDER: Color = Color::rgb(0x6A, 0x6A, 0x82);

const SELECTED: Color = Color::rgb(0x2E, 0x4A, 0x8C);

// ============================================================
// Pages
// ============================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,

    Fonts,
}

// ============================================================
// Font list
// ============================================================

struct Fonts {
    names: [[u8; NAME_CAPACITY]; MAX_FONTS],

    lengths: [usize; MAX_FONTS],

    count: usize,
}

impl Fonts {
    fn name(
        &self,
        index: usize,
    ) -> &str {
        if index >= self.count {
            return "";
        }

        core::str::from_utf8(
            &self.names[index][..self.lengths[index]],
        )
        .unwrap_or("?")
    }
}

struct State {
    page: Page,

    fonts: Fonts,

    listing: [u8; LISTING_CAPACITY],
}

/// Single-threaded mutable state.
///
/// The cell is wrapped so the static can hold it: userspace here is
/// one thread per process, exactly like the other applications.
struct StateCell(
    UnsafeCell<State>,
);

unsafe impl Sync for StateCell {}

static STATE: StateCell = StateCell(UnsafeCell::new(State {
    page: Page::Home,

    fonts: Fonts {
        names: [[0; NAME_CAPACITY]; MAX_FONTS],
        lengths: [0; MAX_FONTS],
        count: 0,
    },
    listing: [0; LISTING_CAPACITY],
}));

// ============================================================
// Listing
// ============================================================

fn reload(
    state: &mut State,
) {
    let State {
        page: _,
        fonts,
        listing,
    } = state;

    fonts.count = 0;

    let Some(length) =
        syscalls::fs_list_dir(
            font::FONT_DIR.as_bytes(),
            &mut listing[..],
        )
    else {
        return;
    };

    let mut start = 0usize;

    while start < length {
        let mut end = start;

        while end < length
            && listing[end] != b'\n'
        {
            end += 1;
        }

        let line = &listing[start..end];

        // Entries are "name<TAB>size".
        let mut name_length = 0usize;

        while name_length < line.len()
            && line[name_length] != b'\t'
        {
            name_length += 1;
        }

        let name = &line[..name_length];

        let usable =
            !name.is_empty()
                && !name.ends_with(b"/")
                && fonts.count < MAX_FONTS;

        if usable {
            let count = name.len().min(NAME_CAPACITY);

            fonts.names[fonts.count][..count]
                .copy_from_slice(&name[..count]);

            fonts.lengths[fonts.count] = count;

            fonts.count += 1;
        }

        start = end + 1;
    }
}

// ============================================================
// Selection
// ============================================================

fn active_matches(
    name: &str,
) -> bool {
    let mut path = [0u8; PATH_CAPACITY];

    let count = copy_path(&mut path, name.as_bytes());

    font::active_path() == &path[..count]
}

fn copy_path(
    path: &mut [u8; PATH_CAPACITY],
    name: &[u8],
) -> usize {
    let prefix = PREFIX.len().min(PATH_CAPACITY);

    path[..prefix].copy_from_slice(&PREFIX[..prefix]);

    let count = name
        .len()
        .min(PATH_CAPACITY - prefix);

    path[prefix..prefix + count]
        .copy_from_slice(&name[..count]);

    prefix + count
}

fn select(
    state: &mut State,
    index: usize,
) -> bool {
    if index >= state.fonts.count {
        return false;
    }

    let mut path = [0u8; PATH_CAPACITY];

    let count = copy_path(
        &mut path,
        &state.fonts.names[index][..state.fonts.lengths[index]],
    );

    font::select(&path[..count])
}

// ============================================================
// Drawing
// ============================================================

fn draw_header(
    window: &mut Window,
    subtitle: &str,
) {
    window.fill_rect(
        0,
        0,
        WIDTH,
        HEADER_HEIGHT,
        HEADER,
    );

    window.draw_string(
        16,
        12,
        "CONTROL PANEL",
        2,
    );

    window.draw_string(
        16,
        44,
        subtitle,
        1,
    );

    window.fill_rect(
        LIST_X,
        HEADER_HEIGHT,
        WIDTH - LIST_X * 2,
        1,
        BORDER,
    );
}

/// Landing page: the user picks a category here first.
fn draw_home(
    window: &mut Window,
) {
    window.fill(BACKGROUND);

    draw_header(window, "SETTINGS");

    window.draw_string(
        LIST_X,
        96,
        "CATEGORIES",
        1,
    );

    window.fill_rect(
        BUTTON_X,
        BUTTON_Y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
        PANEL,
    );

    window.draw_rect(
        BUTTON_X,
        BUTTON_Y,
        BUTTON_WIDTH,
        BUTTON_HEIGHT,
        BORDER,
    );

    window.draw_string(
        BUTTON_X + 20,
        BUTTON_Y + 24,
        "FONTS",
        2,
    );

    window.draw_string(
        BUTTON_X + 20,
        BUTTON_Y + 62,
        "TTF FILES ON RAM DISK",
        1,
    );

    window.draw_string(
        LIST_X,
        HEIGHT - 30,
        "SELECT A CATEGORY TO CONFIGURE IT",
        1,
    );
}

/// Font window: lists the faces on the RAM disk and saves the pick.
fn draw_fonts(
    window: &mut Window,
    state: &State,
) {
    window.fill(BACKGROUND);

    draw_header(window, "FONTS");

    window.fill_rect(
        BACK_X,
        BACK_Y,
        BACK_WIDTH,
        BACK_HEIGHT,
        PANEL,
    );

    window.draw_rect(
        BACK_X,
        BACK_Y,
        BACK_WIDTH,
        BACK_HEIGHT,
        BORDER,
    );

    window.draw_string(
        BACK_X + 20,
        BACK_Y + 7,
        "BACK",
        1,
    );

    // --------------------------------------------------------
    // Font rows
    // --------------------------------------------------------

    if state.fonts.count == 0 {
        window.draw_string(
            LIST_X + 10,
            LIST_Y + 6,
            "NO FONTS IN FONTS/",
            1,
        );
    }

    for index in 0..state.fonts.count {
        let top = LIST_Y + index * ROW_HEIGHT;

        let active =
            active_matches(state.fonts.name(index));

        if active {
            window.fill_rect(
                LIST_X,
                top,
                LIST_WIDTH,
                ROW_HEIGHT - 2,
                SELECTED,
            );
        }

        window.draw_rect(
            LIST_X,
            top,
            LIST_WIDTH,
            ROW_HEIGHT - 2,
            BORDER,
        );

        window.draw_string(
            LIST_X + 12,
            top + 6,
            state.fonts.name(index),
            1,
        );

        if active {
            window.draw_string(
                LIST_X + LIST_WIDTH - 70,
                top + 6,
                "ACTIVE",
                1,
            );
        }
    }

    // --------------------------------------------------------
    // Preview
    // --------------------------------------------------------

    let top =
        LIST_Y + MAX_FONTS * ROW_HEIGHT + 8;

    window.fill_rect(
        LIST_X,
        top,
        LIST_WIDTH,
        PREVIEW_HEIGHT,
        PANEL,
    );

    window.draw_rect(
        LIST_X,
        top,
        LIST_WIDTH,
        PREVIEW_HEIGHT,
        BORDER,
    );

    window.draw_string(
        LIST_X + 12,
        top + 8,
        "THE QUICK BROWN FOX",
        2,
    );

    window.draw_string(
        LIST_X + 12,
        top + 50,
        "jumps over the lazy dog 0123456789",
        1,
    );

    // --------------------------------------------------------
    // Note and status
    // --------------------------------------------------------

    window.draw_string(
        LIST_X,
        330,
        "NOTE: APPS ALREADY OPEN KEEP THE LAST FONT",
        1,
    );

    window.draw_string(
        LIST_X,
        350,
        "UNTIL THEY ARE RESTARTED.",
        1,
    );

    if let Ok(path) =
        core::str::from_utf8(font::active_path())
    {
        if !path.is_empty() {
            window.draw_string(
                LIST_X,
                372,
                path,
                1,
            );
        }
    }
}

fn draw(
    window: &mut Window,
    state: &State,
) {
    match state.page {
        Page::Home => draw_home(window),

        Page::Fonts => draw_fonts(window, state),
    }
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
            "Failed to create RheniumOS control panel window!\n",
        );

        syscalls::exit(1);
    }

    window.set_title("Control Panel");

    syscalls::stdout("RheniumOS: Control Panel started\n");

    font::init();

    let state = unsafe { &mut *STATE.0.get() };

    reload(state);

    draw(&mut window, state);

    window.present();

    // --------------------------------------------------------
    // Input loop
    // --------------------------------------------------------
    //
    // Blocking on the keyboard would stop the buttons from being
    // polled, so this loop yields between hit tests instead.

    syscalls::stdout("Control Panel: LOOP_A\n");

    let mut ticks: u64 = 0;

    loop {
        let mut changed = false;

        ticks += 1;

        if ticks == 1 {
            syscalls::stdout("Control Panel: LOOP_B\n");
        }

        if ticks % 20_000 == 0 {
            syscalls::stdout("Control Panel: LOOP_N\n");
        }

        if let Some((origin_x, origin_y)) =
            syscalls::window_origin(window.id())
        {
            if ticks <= 2 {
                syscalls::stdout("Control Panel: LOOP_C\n");
            }

            let clicked = |rect: (
                usize,
                usize,
                usize,
                usize,
            )| -> bool {
                let (x, y, width, height) = rect;

                syscalls::sys_click_rect((
                    (origin_x as i64 + x as i64) as usize,
                    (origin_y as i64 + y as i64) as usize,
                    width,
                    height,
                ))
            };

            match state.page {
                Page::Home => {
                    if ticks <= 2 {
                        syscalls::stdout("CP home\n");
                    }

                    let hit = clicked((
                        BUTTON_X,
                        BUTTON_Y,
                        BUTTON_WIDTH,
                        BUTTON_HEIGHT,
                    ));

                    if ticks <= 2 {
                        syscalls::stdout("CP home done\n");
                    }

                    if hit {
                        state.page = Page::Fonts;

                        syscalls::stdout(
                            "Control Panel: FONTS clicked\n",
                        );

                        changed = true;
                    }
                }

                Page::Fonts => {
                    if clicked((
                        BACK_X,
                        BACK_Y,
                        BACK_WIDTH,
                        BACK_HEIGHT,
                    )) {
                        state.page = Page::Home;

                        changed = true;
                    } else {
                        for index in 0..state.fonts.count {
                            if clicked((
                                LIST_X,
                                LIST_Y + index * ROW_HEIGHT,
                                LIST_WIDTH,
                                ROW_HEIGHT - 2,
                            )) {
                                if select(state, index) {
                                    syscalls::stdout(
                                        "Control Panel: font selected\n",
                                    );
                                } else {
                                    syscalls::stderr(
                                        "Control Panel: font select failed\n",
                                    );
                                }

                                changed = true;

                                break;
                            }
                        }
                    }
                }
            }
        } else if ticks <= 2 {
            syscalls::stdout("Control Panel: LOOP_NONE\n");
        }

        if ticks <= 2 {
            syscalls::stdout("Control Panel: LOOP_D\n");
        }

        if changed {
            draw(&mut window, state);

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
    syscalls::stdout("CP PANIC\n");

    loop {
        core::hint::spin_loop();
    }
}
