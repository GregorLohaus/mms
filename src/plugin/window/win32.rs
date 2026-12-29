//! Plugin editor windows on Windows. In mms each is a child of its window, without a frame, put where the
//! window that mms draws around it is (`ui::plugin_window`). Without a window of mms's to be in, as in
//! tests, it is one of the system's.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, COLOR_WINDOW, CombineRgn, CreateRectRgn, DeleteObject, GetStockObject, HBRUSH, RGN_DIFF, SetWindowRgn};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, MSG,
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, IDC_ARROW, IsChild, LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, PostMessageW, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_PARENTNOTIFY, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_DLGMODALFRAME, WS_EX_NOPARENTNOTIFY, WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_THICKFRAME, WS_VISIBLE,
};

use super::{Handle, Place, WindowEvent};

thread_local! {
    static EVENTS: RefCell<Vec<WindowEvent>> = const { RefCell::new(Vec::new()) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

const CLASS: &str = "mms-plugin-editor";
/// The class of those in mms's window.
const INNER: &str = "mms-plugin-editor-inside";

/// mms's window, which editors are in.
fn outside() -> Option<HWND> {
    crate::platform::window().map(|w| w as HWND)
}

/// The procedure of a window in mms's.
unsafe extern "system" fn inside(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match message {
            // A press in a window of the plugin's, which it hears of too.
            WM_PARENTNOTIFY if matches!(wparam as u32 & 0xffff, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) => {
                EVENTS.with(|e| e.borrow_mut().push(WindowEvent::Clicked(hwnd as Handle)));
                0
            }
            // Which cursor the plugin's windows have is for them to say, not for mms, which would be asked first.
            WM_SETCURSOR => {
                if wparam as HWND != hwnd {
                    return 0;
                }
                SetCursor(LoadCursorW(ptr::null_mut(), IDC_ARROW));
                1
            }
            // Keys the plugin has no use for and hands on are mms's: its shortcuts, Space first of all.
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                hand_on(message, wparam, lparam);
                0
            }
            // mms makes these of the keys itself.
            WM_CHAR => 0,
            _ => procedure(hwnd, message, wparam, lparam),
        }
    }
}

/// Gives mms's window a key. Not sent, as mms may be waiting for a plugin.
fn hand_on(message: u32, wparam: WPARAM, lparam: LPARAM) {
    if let Some(outside) = outside() {
        unsafe { PostMessageW(outside, message, wparam, lparam) };
    }
}

/// Has mms take the key `msg` is of, if it is for a plugin in its window: says whether it was. For while the
/// computer's keyboard plays notes. The plugin keeps the focus, but hears nothing of what is typed.
pub fn keep_key(msg: &MSG) -> bool {
    let key = matches!(msg.message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP);
    let ours = key && outside().is_some_and(|outside| unsafe { IsChild(outside, msg.hwnd) } != 0);
    if ours {
        hand_on(msg.message, msg.wParam, msg.lParam);
    }
    ours
}

fn is_inside(hwnd: HWND) -> bool {
    unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CHILD != 0 }
}

