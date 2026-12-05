// ============================================================
// Boot screen
// ============================================================
//
// The first frame the kernel presents: a dark backdrop with a
// ReactOS-style atom mark, the system name and a startup line. It
// stays on screen while the window manager, PS/2 and USB come up,
// then the desktop paints over it.
//
// The mark is built from filled circles and stamped dot lines, so it
// needs no image data and stays crisp at any resolution:
//
//     orbits     three ellipses, rotated 60 degrees apart
//     nucleus    a filled circle with a lit highlight
//     electrons  small bright circles riding the orbits
//
// A segmented progress bar under the wordmark is advanced from the
// boot sequence by `show_progress`, which redraws the bar on top of
// the cached splash. Everything is drawn into the working frame,
// which is copied into the base image so the static-background
// paths see it too.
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
    r: 0x0B,
    g: 0x0F,
    b: 0x16,
    a: 255,
};

/// ReactOS blue: the orbit strokes and the nucleus.
const ACCENT: Color = Color {
    r: 0x3B,
    g: 0x8F,
    b: 0xD4,
    a: 255,
};

/// Lit highlight on the nucleus and the electron dots.
const ACCENT_LIGHT: Color = Color {
    r: 0xB8,
    g: 0xDE,
    b: 0xF7,
    a: 255,
};

/// Deep blue used for the progress-bar frame.
const ACCENT_DIM: Color = Color {
    r: 0x1E,
    g: 0x4F,
    b: 0x79,
    a: 255,
};

const BAR_FILL: Color = Color {
    r: 0x4E,
    g: 0xA6,
    b: 0xE0,
    a: 255,
};

const BAR_TRACK: Color = Color {
    r: 0x16,
    g: 0x1D,
    b: 0x28,
    a: 255,
};

const TITLE: Color = Color {
    r: 0xF2,
    g: 0xF5,
    b: 0xFA,
    a: 255,
};

const MUTED: Color = Color {
    r: 0x7E,
    g: 0x8A,
    b: 0xA0,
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

    // The mark sits a little above the middle, leaving room for the
    // wordmark and the progress bar underneath.
    let center_x =
        width as i64 / 2;

    let center_y =
        height as i64 / 2
            - height as i64 / 8;

    draw_logo(
        center_x,
        center_y,
    );

    draw_wordmark(
        width,
        center_y,
    );

    draw_bar(
        0,
    );

    copy_frame_into_base();
}

/// Advance the boot progress bar and keep the cached splash in sync.
///
/// `percent` is clamped to 0..=100. Each call rebuilds the frame from
/// the base image, so the bar never smears.
pub fn show_progress(
    percent: u8,
) {
    if !buffer::is_initialized() {
        return;
    }

    buffer::begin_frame();

    draw_bar(
        percent.min(100),
    );

    copy_frame_into_base();
}

fn draw_wordmark(
    width: usize,
    center_y: i64,
) {
    let title =
        "RheniumOS";

    let title_scale =
        3usize;

    let title_width =
        draw::text_width(
            title,
            title_scale,
        );

    draw::draw_string(
        width.saturating_sub(title_width) / 2,
        (center_y + 196).max(0) as usize,
        title,
        TITLE,
        title_scale,
    );
}

