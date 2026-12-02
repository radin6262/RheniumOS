#![no_std]

pub mod window;
pub mod compositor;
pub mod chrome;
pub mod surface;

pub use window::Window;
pub use compositor::{Compositor, WM};

pub fn init(width: usize, height: usize, fb_ptr: *mut u32) {
    Compositor::init(width, height, fb_ptr);
}

/// Process that owns the focused window, if any.
pub fn focused_owner_pid() -> Option<u64> {
    WM.lock()
        .as_ref()
        .and_then(|compositor| compositor.focused_owner_pid())
}

/// Drop all windows owned by a quitting process.
///
/// Each removed window returns its pixel buffer to the allocator.
pub fn release_windows_owned_by(pid: u64) {
    if let Some(compositor) = WM.lock().as_mut() {
        compositor.release_windows_owned_by(pid);
    }
}

/// Take the application the Start menu or taskbar asked for.
///
/// The syscall path turns the request into a new process, so an app
/// can be opened while another one is already running.
pub fn take_launch_request() -> Option<compositor::LaunchRequest> {
    WM.lock()
        .as_mut()
        .and_then(|compositor| compositor.take_launch_request())
}
