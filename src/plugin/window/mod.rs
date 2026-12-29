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

/// What is left of `rect` without `hole`: up to four rectangles, none over another.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn without(rect: [i32; 4], hole: [i32; 4]) -> impl Iterator<Item = [i32; 4]> {
    let [left, top, right, bottom] = rect;
    let (from, to) = (hole[1].clamp(top, bottom), hole[3].clamp(top, bottom));
    let apart = hole[0] >= right || hole[2] <= left || from >= to;
    let parts = if apart {
        [rect, [0; 4], [0; 4], [0; 4]]
    } else {
        [[left, top, right, from], [left, to, right, bottom], [left, from, hole[0], to], [hole[2], from, right, to]]
    };
    parts.into_iter().filter(|[left, top, right, bottom]| left < right && top < bottom)
}

/// What of an editor is in sight, as rectangles none of which is over another, in pixels of mms's window.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn in_sight(place: &Place) -> Vec<[i32; 4]> {
    let all = without(place.shown, [0; 4]).collect();
    place.over.iter().fold(all, |left: Vec<_>, hole| left.into_iter().flat_map(|rect| without(rect, *hole)).collect())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_in(rects: &[[i32; 4]], x: f64, y: f64) -> bool {
    rects.iter().any(|[left, top, right, bottom]| x >= f64::from(*left) && x < f64::from(*right) && y >= f64::from(*top) && y < f64::from(*bottom))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    fn area(rects: &[[i32; 4]]) -> i32 {
        rects.iter().map(|[left, top, right, bottom]| (right - left) * (bottom - top)).sum()
    }

    #[test]
    fn what_is_over_an_editor_is_neither_seen_nor_clicked_through_it() {
        let place = |over: &[[i32; 4]]| Place { at: (100, 50), shown: [100, 50, 300, 250], over: over.to_vec() };
        assert_eq!(in_sight(&place(&[])), [[100, 50, 300, 250]]);
        // One in the middle, one over a corner, one beside it, and one over another.
        let over = [[150, 100, 200, 150], [280, 200, 400, 400], [300, 50, 350, 90], [180, 120, 220, 170]];
        let seen = in_sight(&place(&over));
        for x in 90..310 {
            for y in 40..260 {
                let at = |r: &[i32; 4]| x >= r[0] && x < r[2] && y >= r[1] && y < r[3];
                let expected = at(&[100, 50, 300, 250]) && !over.iter().any(at);
                assert_eq!(is_in(&seen, f64::from(x), f64::from(y)), expected, "{x} {y}");
                assert!(seen.iter().filter(|r| at(r)).count() < 2, "no two are over one another");
            }
        }
        assert_eq!(area(&seen), 200 * 200 - 50 * 50 - 20 * 50 - 40 * 50 + 20 * 30);
        assert!(in_sight(&place(&[[0, 0, 1000, 1000]])).is_empty(), "covered altogether");
        assert!(in_sight(&Place { at: (0, 0), shown: [10, 10, 10, 40], over: Vec::new() }).is_empty(), "none of it is in sight");
    }
}
