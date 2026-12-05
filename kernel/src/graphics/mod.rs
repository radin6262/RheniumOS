mod buffer;
mod color;
mod draw;
mod ui;

use bootloader_api::info::FrameBuffer;

pub use color::Color;

pub use draw::{
    clear_screen,
    draw_border,
    draw_char,
    draw_pixel,
    draw_pixel_alpha,
    draw_progress_bar,
    draw_rect,
    draw_status_dot,
    draw_string,
    text_width,
};

pub use buffer::{
    begin_frame,
    present,
};

// pub fn init(
//     framebuffer: &mut FrameBuffer,
// ) {
//     crate::font::init();
//
//     buffer::init(
//         framebuffer,
//     );
//
//     //
//     // Build the static Rhenium background + panel.
//     //
//     ui::build_base();
//
//     //
//     // Show the completed initial frame.
//     //
//     buffer::present(
//         framebuffer,
//     );
// }
pub fn init(
    framebuffer: &mut FrameBuffer,
) {
    crate::serial::write_str("graphics: before font init\n");

    crate::font::init();

    crate::serial::write_str("graphics: font init OK\n");

    buffer::init(framebuffer);

    crate::serial::write_str("graphics: buffer init OK\n");

    ui::build_base();

    crate::serial::write_str("graphics: UI build OK\n");

    // Start the splash with the bar already moving: the boot sequence
    // advances it as each subsystem comes up.
    ui::show_progress(15);

    buffer::present(framebuffer);

    crate::serial::write_str("graphics: present OK\n");
}

/// Advance the boot progress bar and push the splash out again.
///
/// The boot sequence calls this as each subsystem comes up, so the
/// splash stays on screen instead of freezing at zero.
pub fn boot_progress(
    framebuffer: &mut FrameBuffer,
    percent: u8,
) {
    ui::show_progress(percent);

    buffer::present(framebuffer);
}

pub fn width() -> usize {
    buffer::width()
}

pub fn height() -> usize {
    buffer::height()
}