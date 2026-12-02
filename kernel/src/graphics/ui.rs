// ============================================================
// Boot screen
// ============================================================
//
// The first frame the kernel presents: a dark backdrop with the
// Rust crab, the system name and a startup line. It stays on
// screen while the window manager, PS/2 and USB come up, then the
// desktop paints over it.
//
// The crab is built from filled circles and stamped dot lines, so
// it needs no image data and stays crisp at any resolution:
//
//     shell     three overlapping circles make a wide dome
//     claws     a circle with a bite taken out of it
//     legs      tapered dot lines under the shell
//     eyes      white circles with a pupil and a glint
//
// Everything is drawn into the working frame, which is copied into
// the base image so the static-background paths see it too.
//
// ============================================================

use super::{
    buffer,
    draw,
    Color,
};

// ============================================================
// Palette
// ============================================================

const BACKGROUND: Color = Color {
    r: 0x12,
    g: 0x14,
    b: 0x1B,
    a: 255,
};

const SHELL: Color = Color {
    r: 0xC4,
    g: 0x52,
    b: 0x1F,
    a: 255,
};

const SHELL_DARK: Color = Color {
    r: 0x8F,
    g: 0x36,
    b: 0x15,
    a: 255,
};

const SHELL_LIGHT: Color = Color {
    r: 0xE0,
    g: 0x7A,
    b: 0x3C,
    a: 255,
};

const EYE: Color = Color {
    r: 0xF7,
    g: 0xF0,
    b: 0xE8,
    a: 255,
};

const PUPIL: Color = Color {
    r: 0x14,
    g: 0x16,
    b: 0x1C,
    a: 255,
};

const TITLE: Color = Color {
    r: 0xF2,
    g: 0xF4,
    b: 0xF8,
    a: 255,
};

const MUTED: Color = Color {
    r: 0x8A,
    g: 0x92,
    b: 0xA6,
    a: 255,
};

// ============================================================
// Boot screen
// ============================================================

pub fn build_base() {
    buffer::begin_frame();

    let width = buffer::width();

    let height = buffer::height();

    draw::draw_rect(
        0,
        0,
        width,
        height,
        BACKGROUND,
    );

    // The crab sits a little above the middle, leaving room for the
    // wordmark underneath.
    let center_x =
        width as i64 / 2;

    let center_y =
        height as i64 / 2
            - height as i64 / 12;

    draw_crab(
        center_x,
        center_y,
    );

    draw_wordmark(
        width,
        center_y,
    );

    copy_frame_into_base();
}

fn draw_wordmark(
    width: usize,
    center_y: i64,
) {
    let title =
        "RustyOS";

    let title_scale =
        3usize;

    let title_width =
        draw::text_width(
            title,
            title_scale,
        );

    draw::draw_string(
        width.saturating_sub(title_width) / 2,
        (center_y + 168).max(0) as usize,
        title,
        TITLE,
        title_scale,
    );

    let subtitle =
        "starting up...";

    let subtitle_width =
        draw::text_width(
            subtitle,
            1,
        );

    draw::draw_string(
        width.saturating_sub(subtitle_width) / 2,
        (center_y + 228).max(0) as usize,
        subtitle,
        MUTED,
        1,
    );
}

// ============================================================
// Crab
// ============================================================

