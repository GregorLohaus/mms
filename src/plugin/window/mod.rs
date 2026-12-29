use std::ffi::{CStr, c_char, c_void};

use clap_sys::ext::gui::{clap_window, clap_window_handle};

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub use x11::Desktop;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::{Desktop, keep_key};

#[cfg(target_os = "macos")]
mod cocoa;
#[cfg(target_os = "macos")]
mod cocoa_inside;
#[cfg(target_os = "macos")]
pub use cocoa::{Desktop, front_process, run_loop, with_pool};

/// Runs `f`; only macOS needs an autorelease pool around it.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn with_pool<R>(f: impl FnOnce() -> R) -> R {
    f()
}

/// Gives the main thread's run loop a turn; only macOS has one that plugins count on.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn run_loop(_wait: f64) {}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod unsupported;
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub use unsupported::Desktop;

pub type Handle = u64;

#[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(dead_code))]
pub enum WindowEvent {
    Close(Handle),
    Resized(Handle, u32, u32),
    /// Pressed with the mouse, in what the plugin draws.
    #[cfg(editors_inside)]
    Clicked(Handle),
}

/// Where an editor is that is in a window of mms's (see `Desktop::place`), in pixels from the top left of
/// what mms draws on.
#[cfg(editors_inside)]
#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    /// Its top left corner.
    pub at: (i32, i32),
    /// What of it is in sight: left, top, right and bottom.
    pub shown: [i32; 4],
    /// What mms draws over it, each the same way. The system has a plugin's window on top of all that mms
    /// draws, so it is cut out of it.
    pub over: Vec<[i32; 4]>,
}

#[cfg(windows)]
pub const CLAP_API: &CStr = clap_sys::ext::gui::CLAP_WINDOW_API_WIN32;
#[cfg(target_os = "macos")]
pub const CLAP_API: &CStr = clap_sys::ext::gui::CLAP_WINDOW_API_COCOA;
#[cfg(not(any(target_os = "macos", windows)))]
pub const CLAP_API: &CStr = clap_sys::ext::gui::CLAP_WINDOW_API_X11;

pub fn vst3_platform() -> *const c_char {
    if cfg!(windows) {
        vst3::Steinberg::kPlatformTypeHWND
    } else if cfg!(target_os = "macos") {
        vst3::Steinberg::kPlatformTypeNSView
    } else {
        vst3::Steinberg::kPlatformTypeX11EmbedWindowID
    }
}

pub fn vst3_parent(handle: Handle) -> *mut c_void {
    handle as usize as *mut c_void
}

pub fn clap_parent(handle: Handle) -> clap_window {
    #[cfg(target_os = "linux")]
    let specific = clap_window_handle { x11: handle as _ };
    #[cfg(not(target_os = "linux"))]
    let specific = clap_window_handle { ptr: handle as usize as *mut c_void };
    clap_window { api: CLAP_API.as_ptr(), specific }
}
