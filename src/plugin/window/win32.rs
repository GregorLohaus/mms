use std::cell::RefCell;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWL_STYLE, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, RegisterClassW, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CLOSE, WM_SIZE, WNDCLASSW, WS_CLIPCHILDREN,
    WS_EX_DLGMODALFRAME, WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_THICKFRAME,
};

use super::{Handle, WindowEvent};

thread_local! {
    static EVENTS: RefCell<Vec<WindowEvent>> = const { RefCell::new(Vec::new()) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

const CLASS: &str = "mms-plugin-editor";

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
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        let class = wide(CLASS);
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
        }
        Ok(Self { class })
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        let style = style(resizable);
        let (w, h) = outer(width, height, style);
        let title = wide(title);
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
        let style = style(resizable);
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (GetWindowLongPtrW(hwnd, GWL_STYLE) & !(WS_THICKFRAME | WS_MAXIMIZEBOX) as isize) | style as isize);
            let (w, h) = outer(width, height, style);
            SetWindowPos(hwnd, ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    pub fn destroy(&self, window: Handle) {
        unsafe { DestroyWindow(window as HWND) };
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
        use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage};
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
