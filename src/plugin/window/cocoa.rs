//! Plugin editor windows on macOS: an NSWindow per editor, whose content view the plugin puts its
//! own view in. They float above mms and hide while another app is in front, like other DAWs'.
//! Closing and resizing are noticed by polling, so no delegate class is needed.
//!
//! A plugin process (`mms --plugin-host`) makes its editors' windows itself, as an app without a
//! Dock icon that runs its own event loop. Being a separate app, it can't follow mms in and out of
//! the front by itself; mms tells it when to show and hide them.

use std::cell::RefCell;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSFloatingWindowLevel, NSWindow, NSWindowStyleMask, NSWorkspace};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};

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
    /// In mms, windows hide with it; in a plugin process, when mms says so.
    in_mms: bool,
    /// Hidden at mms's word (in a plugin process): not closed, so not reported as closed.
    hidden: std::cell::Cell<bool>,
}

/// Runs `f` in an autorelease pool, which a process without an AppKit event loop of its own (a
/// plugin process) needs around each turn of its loop, or what AppKit hands out is never freed.
pub fn with_pool<R>(f: impl FnOnce() -> R) -> R {
    objc2::rc::autoreleasepool(|_| f())
}

/// Gives the current thread's run loop a turn, waiting up to `wait` seconds for something to do.
pub fn run_loop(wait: f64) {
    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, wait, true);
}

/// The process of the app in front, if any.
pub fn front_process() -> Option<u32> {
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|app| app.processIdentifier() as u32)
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
        Ok(Self { mtm, windows: RefCell::new(Vec::new()), in_mms: true, hidden: std::cell::Cell::new(false) })
    }

    /// For a plugin process: an app with no Dock icon or menu bar, whose windows mms shows and hides.
    pub fn connect_for_host() -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("Plugin windows can only be made on the main thread")?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        Ok(Self { mtm, windows: RefCell::new(Vec::new()), in_mms: false, hidden: std::cell::Cell::new(false) })
    }

    /// Handles the window events waiting, waiting up to `wait` seconds for one: a plugin process
    /// has no event loop but this.
    pub fn pump(&self, wait: f64) {
        let app = NSApplication::sharedApplication(self.mtm);
        let mut until = NSDate::dateWithTimeIntervalSinceNow(wait);
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), unsafe { NSDefaultRunLoopMode }, true) {
            app.sendEvent(&event);
            until = NSDate::distantPast();
        }
    }

    /// Shows or hides every editor window, as mms comes to the front or goes behind another app.
    pub fn show_all(&self, show: bool) {
        if self.hidden.get() != show {
            return;
        }
        self.hidden.set(!show);
        for editor in self.windows.borrow().iter() {
            if show {
                editor.window.orderFrontRegardless();
            } else {
                editor.window.orderOut(None);
            }
        }
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width.max(1) as f64, height.max(1) as f64));
        let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(self.mtm.alloc(), rect, style(resizable), NSBackingStoreType::Buffered, false) };
        // mms keeps the window and lets go of it itself.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(title));
        window.setLevel(NSFloatingWindowLevel);
        window.setHidesOnDeactivate(self.in_mms);
        window.center();
        let view = window.contentView().ok_or("The window has no content view")?;
        let handle = Retained::as_ptr(&view) as usize as Handle;
        if self.in_mms {
            window.makeKeyAndOrderFront(None);
        } else if !self.hidden.get() {
            window.orderFrontRegardless();
        }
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
        // A window hidden because mms isn't in front hasn't been closed. In a plugin process the app
        // is mostly not active (mms is), so there it's mms's word that counts.
        let active = if self.in_mms { NSApplication::sharedApplication(self.mtm).isActive() } else { !self.hidden.get() };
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