fn draw_crab(
    cx: i64,
    cy: i64,
) {
    // --------------------------------------------------------
    // Legs: three per side, angled away from the shell.
    // --------------------------------------------------------

    for leg in 0..3 {
        let spread =
            leg * 16;

        dot_line(
            cx - 58,
            cy + 52,
            cx - 108,
            cy + 82 + spread,
            12,
            8,
            SHELL_DARK,
        );

        dot_line(
            cx + 58,
            cy + 52,
            cx + 108,
            cy + 82 + spread,
            12,
            8,
            SHELL_DARK,
        );
    }

    // --------------------------------------------------------
    // Claws and arms.
    // --------------------------------------------------------

    for side in [-1i64, 1] {
        // Arm out of the shell.
        dot_line(
            cx + side * 70,
            cy + 2,
            cx + side * 112,
            cy - 20,
            16,
            14,
            SHELL,
        );

        // Claw body, then a bite out of it so the pincer opens up
        // and away from the shell. The bite uses the flat backdrop
        // colour, which is why the boot background is a solid fill.
        fill_circle(
            cx + side * 128,
            cy - 52,
            42,
            SHELL,
        );

        fill_circle(
            cx + side * 142,
            cy - 78,
            26,
            BACKGROUND,
        );
    }

    // --------------------------------------------------------
    // Shell: a wide dome made of three overlapping circles.
    // --------------------------------------------------------

    fill_circle(
        cx,
        cy + 10,
        74,
        SHELL,
    );

    fill_circle(
        cx - 54,
        cy + 24,
        54,
        SHELL,
    );

    fill_circle(
        cx + 54,
        cy + 24,
        54,
        SHELL,
    );

    // --------------------------------------------------------
    // Eyes: white, with a pupil, a glint and a lit brow.
    // --------------------------------------------------------

    for side in [-1i64, 1] {
        fill_circle(
            cx + side * 32,
            cy - 24,
            24,
            EYE,
        );

        fill_circle(
            cx + side * 32,
            cy - 21,
            11,
            PUPIL,
        );

        fill_circle(
            cx + side * 32 + 4,
            cy - 25,
            4,
            EYE,
        );
    }

    // --------------------------------------------------------
    // Antennae with little tips.
    // --------------------------------------------------------

    for side in [-1i64, 1] {
        dot_line(
            cx + side * 40,
            cy - 40,
            cx + side * 58,
            cy - 82,
            5,
            4,
            SHELL_DARK,
        );

        fill_circle(
            cx + side * 58,
            cy - 84,
            7,
            SHELL_LIGHT,
        );
    }
}

// ============================================================
// Drawing primitives
// ============================================================

/// Fill a circle with horizontal spans.
///
/// No antialiasing: at logo size the steps read as deliberate pixel
/// edges, and the kernel path never needs floating point here.
fn fill_circle(
    cx: i64,
    cy: i64,
    radius: i64,
    color: Color,
) {
    if radius <= 0 {
        return;
    }

    let screen_width =
        buffer::width() as i64;

    let screen_height =
        buffer::height() as i64;

    for dy in -radius..=radius {
        let inner =
            radius * radius - dy * dy;

        if inner <= 0 {
            continue;
        }

        let half =
            isqrt(inner as u64) as i64;

        let y =
            cy + dy;

        if y < 0 || y >= screen_height {
            continue;
        }

        let left =
            (cx - half).max(0);

        let right =
            (cx + half + 1).min(screen_width);

        if right <= left {
            continue;
        }

        draw::draw_rect(
            left as usize,
            y as usize,
            (right - left) as usize,
            1,
            color,
        );
    }
}

/// Stamp circles of a tapering radius along a segment, which makes a
/// thick line without any distance math per pixel.
fn dot_line(
    start_x: i64,
    start_y: i64,
    end_x: i64,
    end_y: i64,
    start_radius: i64,
    end_radius: i64,
    color: Color,
) {
    let dx =
        end_x - start_x;

    let dy =
        end_y - start_y;

    let distance =
        isqrt((dx * dx + dy * dy).max(0) as u64) as i64;

    let steps =
        (distance / 3).max(2);

    for step in 0..=steps {
        let x =
            start_x + dx * step / steps;

        let y =
            start_y + dy * step / steps;

        let radius =
            start_radius
                + (end_radius - start_radius) * step / steps;

        fill_circle(
            x,
            y,
            radius,
            color,
        );
    }
}

/// Integer square root by Newton iteration.
fn isqrt(
    value: u64,
) -> u64 {
    if value < 2 {
        return value;
    }

    let mut x =
        value;

    let mut y =
        (x + 1) / 2;

    while y < x {
        x = y;

        y = (x + value / x) / 2;
    }

    x
}

// ============================================================
// Base image
// ============================================================

fn copy_frame_into_base() {
    unsafe {
        let frame =
            core::slice::from_raw_parts(
                buffer::frame_ptr(),
                buffer::frame_len(),
            );

        let base =
            buffer::base_mut();

        let length =
            base.len().min(frame.len());

        base[..length]
            .copy_from_slice(
                &frame[..length],
            );
    }
}
