//! Plugin editor windows on Windows. In mms each is a child of its window, without a frame, put where the
//! window that mms draws around it is (`ui::plugin_window`). Without a window of mms's to be in, as in
//! tests, it is one of the system's.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, COLOR_WINDOW, CombineRgn, CreateRectRgn, DeleteObject, GetStockObject, HBRUSH, RDW_ALLCHILDREN, RDW_INTERNALPAINT, RDW_UPDATENOW, RGN_DIFF, RedrawWindow, SetWindowRgn};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, IDC_ARROW, IsChild, LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_PARENTNOTIFY, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_DLGMODALFRAME, WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_THICKFRAME, WS_VISIBLE,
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
                // Has mms draw, which is when it looks at what happened here.
                if let Some(outside) = outside() {
                    RedrawWindow(outside, ptr::null(), ptr::null_mut(), RDW_INTERNALPAINT);
                }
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
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_CHAR => match outside() {
                Some(outside) => SendMessageW(outside, message, wparam, lparam),
                None => 0,
            },
            _ => procedure(hwnd, message, wparam, lparam),
        }
    }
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
            // Shown, as a plugin may want its window to be, but out of sight until `place` says where.
            let (style, w, h) = (WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS, width.max(1) as i32, height.max(1) as i32);
            let hwnd = unsafe { CreateWindowExW(0, self.inner.as_ptr(), title.as_ptr(), style, -30000, -30000, w, h, outside, ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null()) };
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

    /// Has the editors in mms's window do what waits for them: their timers, then drawing. The system only
    /// comes to either once nothing else waits, and to the drawing of a window before that of those in it, so
    /// while mms draws without a pause they would stand still.
    pub fn turn(&self) {
        let shown: Vec<HWND> = self.places.borrow().iter().filter(|(_, place)| place.is_some()).map(|(window, _)| *window as HWND).collect();
        if shown.is_empty() {
            return;
        }
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Some are of windows that aren't in the editor. As many as there could be, should they never end.
            for _ in 0..64 {
                if PeekMessageW(&mut msg, ptr::null_mut(), WM_TIMER, WM_TIMER, PM_REMOVE) == 0 {
                    break;
                }
                DispatchMessageW(&msg);
            }
            for hwnd in shown {
                RedrawWindow(hwnd, ptr::null(), ptr::null_mut(), RDW_UPDATENOW | RDW_ALLCHILDREN);
            }
        }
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

    /// For a plugin process, which makes its editors' windows itself.
    pub fn connect_for_host() -> Result<Self, String> {
        Self::connect()
    }

    /// Shows or hides every editor window; only a plugin process on macOS needs telling.
    pub fn show_all(&self, _show: bool) {}

    /// Handles the window messages waiting, waiting up to `wait` seconds for one: a plugin process
    /// has no message loop but this.
    pub fn pump(&self, wait: f64) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, QS_ALLINPUT, TranslateMessage};
        unsafe {
            MsgWaitForMultipleObjects(0, ptr::null(), 0, (wait * 1000.0) as u32, QS_ALLINPUT);
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn poll(&self) -> Vec<WindowEvent> {
        EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()))
    }
}