fn has_focus(hwnd: HWND) -> bool {
    unsafe {
        let focus = GetFocus();
        !focus.is_null() && (focus == hwnd || IsChild(hwnd, focus) != 0)
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_CLOSE => {
            EVENTS.with(|e| e.borrow_mut().push(WindowEvent::Close(hwnd as Handle)));
            0
        }
        WM_SIZE => {
            let (w, h) = ((lparam & 0xffff) as u32, ((lparam >> 16) & 0xffff) as u32);
            if w > 0 && h > 0 {
                EVENTS.with(|e| e.borrow_mut().push(WindowEvent::Resized(hwnd as Handle, w, h)));
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn style(resizable: bool) -> u32 {
    let base = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
    if resizable { base } else { base & !(WS_THICKFRAME | WS_MAXIMIZEBOX) }
}

fn outer(width: u32, height: u32, style: u32) -> (i32, i32) {
    let mut rect = RECT { left: 0, top: 0, right: width.max(1) as i32, bottom: height.max(1) as i32 };
    unsafe { AdjustWindowRectEx(&mut rect, style, 0, WS_EX_DLGMODALFRAME) };
    (rect.right - rect.left, rect.bottom - rect.top)
}

pub struct Desktop {
    class: Vec<u16>,
    inner: Vec<u16>,
    /// Where each editor in mms's window was last put; none for one that is hidden.
    places: RefCell<HashMap<Handle, Option<Place>>>,
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        let (class, inner) = (wide(CLASS), wide(INNER));
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(procedure),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: ptr::null_mut(),
                hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
                lpszMenuName: ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
            // Black until the plugin has drawn.
            RegisterClassW(&WNDCLASSW { style: 0, lpfnWndProc: Some(inside), hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH, lpszClassName: inner.as_ptr(), ..wc });
        }
        Ok(Self { class, inner, places: RefCell::default() })
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        let title = wide(title);
        if let Some(outside) = outside() {
            // Shown, as a plugin may want its window to be, but out of sight until `place` says where. mms's
            // window isn't told that it is there or was clicked: this would wait until it had heard.
            let (style, w, h) = (WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS, width.max(1) as i32, height.max(1) as i32);
            let hwnd = unsafe { CreateWindowExW(WS_EX_NOPARENTNOTIFY, self.inner.as_ptr(), title.as_ptr(), style, -30000, -30000, w, h, outside, ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null()) };
            if hwnd.is_null() {
                return Err(format!("Could not create the editor window ({})", std::io::Error::last_os_error()));
            }
            return Ok(hwnd as Handle);
        }
        let style = style(resizable);
        let (w, h) = outer(width, height, style);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                self.class.as_ptr(),
                title.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                ptr::null_mut(),
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(format!("Could not create the editor window ({})", std::io::Error::last_os_error()));
        }
        unsafe { ShowWindow(hwnd, SW_SHOW) };
        Ok(hwnd as Handle)
    }

    pub fn resize(&self, window: Handle, width: u32, height: u32, resizable: bool) {
        let hwnd = window as HWND;
        if is_inside(hwnd) {
            unsafe { SetWindowPos(hwnd, ptr::null_mut(), 0, 0, width.max(1) as i32, height.max(1) as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
            return;
        }
        let style = style(resizable);
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (GetWindowLongPtrW(hwnd, GWL_STYLE) & !(WS_THICKFRAME | WS_MAXIMIZEBOX) as isize) | style as isize);
            let (w, h) = outer(width, height, style);
            SetWindowPos(hwnd, ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    pub fn destroy(&self, window: Handle) {
        self.places.borrow_mut().remove(&window);
        self.leave(window as HWND);
        unsafe { DestroyWindow(window as HWND) };
    }

    /// Gives the keyboard back to mms if the editor `hwnd` has it, which is about to go.
    fn leave(&self, hwnd: HWND) {
        if is_inside(hwnd) && has_focus(hwnd) {
            self.take_keyboard();
        }
    }

    /// Gives mms the keyboard if an editor in its window has it. The system leaves it with that one when
    /// something else in the window is clicked.
    pub fn take_keyboard(&self) {
        if let Some(outside) = outside() {
            unsafe {
                if GetFocus() != outside && has_focus(outside) {
                    SetFocus(outside);
                }
            }
        }
    }

    /// How large the editor in mms's window is, in pixels; none for one that isn't in it.
    pub fn inside(&self, window: Handle) -> Option<(u32, u32)> {
        let hwnd = window as HWND;
        let mut rect = RECT::default();
        (!hwnd.is_null() && is_inside(hwnd) && unsafe { GetClientRect(hwnd, &mut rect) } != 0).then_some((rect.right as u32, rect.bottom as u32))
    }

    /// Has an editor in mms's window be of a size, for the plugin to follow or to make another.
    pub fn ask(&self, window: Handle, width: u32, height: u32, resizable: bool) {
        self.resize(window, width, height, resizable);
    }

    /// Puts an editor that is in mms's window where `place` says, or hides it.
    pub fn place(&self, window: Handle, place: Option<Place>) {
        let hwnd = window as HWND;
        let Some((w, h)) = self.inside(window) else { return };
        let mut places = self.places.borrow_mut();
        let was = places.get(&window);
        if was == Some(&place) {
            return;
        }
        let was = was.cloned().flatten();
        let Some(new) = &place else {
            places.insert(window, None);
            drop(places);
            self.leave(hwnd);
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            return;
        };
        // What is in sight and what is over it, as seen from the editor's own corner.
        let cut = |p: &Place| {
            let own = |r: &[i32; 4]| [r[0] - p.at.0, r[1] - p.at.1, r[2] - p.at.0, r[3] - p.at.1];
            (own(&p.shown), p.over.iter().map(own).collect::<Vec<_>>())
        };
        let (shown, over) = cut(new);
        unsafe {
            if was.as_ref().map(cut).as_ref() != Some(&(shown, over.clone())) {
                let [left, top, right, bottom] = shown;
                let region = if over.is_empty() && left <= 0 && top <= 0 && right >= w as i32 && bottom >= h as i32 {
                    ptr::null_mut()
                } else {
                    let region = CreateRectRgn(left, top, right.max(left), bottom.max(top));
                    for [left, top, right, bottom] in over {
                        let over = CreateRectRgn(left, top, right, bottom);
                        CombineRgn(region, region, over, RGN_DIFF);
                        DeleteObject(over);
                    }
                    region
                };
                // The region is the system's from here on.
                SetWindowRgn(hwnd, region, 1);
            }
            if was.as_ref().map(|p| p.at) != Some(new.at) {
                SetWindowPos(hwnd, ptr::null_mut(), new.at.0, new.at.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            if was.is_none() {
                ShowWindow(hwnd, SW_SHOWNA);
            }
        }
        places.insert(window, place);
    }

    pub fn poll(&self) -> Vec<WindowEvent> {
        EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()))
    }
}
