// ============================================================
// RheniumOS Notepad
// ============================================================
//
// A Ring 3 text editor. Typing appends to the page, backspace
// removes the last character and Enter starts a new line. Long
// lines wrap at the window edge and the page scrolls with the
// caret.
//
// Layout:
//
//     +----------------------------------------+
//     | Notepad                                |
//     | The quick brown fox                    |
//     | jumps over the lazy dog                |
//     |                                        |
//     | Ln 3, Col 15          120 bytes        |
//     +----------------------------------------+
//
// Everything lives in .bss: the user stack is a single page, so no
// text buffer may live in a stack frame.
//
// ============================================================

#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;

use rhenium_abi::{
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
// Window
// ============================================================

const WIDTH: usize = 640;

const HEIGHT: usize = 430;

const WINDOW_X: i32 = 320;

const WINDOW_Y: i32 = 170;

// ============================================================
// Layout
// ============================================================

const TEXT_X: usize = 10;

const TEXT_Y: usize = 10;

const LINE_HEIGHT: usize = 16;

/// Pixel size of the shared text face, matching
/// `Window::draw_string`'s scale 1.
const FONT_PIXEL_SIZE: f32 = 16.0;

/// Width available to one display row.
const TEXT_WIDTH: usize = WIDTH - TEXT_X * 2;

/// A display row holds at most one byte per pixel.
const MAX_ROW: usize = TEXT_WIDTH;

const STATUS_HEIGHT: usize = 22;

const TEXT_BOTTOM: usize = HEIGHT - STATUS_HEIGHT;

const VISIBLE_ROWS: usize = (TEXT_BOTTOM - TEXT_Y) / LINE_HEIGHT;

// ============================================================
// Limits
// ============================================================

const TEXT_CAPACITY: usize = 4096;

// ============================================================
// Saving
// ============================================================
//
// The page is written to the boot volume, which lives in RAM: it
// survives closing and reopening Notepad until the machine is
// switched off. The Save button always writes the same file.

const SAVE_PATH: &[u8] = b"NOTES.TXT";

const SAVE_WIDTH: usize = 72;

const SAVE_HEIGHT: usize = 16;

const SAVE_X: usize = WIDTH - SAVE_WIDTH - 8;

const SAVE_Y: usize = HEIGHT - STATUS_HEIGHT + 3;

// ============================================================
// Colors
// ============================================================

const PAGE: Color = Color::rgb(0x1E, 0x1E, 0x26);

const CARET: Color = Color::rgb(0xFF, 0xD0, 0x50);

const STATUS_FACE: Color = Color::rgb(0x3A, 0x3A, 0x46);

const STATUS_LINE: Color = Color::rgb(0x6A, 0x6A, 0x82);

const BUTTON_FACE: Color = Color::rgb(0xB8, 0xB8, 0xC4);

const BUTTON_SHADE: Color = Color::rgb(0x3A, 0x3A, 0x46);

// ============================================================
// Editor
// ============================================================

struct Editor {
    text: [u8; TEXT_CAPACITY],

    length: usize,

    /// Feedback from the last save, empty when there is nothing to say.
    note: [u8; 40],

    note_length: usize,
}

impl Editor {
    const fn new() -> Self {
        Self {
            text: [0u8; TEXT_CAPACITY],

            length: 0,

            note: [0u8; 40],

            note_length: 0,
        }
    }

    fn push(
        &mut self,
        byte: u8,
    ) -> bool {
        if self.length >= TEXT_CAPACITY {
            return false;
        }

        self.text[self.length] = byte;

        self.length += 1;

        true
    }

    fn backspace(
        &mut self,
    ) -> bool {
        if self.length == 0 {
            return false;
        }

        self.length -= 1;

        self.text[self.length] = 0;

        true
    }

    /// Write the page to the boot volume, replacing the previous copy.
    fn save(
        &mut self,
    ) -> bool {
        self.note_length = 0;

        let Some(written) = syscalls::fs_write(SAVE_PATH, &self.text[..self.length]) else {
            set_note(&mut self.note, &mut self.note_length, b"Save failed");

            return false;
        };

        let mut length = 0usize;

        push_text(&mut self.note, &mut length, "Saved NOTES.TXT (");

        push_number(&mut self.note, &mut length, written);

        push_text(
            &mut self.note,
            &mut length,
            if written == 1 {
                " byte)"
            } else {
                " bytes)"
            },
        );

        self.note_length = length;

        true
    }
}

fn set_note(
    note: &mut [u8],
    note_length: &mut usize,
    text: &[u8],
) {
    let count = text.len().min(note.len());

    note[..count].copy_from_slice(&text[..count]);

    *note_length = count;
}

struct State(
    UnsafeCell<Editor>,
);

unsafe impl Sync for State {}

static STATE: State =
    State(UnsafeCell::new(Editor::new()));

// ============================================================
// Row layout
// ============================================================
//
// The text is one byte buffer with '\n' between lines. Rows here
// are display rows: a long line is cut into pieces that fit the
// window, using the width of the glyphs in the selected face. Rows
// and lines differ once a line wraps.

/// Pen advance of one byte, matching the userspace rasterizer's
/// per-glyph movement in `Window::draw_string`.
fn glyph_advance(
    byte: u8,
) -> usize {
    let advance = font::advance(
        byte as char,
        FONT_PIXEL_SIZE,
    );

    // A character the face has no glyph for is drawn with half an
    // em of advance by the rasterizer; the caret follows suit.
    if advance <= 0.0 {
        (FONT_PIXEL_SIZE / 2.0) as usize
    } else {
        advance as usize
    }
}

/// Byte range of display row `wanted`, or `None` when the text has
/// fewer rows.
fn row_range(
    text: &[u8],
    length: usize,
    wanted: usize,
) -> Option<(usize, usize)> {
    let mut row = 0usize;

    let mut line_start = 0usize;

    loop {
        let mut line_end = line_start;

        while line_end < length
            && text[line_end] != b'\n'
        {
            line_end += 1;
        }

        let mut piece_start = line_start;

        loop {
            let mut piece_end = piece_start;

            let mut width = 0usize;

            while piece_end < line_end {
                let advance =
                    glyph_advance(text[piece_end]);

                // Always keep at least one glyph, even when it is
                // wider than the window on its own.
                if piece_end > piece_start
                    && width + advance > TEXT_WIDTH
                {
                    break;
                }

                width += advance;

                piece_end += 1;
            }

            if row == wanted {
                return Some((piece_start, piece_end));
            }

            row += 1;

            if piece_end >= line_end {
                break;
            }

            piece_start = piece_end;
        }

        if line_end >= length {
            return None;
        }

        line_start = line_end + 1;
    }
}

/// Copy display row `wanted` into `out` and return its length.
///
/// Returns `None` when the text has fewer rows.
fn layout_row(
    text: &[u8],
    length: usize,
    wanted: usize,
    out: &mut [u8; MAX_ROW],
) -> Option<usize> {
    let (start, end) = row_range(
        text,
        length,
        wanted,
    )?;

    let count = (end - start).min(MAX_ROW);

    out[..count].copy_from_slice(
        &text[start..start + count],
    );

    Some(count)
}

/// Total number of display rows, including the row the caret sits on.
fn row_count(
    text: &[u8],
    length: usize,
) -> usize {
    let mut rows = 0usize;

    while row_range(text, length, rows).is_some() {
        rows += 1;
    }

    rows.max(1)
}

/// Display row and column of the caret, which is always at the end.
fn caret_position(
    text: &[u8],
    length: usize,
) -> (usize, usize) {
    let mut row = 0usize;

    let mut caret = (0usize, 0usize);

    while let Some((start, end)) =
        row_range(text, length, row)
    {
        caret = (row, end - start);

        row += 1;
    }

    caret
}

// ============================================================
// Drawing
// ============================================================

fn draw(
    window: &mut Window,
    editor: &Editor,
) {
    window.fill(PAGE);

    let (caret_row, caret_column) =
        caret_position(
            &editor.text,
            editor.length,
        );

    let rows =
        row_count(
            &editor.text,
            editor.length,
        )
        .max(caret_row + 1);

    let scroll =
        rows.saturating_sub(VISIBLE_ROWS);

    let mut buffer = [0u8; MAX_ROW];

    for visible in 0..VISIBLE_ROWS {
        let Some(count) =
            layout_row(
                &editor.text,
                editor.length,
                scroll + visible,
                &mut buffer,
            )
        else {
            break;
        };

        let Ok(line) =
            core::str::from_utf8(&buffer[..count])
        else {
            continue;
        };

        window.draw_string(
            TEXT_X,
            TEXT_Y + visible * LINE_HEIGHT,
            line,
            1,
        );
    }

    // --------------------------------------------------------
    // Caret
    // --------------------------------------------------------

    if caret_row >= scroll {
        // The caret sits after the last glyph of its row, so its
        // position comes from the same advances the rasterizer used.
        let mut caret_x = TEXT_X;

        if let Some((start, end)) =
            row_range(
                &editor.text,
                editor.length,
                caret_row,
            )
        {
            let stop = end.min(start + caret_column);

            for &byte in &editor.text[start..stop] {
                caret_x += glyph_advance(byte);
            }
        }

        window.fill_rect(
            caret_x,
            TEXT_Y + (caret_row - scroll) * LINE_HEIGHT,
            2,
            LINE_HEIGHT - 3,
            CARET,
        );
    }

    // --------------------------------------------------------
    // Status bar
    // --------------------------------------------------------

    window.fill_rect(
        0,
        HEIGHT - STATUS_HEIGHT,
        WIDTH,
        STATUS_HEIGHT,
        STATUS_FACE,
    );

    window.fill_rect(
        0,
        HEIGHT - STATUS_HEIGHT,
        WIDTH,
        1,
        STATUS_LINE,
    );

    let mut status = [0u8; 48];

    let mut length = 0usize;

    push_text(&mut status, &mut length, "Ln ");

    push_number(
        &mut status,
        &mut length,
        caret_row + 1,
    );

    push_text(&mut status, &mut length, ", Col ");

    push_number(
        &mut status,
        &mut length,
        caret_column + 1,
    );

    push_text(&mut status, &mut length, "      ");

    push_number(
        &mut status,
        &mut length,
        editor.length,
    );

    push_text(
        &mut status,
        &mut length,
        if editor.length == 1 {
            " byte"
        } else {
            " bytes"
        },
    );

    if let Ok(text) =
        core::str::from_utf8(&status[..length])
    {
        window.draw_string(
            TEXT_X,
            HEIGHT - STATUS_HEIGHT + 6,
            text,
            1,
        );
    }

    // --------------------------------------------------------
    // Save feedback
    // --------------------------------------------------------

    if editor.note_length > 0 {
        if let Ok(note) =
            core::str::from_utf8(&editor.note[..editor.note_length])
        {
            window.draw_string(
                260,
                HEIGHT - STATUS_HEIGHT + 6,
                note,
                1,
            );
        }
    }

    // --------------------------------------------------------
    // Save button
    // --------------------------------------------------------

    window.fill_rect(
        SAVE_X,
        SAVE_Y,
        SAVE_WIDTH,
        SAVE_HEIGHT,
        BUTTON_FACE,
    );

    window.fill_rect(
        SAVE_X,
        SAVE_Y,
        SAVE_WIDTH,
        1,
        Color::WHITE,
    );

    window.fill_rect(
        SAVE_X,
        SAVE_Y + SAVE_HEIGHT - 1,
        SAVE_WIDTH,
        1,
        BUTTON_SHADE,
    );

    window.draw_string(
        SAVE_X + (SAVE_WIDTH - 32) / 2,
        SAVE_Y + 4,
        "Save",
        1,
    );
}

fn push_text(
    buffer: &mut [u8],
    length: &mut usize,
    text: &str,
) {
    for byte in text.as_bytes() {
        if *length >= buffer.len() {
            return;
        }

        buffer[*length] = *byte;

        *length += 1;
    }
}

fn push_number(
    buffer: &mut [u8],
    length: &mut usize,
    mut value: usize,
) {
    let mut digits = [0u8; 20];

    let mut count = 0usize;

    loop {
        digits[count] = b'0' + (value % 10) as u8;

        value /= 10;

        count += 1;

        if value == 0 || count == digits.len() {
            break;
        }
    }

    while count > 0 {
        count -= 1;

        if *length >= buffer.len() {
            return;
        }

        buffer[*length] = digits[count];

        *length += 1;
    }
}

// ============================================================
// Entry point
// ============================================================

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut window =
        Window::create(
            Position::new(
                WINDOW_X,
                WINDOW_Y,
            ),
            Dimensions::new(
                WIDTH,
                HEIGHT,
            ),
        );

    if window.id() == 0 {
        syscalls::stderr(
            "Failed to create RheniumOS notepad window!\n",
        );

        syscalls::exit(1);
    }

    syscalls::stdout(
        "RheniumOS: Notepad started\n",
    );

    window.set_title(
        "Notepad",
    );

    let editor =
        unsafe { &mut *STATE.0.get() };

    // Pick up whatever the previous session saved.
    if let Some(length) = syscalls::fs_read(SAVE_PATH, &mut editor.text) {
        editor.length = length.min(TEXT_CAPACITY);

        syscalls::stdout("Notepad: loaded NOTES.TXT\n");
    }

    draw(
        &mut window,
        editor,
    );

    window.present();

    // --------------------------------------------------------
    // Input loop
    // --------------------------------------------------------

    let mut buffer = [0u8; 1];

    loop {
        // Non-blocking: a blocking read would sleep until a key
        // arrives and the Save button would never be polled.
        let count =
            syscalls::read_nonblock(
                syscalls::STDIN_NONBLOCK,
                &mut buffer,
            );

        if count != 1 {
            // The Save button is hit-tested against the window's
            // current screen origin, because the title bar can be
            // dragged.
            if save_clicked(&window) {
                if editor.save() {
                    syscalls::stdout("Notepad: saved NOTES.TXT\n");
                } else {
                    syscalls::stderr("Notepad: could not save NOTES.TXT\n");
                }

                draw(
                    &mut window,
                    editor,
                );

                window.present();
            }

            syscalls::yield_now();

            continue;
        }

        let changed =
            match buffer[0] {
                // Backspace
                0x08 => editor.backspace(),

                // Enter
                b'\n' | b'\r' => editor.push(b'\n'),

                // Printable ASCII
                0x20..=0x7E => editor.push(buffer[0]),

                _ => false,
            };

        if changed {
            // The last save message describes the file as it was; the
            // page has changed since.
            editor.note_length = 0;

            draw(
                &mut window,
                editor,
            );

            window.present();
        }
    }
}

// ============================================================
// Save button hit testing
// ============================================================

fn save_clicked(
    window: &Window,
) -> bool {
    let Some((origin_x, origin_y)) = syscalls::window_origin(window.id()) else {
        return false;
    };

    syscalls::sys_click_rect((
        (origin_x + SAVE_X as i32) as usize,
        (origin_y + SAVE_Y as i32) as usize,
        SAVE_WIDTH,
        SAVE_HEIGHT,
    ))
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