fn draw_bar(
    percent: u8,
) {
    let width =
        buffer::width();

    let height =
        buffer::height();

    let bar_width =
        (width / 2).clamp(
            220,
            480,
        );

    let bar_height =
        18usize;

    let bar_x =
        width.saturating_sub(bar_width) / 2;

    let bar_y =
        (height as i64 / 2
            - height as i64 / 8
            + 258)
            .max(0) as usize;

    // Track and frame.
    draw::draw_rect(
        bar_x,
        bar_y,
        bar_width,
        bar_height,
        BAR_TRACK,
    );

    draw::draw_border(
        bar_x,
        bar_y,
        bar_width,
        bar_height,
        ACCENT_DIM,
    );

    // Segmented fill: a solid run of ReactOS blue with track-coloured
    // notches cut through it, which reads as a row of blocks.
    let inner_width =
        bar_width.saturating_sub(2);

    let filled =
        inner_width * percent as usize / 100;

    if filled > 0 {
        draw::draw_rect(
            bar_x + 1,
            bar_y + 1,
            filled,
            bar_height - 2,
            BAR_FILL,
        );

        let mut notch =
            bar_x + 1 + 12;

        while notch < bar_x + 1 + filled {
            draw::draw_rect(
                notch,
                bar_y + 1,
                4,
                bar_height - 2,
                BAR_TRACK,
            );

            notch += 16;
        }
    }

    // Status line: "starting up..." on the left, progress on the right.
    // The line is cleared first, because the cached splash already holds
    // the previous percentage.
    draw::draw_rect(
        bar_x,
        bar_y + bar_height,
        bar_width,
        24,
        BACKGROUND,
    );

    let status =
        "starting up...";

    draw::draw_string(
        bar_x,
        bar_y + bar_height + 10,
        status,
        MUTED,
        1,
    );

    let percent_text =
        percent_text(
            percent,
        );

    let percent_width =
        draw::text_width(
            &percent_text,
            1,
        );

    draw::draw_string(
        bar_x + bar_width - percent_width,
        bar_y + bar_height + 10,
        &percent_text,
        MUTED,
        1,
    );
}

fn percent_text(
    percent: u8,
) -> alloc::string::String {
    use alloc::format;

    format!(
        "{}%",
        percent,
    )
}

// ============================================================
// Atom mark
// ============================================================

/// Cosine and sine of every 15 degrees, scaled by 1000.
const COS: [i64; 24] = [
    1000, 966, 866, 707, 500, 259, 0, -259, -500, -707, -866, -966, -1000, -966, -866, -707,
    -500, -259, 0, 259, 500, 707, 866, 966,
];

const SIN: [i64; 24] = [
    0, 259, 500, 707, 866, 966, 1000, 966, 866, 707, 500, 259, 0, -259, -500, -707, -866, -966,
    -1000, -966, -866, -707, -500, -259,
];

/// Draw the three-orbit atom mark.
fn draw_logo(
    cx: i64,
    cy: i64,
) {
    const ORBIT_A: i64 = 178;
    const ORBIT_B: i64 = 56;

    // 0, 60 and 120 degrees.
    for (ring, angle) in [0usize, 4, 8].into_iter().enumerate() {
        let (start_x, start_y) =
            orbit_point(
                cx,
                cy,
                ORBIT_A,
                ORBIT_B,
                angle,
                0,
            );

        let mut previous =
            (start_x, start_y);

        for step in 1..=24 {
            let point =
                orbit_point(
                    cx,
                    cy,
                    ORBIT_A,
                    ORBIT_B,
                    angle,
                    step % 24,
                );

            dot_line(
                previous.0,
                previous.1,
                point.0,
                point.1,
                3,
                3,
                ACCENT,
            );

            previous = point;
        }

        // One electron per orbit, parked at a different phase so the
        // mark does not look rotationally symmetric.
        let electron_phase =
            [2usize, 10, 16][ring];

        let (electron_x, electron_y) =
            orbit_point(
                cx,
                cy,
                ORBIT_A,
                ORBIT_B,
                angle,
                electron_phase,
            );

        fill_circle(
            electron_x,
            electron_y,
            11,
            ACCENT_LIGHT,
        );
    }

    // Nucleus on top of the orbit crossings.
    fill_circle(
        cx,
        cy,
        30,
        ACCENT,
    );

    fill_circle(
        cx - 9,
        cy - 10,
        12,
        ACCENT_LIGHT,
    );
}

/// A point on an ellipse rotated by `angle` (an index into COS/SIN).
fn orbit_point(
    cx: i64,
    cy: i64,
    semi_major: i64,
    semi_minor: i64,
    angle: usize,
    phase: usize,
) -> (i64, i64) {
    let u =
        semi_major * COS[phase] / 1000;

    let v =
        semi_minor * SIN[phase] / 1000;

    let cos =
        COS[angle];

    let sin =
        SIN[angle];

    (
        cx + (u * cos - v * sin) / 1000,
        cy + (u * sin + v * cos) / 1000,
    )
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
