//! Plugin editor windows on macOS: an NSWindow per editor, whose content view the plugin puts its
//! own view in. They float above mms and hide while another app is in front, like other DAWs'.
//! Closing and resizing are noticed by polling, so no delegate class is needed.

use std::cell::RefCell;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSBackingStoreType, NSFloatingWindowLevel, NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::{Handle, WindowEvent};

struct Editor {
    /// The content view the plugin draws in, by which mms knows the window.
    handle: Handle,
    window: Retained<NSWindow>,
    size: (u32, u32),
}

pub struct Desktop {
    mtm: MainThreadMarker,
    windows: RefCell<Vec<Editor>>,
}

fn style(resizable: bool) -> NSWindowStyleMask {
    let base = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
    if resizable { base | NSWindowStyleMask::Resizable } else { base }
}

fn content_size(window: &NSWindow) -> (u32, u32) {
    window.contentView().map_or((0, 0), |view| {
        let size = view.frame().size;
        (size.width.round() as u32, size.height.round() as u32)
    })
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("Plugin windows can only be made on the main thread")?;
        Ok(Self { mtm, windows: RefCell::new(Vec::new()) })
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width.max(1) as f64, height.max(1) as f64));
        let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(self.mtm.alloc(), rect, style(resizable), NSBackingStoreType::Buffered, false) };
        // mms keeps the window and lets go of it itself.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(title));
        window.setLevel(NSFloatingWindowLevel);
        window.setHidesOnDeactivate(true);
        window.center();
        let view = window.contentView().ok_or("The window has no content view")?;
        let handle = Retained::as_ptr(&view) as usize as Handle;
        window.makeKeyAndOrderFront(None);
        let size = content_size(&window);
        self.windows.borrow_mut().push(Editor { handle, window, size });
        Ok(handle)
    }

    pub fn resize(&self, handle: Handle, width: u32, height: u32, resizable: bool) {
        let mut windows = self.windows.borrow_mut();
        let Some(editor) = windows.iter_mut().find(|e| e.handle == handle) else { return };
        editor.window.setStyleMask(style(resizable));
        editor.window.setContentSize(NSSize::new(width.max(1) as f64, height.max(1) as f64));
        editor.size = content_size(&editor.window);
    }

    pub fn destroy(&self, handle: Handle) {
        let mut windows = self.windows.borrow_mut();
        if let Some(i) = windows.iter().position(|e| e.handle == handle) {
            let editor = windows.remove(i);
            editor.window.close();
        }
    }

    pub fn poll(&self) -> Vec<WindowEvent> {
        // A window hidden because mms isn't in front hasn't been closed.
        let active = NSApplication::sharedApplication(self.mtm).isActive();
        let mut events = Vec::new();
        for editor in self.windows.borrow_mut().iter_mut() {
            if active && !editor.window.isVisible() && !editor.window.isMiniaturized() {
                events.push(WindowEvent::Close(editor.handle));
                continue;
            }
            let size = content_size(&editor.window);
            if size != editor.size && size.0 > 0 && size.1 > 0 {
                editor.size = size;
                events.push(WindowEvent::Resized(editor.handle, size.0, size.1));
            }
        }
        events
    }
}
