//! Plugin editor windows on macOS. In mms each is a view in its window (`cocoa_inside`), put where the window
//! that mms draws around it is (`ui::plugin_window`). Resizing is noticed by polling.
//!
//! A plugin process (`mms --plugin-host`) can't put a view in the window of another, so it makes its
//! editors' windows itself: an NSWindow each, whose content view the plugin puts its own view in. So do
//! tests, which have no window of mms's. It is an app without a Dock icon that runs its own event loop.
//! Being a separate app, it can't follow mms in and out of the front by itself; mms tells it when to show
//! and hide them. They float above mms. Their closing is noticed by polling as well, so no delegate class
//! is needed.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSFloatingWindowLevel, NSWindow, NSWindowStyleMask, NSWorkspace};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};

use super::cocoa_inside::{EditorView, Inside};
use super::{Handle, Place, WindowEvent};

struct Editor {
    /// The view the plugin puts its own in, by which mms knows the editor.
    handle: Handle,
    /// The window it is the content view of; none for one in mms's window.
    window: Option<Retained<NSWindow>>,
    size: (u32, u32),
}

pub struct Desktop {
    mtm: MainThreadMarker,
    editors: RefCell<Vec<Editor>>,
    /// The editors that are in mms's window, where there is one.
    inside: Option<Rc<Inside>>,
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

fn whole(size: NSSize) -> (u32, u32) {
    (size.width.round() as u32, size.height.round() as u32)
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("Plugin windows can only be made on the main thread")?;
        Ok(Self { mtm, editors: RefCell::new(Vec::new()), inside: Inside::new(mtm), in_mms: true, hidden: std::cell::Cell::new(false) })
    }

    /// For a plugin process: an app with no Dock icon or menu bar, whose windows mms shows and hides.
    pub fn connect_for_host() -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("Plugin windows can only be made on the main thread")?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        Ok(Self { mtm, editors: RefCell::new(Vec::new()), inside: None, in_mms: false, hidden: std::cell::Cell::new(false) })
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
        for window in self.editors.borrow().iter().filter_map(|e| e.window.as_ref()) {
            if show {
                window.orderFrontRegardless();
            } else {
                window.orderOut(None);
            }
        }
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        if let Some(inside) = &self.inside {
            let handle = inside.create(width, height)?;
            self.editors.borrow_mut().push(Editor { handle, window: None, size: (width.max(1), height.max(1)) });
            return Ok(handle);
        }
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
        let size = whole(view.frame().size);
        self.editors.borrow_mut().push(Editor { handle, window: Some(window), size });
        Ok(handle)
    }

    pub fn resize(&self, handle: Handle, width: u32, height: u32, resizable: bool) {
        let mut editors = self.editors.borrow_mut();
        let Some(editor) = editors.iter_mut().find(|e| e.handle == handle) else { return };
        let size = NSSize::new(width.max(1) as f64, height.max(1) as f64);
        match &editor.window {
            Some(window) => {
                window.setStyleMask(style(resizable));
                window.setContentSize(size);
            }
            None => {
                if let Some(view) = self.view(handle) {
                    view.setFrameSize(size);
                }
            }
        }
        editor.size = self.size(editor);
    }

    pub fn destroy(&self, handle: Handle) {
        let editor = {
            let mut editors = self.editors.borrow_mut();
            editors.iter().position(|e| e.handle == handle).map(|i| editors.remove(i))
        };
        match editor.map(|e| e.window) {
            Some(Some(window)) => window.close(),
            Some(None) => self.inside.iter().for_each(|inside| inside.destroy(handle)),
            None => {}
        }
    }

    /// The view of an editor in mms's window.
    fn view(&self, handle: Handle) -> Option<Retained<EditorView>> {
        self.inside.as_ref()?.editor(handle)
    }

    /// How large an editor is, in points, as plugins count.
    fn size(&self, editor: &Editor) -> (u32, u32) {
        match &editor.window {
            Some(window) => window.contentView().map_or((0, 0), |view| whole(view.frame().size)),
            None => self.view(editor.handle).map_or((0, 0), |view| whole(view.frame().size)),
        }
    }

    /// How large the editor in mms's window is, in pixels; none for one that isn't in it.
    pub fn inside(&self, handle: Handle) -> Option<(u32, u32)> {
        Some(self.view(handle)?.size())
    }

    /// Has an editor in mms's window be of a size in pixels, for the plugin to follow or to make another.
    pub fn ask(&self, handle: Handle, width: u32, height: u32, _resizable: bool) {
        if let Some(view) = self.view(handle) {
            view.ask(width, height);
        }
    }

    /// Puts an editor that is in mms's window where `place` says, or hides it.
    pub fn place(&self, handle: Handle, place: Option<Place>) {
        if let Some(inside) = &self.inside {
            inside.place(handle, place);
        }
    }

    /// Gives mms the keyboard if an editor in its window has it.
    pub fn take_keyboard(&self) {
        if let Some(inside) = &self.inside {
            inside.take_keyboard();
        }
    }

    /// Has mms get what is typed while an editor in its window has the keyboard.
    pub fn keep_keys(&self, keep: bool) {
        if let Some(inside) = &self.inside {
            inside.keep_keys(keep);
        }
    }

    /// Whether an editor is what one sees at this place in mms's window, in pixels.
    pub fn is_over(&self, x: f64, y: f64) -> bool {
        self.inside.as_ref().is_some_and(|inside| inside.is_over(x, y))
    }

    pub fn poll(&self) -> Vec<WindowEvent> {
        // A window hidden because mms isn't in front hasn't been closed. In a plugin process the app
        // is mostly not active (mms is), so there it's mms's word that counts.
        let active = if self.in_mms { NSApplication::sharedApplication(self.mtm).isActive() } else { !self.hidden.get() };
        let mut events: Vec<_> = self.inside.iter().flat_map(|inside| inside.take_clicked()).map(WindowEvent::Clicked).collect();
        for editor in self.editors.borrow_mut().iter_mut() {
            if active && editor.window.as_ref().is_some_and(|w| !w.isVisible() && !w.isMiniaturized()) {
                events.push(WindowEvent::Close(editor.handle));
                continue;
            }
            let size = self.size(editor);
            if size != editor.size && size.0 > 0 && size.1 > 0 {
                editor.size = size;
                events.push(WindowEvent::Resized(editor.handle, size.0, size.1));
            }
        }
        events
    }
}
