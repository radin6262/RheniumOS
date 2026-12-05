// ============================================================
// RheniumOS Pictures
// ============================================================
//
// A PNG viewer. It lists the picture files in the boot volume's
// PICTURES/ directory, decodes the selected PNG with the SDK's
// streaming decoder and scales it into the window: small images are
// enlarged by an integer factor, large ones are reduced to fit.
//
//     N / right arrow     next picture
//     P / left arrow      previous picture
//     Space               next picture
//
// When a file cannot be decoded the window says why, instead of
// staying blank: a different file format, a PNG feature the decoder
// does not support, a damaged file, or a file too large to load.
//
// The decoder hands back one scanline at a time, so the image is
// written straight into the shared window buffer: no second copy of
// the picture is ever held in memory.
//
// Everything lives in .bss, because the user stack is small.
//
// ============================================================

#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;
use core::str;

use rhenium_sdk::{
    image,
    syscalls,
    ui::{
        Color,
        Dimensions,
        Position,
        Window,
    },
};

// ============================================================
// Window layout
// ============================================================

const WINDOW_X: i32 = 300;

const WINDOW_Y: i32 = 116;

const WINDOW_WIDTH: usize = 420;

const WINDOW_HEIGHT: usize = 360;

const MARGIN: usize = 6;

const STATUS_HEIGHT: usize = 22;

const IMAGE_WIDTH: usize = WINDOW_WIDTH - 2 * MARGIN;

const IMAGE_HEIGHT: usize = WINDOW_HEIGHT - 2 * MARGIN - STATUS_HEIGHT;

/// Largest source width the viewer can decode.
const MAX_SOURCE_WIDTH: usize = 4096;

/// Largest PNG file the viewer will load into memory (1 MiB).
const FILE_CAPACITY: usize = 1024 * 1024;

const SCRATCH_CAPACITY: usize = image::scratch_bytes(MAX_SOURCE_WIDTH);

const MAX_PICTURES: usize = 8;

const NAME_CAPACITY: usize = 64;

const BACKDROP: Color = Color::rgb(0x1A, 0x1D, 0x24);

// ============================================================
// State
// ============================================================

struct State {
    file: [u8; FILE_CAPACITY],

    scratch: [u8; SCRATCH_CAPACITY],

    row: [u32; MAX_SOURCE_WIDTH],

    listing: [u8; 2048],

    names: [[u8; NAME_CAPACITY]; MAX_PICTURES],

    lengths: [usize; MAX_PICTURES],

    count: usize,

    index: usize,
}

impl State {
    const fn new() -> Self {
        Self {
            file: [0; FILE_CAPACITY],

            scratch: [0; SCRATCH_CAPACITY],

            row: [0; MAX_SOURCE_WIDTH],

            listing: [0; 2048],

            names: [[0; NAME_CAPACITY]; MAX_PICTURES],

            lengths: [0; MAX_PICTURES],

            count: 0,

            index: 0,
        }
    }
}

struct StateCell(
    UnsafeCell<State>,
);

// The application is a single-threaded Ring 3 process.
unsafe impl Sync for StateCell {}

static STATE: StateCell =
    StateCell(UnsafeCell::new(State::new()));

// ============================================================
// Filesystem
// ============================================================

mod fs {
    use core::arch::asm;

    const SYS_FS_LIST_DIR: u64 = 202;

    const SYS_FS_READ: u64 = 201;

    pub fn list_dir(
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

    pub fn read(
        path: &[u8],
        buffer: &mut [u8],
    ) -> Option<usize> {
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
}

// ============================================================
// Picture list
// ============================================================

/// Extensions the viewer offers. Only PNG can actually be decoded;
/// the others are listed so the window can say they are unsupported.
const EXTENSIONS: [&[u8]; 7] = [
    b"png", b"bmp", b"jpg", b"jpeg", b"gif", b"tga", b"webp",
];

fn is_png(
    name: &[u8],
) -> bool {
    extension(name) == Some(b"png")
}

/// Lower-cased extension of a file name, if any.
fn extension(
    name: &[u8],
) -> Option<&[u8]> {
    let dot =
        name.iter().rposition(|&byte| byte == b'.')?;

    let extension =
        name.get(dot + 1..)?;

    Some(extension)
}

fn is_picture(
    name: &[u8],
) -> bool {
    let Some(extension) = extension(name) else {
        return false;
    };

    EXTENSIONS
        .iter()
        .any(|known| {
            known.len() == extension.len()
                && known
                    .iter()
                    .zip(extension.iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        })
}

/// Parse "name<TAB>size<LF>" lines and keep the picture entries.
fn refresh_list(
    state: &mut State,
) {
    state.count = 0;

    state.index = 0;

    let Some(length) = fs::list_dir(
        b"PICTURES/",
        &mut state.listing,
    ) else {
        return;
    };

    let listing =
        &state.listing[..length];

    let mut start = 0usize;

    while start < listing.len()
        && state.count < MAX_PICTURES
    {
        let Some(tab) = listing[start..]
            .iter()
            .position(|&byte| byte == b'\t')
        else {
            break;
        };

        let end =
            listing[start..]
                .iter()
                .position(|&byte| byte == b'\n')
                .unwrap_or(listing.len() - start)
                + start;

        let name =
            &listing[start..start + tab];

        if is_picture(name) {
            let slot =
                &mut state.names[state.count];

            let length =
                name.len().min(NAME_CAPACITY);

            slot[..length]
                .copy_from_slice(&name[..length]);

            state.lengths[state.count] = length;

            state.count += 1;
        }

        start = end + 1;
    }
}

// ============================================================
// Rendering
// ============================================================

fn show_message(
    window: &mut Window,
    title: &str,
    detail: &str,
) {

    window.fill(BACKDROP);

    window.draw_string(
        MARGIN + 10,
        40,
        title,
        2,
    );

    window.draw_string(
        MARGIN + 10,
        82,
        detail,
        1,
    );

    window.present();

}

fn error_text(
    error: image::PngError,
) -> &'static str {
    match error {
        image::PngError::NotPng => "The file is not a PNG image",

        image::PngError::Unsupported => "Unsupported PNG (16-bit or interlaced)",

        image::PngError::TooLarge => "The image is too large to decode",

        image::PngError::Damaged => "The PNG data is damaged",
    }
}

/// Destination size for an image: enlarge small pictures by an
/// integer factor, shrink large ones to fit the image area.
fn fit(
    width: usize,
    height: usize,
) -> (usize, usize) {
    if width <= IMAGE_WIDTH && height <= IMAGE_HEIGHT {
        let scale =
            (IMAGE_WIDTH / width)
                .min(IMAGE_HEIGHT / height)
                .max(1);

        return (width * scale, height * scale);
    }

    // Preserve the aspect ratio while fitting, using integer maths.
    if IMAGE_WIDTH * height <= IMAGE_HEIGHT * width {
        let drawn = (IMAGE_WIDTH * height / width).max(1);

        (IMAGE_WIDTH, drawn)
    } else {
        let drawn = (IMAGE_HEIGHT * width / height).max(1);

        (drawn, IMAGE_HEIGHT)
    }
}

fn show(
    state: &mut State,
    window: &mut Window,
) {
    window.fill(BACKDROP);

    if state.count == 0 {
        window.draw_string(
            MARGIN + 10,
            40,
            "No pictures found",
            2,
        );

        window.draw_string(
            MARGIN + 10,
            82,
            "Drop PNG files into files/PICTURES and rebuild",
            1,
        );

        window.present();

        return;
    }

    let name_length =
        state.lengths[state.index];

    let name =
        &state.names[state.index][..name_length];

    syscalls::stdout("Pictures: showing ");

    syscalls::stdout(str::from_utf8(name).unwrap_or("?"));

    syscalls::stdout("\n");

    // --------------------------------------------------------
    // Path: PICTURES/NAME
    // --------------------------------------------------------

    let mut path =
        [0u8; NAME_CAPACITY + 12];

    let prefix =
        b"PICTURES/";

    path[..prefix.len()]
        .copy_from_slice(prefix);

    path[prefix.len()..prefix.len() + name_length]
        .copy_from_slice(name);

    let path_length =
        prefix.len() + name_length;

    let Some(length) = fs::read(
        &path[..path_length],
        &mut state.file,
    ) else {
        show_message(
            window,
            "Can't open",
            "The file could not be read",
        );

        return;
    };

    if length >= FILE_CAPACITY {
        show_message(
            window,
            "Can't open",
            "The file is too large to load",
        );

        return;
    }

    // --------------------------------------------------------
    // Only PNG can be decoded; say so for everything else.
    // --------------------------------------------------------

    if !is_png(name) {
        syscalls::stdout(
            "Pictures: only PNG pictures are supported\n",
        );

        show_message(
            window,
            "Can't show",
            "Only PNG files are supported",
        );

        return;
    }

    let info = match image::png_size(&state.file[..length]) {
        Ok(info) => info,

        Err(error) => {
            syscalls::stdout("Pictures: the PNG could not be decoded\n");

            show_message(
                window,
                "Can't show",
                error_text(error),
            );

            return;
        }
    };

    if info.width > MAX_SOURCE_WIDTH {
        show_message(
            window,
            "Can't show",
            "The image is wider than 4096 pixels",
        );

        return;
    }

    // --------------------------------------------------------
    // Fit the picture into the image area.
    // --------------------------------------------------------

    let (drawn_width, drawn_height) =
        fit(info.width, info.height);

    let origin_x =
        MARGIN + (IMAGE_WIDTH - drawn_width) / 2;

    let origin_y =
        MARGIN + (IMAGE_HEIGHT - drawn_height) / 2;

    // --------------------------------------------------------
    // Decode one scanline at a time, straight into the window.
    // --------------------------------------------------------

    let source_width =
        info.width;

    let source_height =
        info.height;

    let decoded = {
        let width =
            window.width();

        let buffer =
            window.buffer_mut();

        let right =
            origin_x + drawn_width;

        let bottom =
            origin_y + drawn_height;

        image::decode_png(
            &state.file[..length],
            &mut state.scratch,
            &mut state.row,
            |y, pixels| {
                // Each source row covers this band of destination
                // rows; upscaling repeats it, downscaling may land
                // several source rows on the same destination row.
                let top =
                    origin_y + y * drawn_height / source_height;

                let end =
                    (origin_y + (y + 1) * drawn_height / source_height)
                        .max(top + 1)
                        .min(bottom);

                if top >= bottom {
                    return;
                }

                for screen_y in top..end {
                    let row_start =
                        screen_y * width;

                    for offset in 0..drawn_width {
                        let source_x =
                            offset * source_width / drawn_width;

                        let screen_x =
                            origin_x + offset;

                        if screen_x >= right
                            || source_x >= pixels.len()
                        {
                            break;
                        }

                        buffer[row_start + screen_x] =
                            pixels[source_x];
                    }
                }
            },
        )
    };

    if let Err(error) = decoded {
        show_message(
            window,
            "Can't show",
            error_text(error),
        );

        return;
    }

    // --------------------------------------------------------
    // Status line.
    // --------------------------------------------------------

    let mut status =
        [0u8; 80];

    let mut length =
        0usize;

    push_str(
        &mut status,
        &mut length,
        name,
    );

    push_str(
        &mut status,
        &mut length,
        b"  ",
    );

    push_usize(
        &mut status,
        &mut length,
        info.width,
    );

    push_str(
        &mut status,
        &mut length,
        b"x",
    );

    push_usize(
        &mut status,
        &mut length,
        info.height,
    );

    push_str(
        &mut status,
        &mut length,
        b"   ",
    );

    push_usize(
        &mut status,
        &mut length,
        state.index + 1,
    );

    push_str(
        &mut status,
        &mut length,
        b"/",
    );

    push_usize(
        &mut status,
        &mut length,
        state.count,
    );

    push_str(
        &mut status,
        &mut length,
        b"   N: next",
    );

    let text =
        str::from_utf8(&status[..length])
            .unwrap_or("Pictures");

    window.draw_string(
        MARGIN,
        WINDOW_HEIGHT - STATUS_HEIGHT + 3,
        text,
        1,
    );

    window.present();
}

fn push_str(
    buffer: &mut [u8; 80],
    length: &mut usize,
    text: &[u8],
) {
    for &byte in text {
        push_byte(buffer, length, byte);
    }
}

fn push_usize(
    buffer: &mut [u8; 80],
    length: &mut usize,
    value: usize,
) {
    let mut digits =
        [0u8; 20];

    let mut count =
        0usize;

    let mut value =
        value;

    if value == 0 {
        push_byte(buffer, length, b'0');

        return;
    }

    while value > 0 && count < digits.len() {
        digits[count] = b'0' + (value % 10) as u8;

        value /= 10;

        count += 1;
    }

    while count > 0 {
        count -= 1;

        push_byte(buffer, length, digits[count]);
    }
}

fn push_byte(
    buffer: &mut [u8; 80],
    length: &mut usize,
    byte: u8,
) {
    if *length < buffer.len() {
        buffer[*length] = byte;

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
                WINDOW_WIDTH,
                WINDOW_HEIGHT,
            ),
        );

    if window.id() == 0 {
        syscalls::stderr(
            "Failed to create RheniumOS pictures window!\n",
        );

        syscalls::exit(1);
    }

    syscalls::stdout(
        "RheniumOS: Pictures started\n",
    );

    window.set_title(
        "Pictures",
    );

    let state =
        unsafe { &mut *STATE.0.get() };

    refresh_list(state);

    show(state, &mut window);

    let mut key =
        [0u8; 1];

    loop {
        let read =
            syscalls::read(0, &mut key);

        if read != 1 {
            continue;
        }

        match key[0] {
            // N, Space and the right arrow.
            b'n' | b'N' | b' ' | 0x12 => {
                if state.count > 1 {
                    state.index =
                        (state.index + 1) % state.count;

                    show(state, &mut window);
                }
            }

            // P and the left arrow.
            b'p' | b'P' | 0x11 => {
                if state.count > 1 {
                    state.index =
                        (state.index + state.count - 1) % state.count;

                    show(state, &mut window);
                }
            }

            _ => {}
        }
    }
}

#[panic_handler]
fn panic(
    _info: &PanicInfo,
) -> ! {
    syscalls::stdout("Pictures: panicked\n");

    loop {
        core::hint::spin_loop();
    }
}
