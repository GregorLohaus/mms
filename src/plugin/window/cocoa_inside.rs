//! The editors that are in mms's window on macOS: each a view of its own in the view that mms draws on, over
//! it, which the plugin puts its view in. Where it is, and what of it is in sight, `ui::plugin_window` says.
//! What mms draws over it is masked out of it, and the mouse goes to mms there.
//!
//! The mouse and the keyboard are the system's to hand out, by what is under the pointer and what was clicked
//! last. What of that isn't as it should be with two in one window is put right as the events come in, by a
//! monitor of the app's own events (`Inside::hear`).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use block2::RcBlock;
use objc2::rc::{Retained, Weak as WeakObject};
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSCursor, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSResponder, NSView, NSWindow};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGMutablePath;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CAShapeLayer, CATransaction};

use super::{Handle, Place};

/// What is left of `rect` without `hole`: up to four rectangles, none over another.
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
fn in_sight(place: &Place) -> Vec<[i32; 4]> {
    let all = without(place.shown, [0; 4]).collect();
    place.over.iter().fold(all, |left: Vec<_>, hole| left.into_iter().flat_map(|rect| without(rect, *hole)).collect())
}

fn is_in(rects: &[[i32; 4]], x: f64, y: f64) -> bool {
    rects.iter().any(|[left, top, right, bottom]| x >= f64::from(*left) && x < f64::from(*right) && y >= f64::from(*top) && y < f64::from(*bottom))
}

/// A rectangle in pixels of mms's window as an editor counts: in points from its own bottom left corner. The
/// editor's top left corner is `at`, and it is `height` points tall.
fn own(rect: [i32; 4], at: (i32, i32), height: f64, scale: f64) -> CGRect {
    let [left, top, right, bottom] = rect.map(f64::from);
    let x = (left - f64::from(at.0)) / scale;
    let y = height - (bottom - f64::from(at.1)) / scale;
    CGRect::new(CGPoint::new(x, y), CGSize::new((right - left) / scale, (bottom - top) / scale))
}

/// A size in points as pixels, and back.
fn pixels(size: NSSize, scale: f64) -> (u32, u32) {
    ((size.width * scale).round() as u32, (size.height * scale).round() as u32)
}

fn points((width, height): (u32, u32), scale: f64) -> NSSize {
    NSSize::new((f64::from(width) / scale).round().max(1.0), (f64::from(height) / scale).round().max(1.0))
}

/// Where an editor was put last, and what was the case then.
#[derive(Clone, PartialEq)]
struct Put {
    place: Place,
    scale: f64,
    size: NSSize,
}

pub struct Held {
    inside: Weak<Inside>,
    put: RefCell<Option<Put>>,
    in_sight: RefCell<Vec<[i32; 4]>>,
}

define_class!(
    /// What a plugin puts its view in. It counts from the bottom, as a window's content view does, which is
    /// where plugins expect to be put.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "MmsPluginEditor"]
    #[ivars = Held]
    pub struct EditorView;

    unsafe impl NSObjectProtocol for EditorView {}

    impl EditorView {
        /// Nothing of it is there for the mouse where mms has something over it.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            if self.is_at(point) { unsafe { msg_send![super(self), hitTest: point] } } else { None }
        }

        /// Shortcuts are asked of every view in a window. They are the plugin's only while it has the keyboard.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            self.has_keyboard() && unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }

        /// A key the plugin has no use for: mms's.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if let Some(inside) = self.ivars().inside.upgrade() {
                inside.key_down(event);
            }
        }

        /// `Inside::hear` gives mms those of the keys it was given.
        #[unsafe(method(keyUp:))]
        fn key_up(&self, _: &NSEvent) {}

        // What the plugin does nothing with ends here: the next to be asked would be what mms draws on, which
        // is under it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _: &NSEvent) {}
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent) {}
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _: &NSEvent) {}
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, _: &NSEvent) {}
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _: &NSEvent) {}
        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, _: &NSEvent) {}
        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, _: &NSEvent) {}
        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, _: &NSEvent) {}
        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, _: &NSEvent) {}
        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, _: &NSEvent) {}
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, _: &NSEvent) {}
        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, _: &NSEvent) {}
        #[unsafe(method(smartMagnifyWithEvent:))]
        fn smart_magnify(&self, _: &NSEvent) {}
        #[unsafe(method(rotateWithEvent:))]
        fn rotate(&self, _: &NSEvent) {}
        #[unsafe(method(pressureChangeWithEvent:))]
        fn pressure_change(&self, _: &NSEvent) {}
    }
);

impl EditorView {
    fn handle(&self) -> Handle {
        std::ptr::from_ref(self) as usize as Handle
    }

    fn scale(&self) -> f64 {
        self.window().map_or(1.0, |w| w.backingScaleFactor())
    }

    /// Whether what is at `point`, as the view around it counts, is the plugin's.
    fn is_at(&self, point: NSPoint) -> bool {
        let scale = self.scale();
        !self.isHidden() && is_in(&self.ivars().in_sight.borrow(), point.x * scale, point.y * scale)
    }

    fn has_keyboard(&self) -> bool {
        let first = self.window().and_then(|w| w.firstResponder());
        first.and_then(|f| f.downcast::<NSView>().ok()).is_some_and(|v| v.isDescendantOf(self))
    }

    /// How large it is, in pixels.
    pub fn size(&self) -> (u32, u32) {
        pixels(self.frame().size, self.scale())
    }

    /// Has it be of this size in pixels, for the plugin to follow.
    pub fn ask(&self, width: u32, height: u32) {
        self.setFrameSize(points((width, height), self.scale()));
    }

    fn put(&self, place: Place) {
        let put = Put { place, scale: self.scale(), size: self.frame().size };
        if self.ivars().put.borrow().as_ref() == Some(&put) && !self.isHidden() {
            return;
        }
        let Put { place: Place { at, shown, .. }, scale, size } = &put;
        let in_sight = in_sight(&put.place);
        self.setFrameOrigin(NSPoint::new(f64::from(at.0) / scale, f64::from(at.1) / scale));
        if let Some(layer) = self.layer() {
            let (w, h) = pixels(*size, *scale);
            let whole = put.place.over.is_empty() && shown[0] <= at.0 && shown[1] <= at.1 && shown[2] >= at.0 + w as i32 && shown[3] >= at.1 + h as i32;
            // At once, and not in a quarter of a second.
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            let mask = (!whole).then(|| {
                let path = CGMutablePath::new();
                for rect in &in_sight {
                    unsafe { CGMutablePath::add_rect(Some(&path), std::ptr::null(), own(*rect, *at, size.height, *scale)) };
                }
                let mask = CAShapeLayer::new();
                mask.setPath(Some(&path));
                mask
            });
            unsafe { layer.setMask(mask.as_deref().map(|m| &**m)) };
            CATransaction::commit();
        }
        self.ivars().in_sight.replace(in_sight);
        self.ivars().put.replace(Some(put));
        self.setHidden(false);
    }
}

/// The editors in mms's window, and what they and mms share there.
pub struct Inside {
    mtm: MainThreadMarker,
    /// What mms draws on, which hears the mouse and the keyboard for it.
    outside: WeakObject<NSView>,
    editors: RefCell<Vec<Retained<EditorView>>>,
    clicked: RefCell<Vec<Handle>>,
    /// Whether what is typed is mms's, whatever was clicked last.
    keys_kept: Cell<bool>,
    /// The keys held down that mms was told of.
    held: RefCell<HashSet<u16>>,
    /// Whether the pointer was over an editor when it last moved.
    over: Cell<bool>,
    monitor: RefCell<Option<Retained<AnyObject>>>,
}

impl Inside {
    /// None without a window of mms's.
    pub fn new(mtm: MainThreadMarker) -> Option<Rc<Self>> {
        // SAFETY: it is the view of mms's window, and this the thread it is on.
        let outside = unsafe { Retained::retain(crate::platform::window()? as *mut NSView) }?;
        let inside = Rc::new(Self {
            mtm,
            outside: WeakObject::from_retained(&outside),
            editors: RefCell::default(),
            clicked: RefCell::default(),
            keys_kept: Cell::new(false),
            held: RefCell::default(),
            over: Cell::new(false),
            monitor: RefCell::default(),
        });
        let weak = Rc::downgrade(&inside);
        let hear = RcBlock::new(move |event: NonNull<NSEvent>| {
            let passes = weak.upgrade().is_none_or(|inside| inside.hear(unsafe { event.as_ref() }));
            if passes { event.as_ptr() } else { std::ptr::null_mut() }
        });
        let mask = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown | NSEventMask::MouseMoved | NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged;
        // SAFETY: what it gives back is the event it was given, or nothing.
        *inside.monitor.borrow_mut() = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &hear) };
        Some(inside)
    }

    pub fn create(self: &Rc<Self>, width: u32, height: u32) -> Result<Handle, String> {
        let outside = self.outside.load().ok_or("mms has no window")?;
        let held = Held { inside: Rc::downgrade(self), put: RefCell::default(), in_sight: RefCell::default() };
        // In the window and not hidden, as a plugin may want its view to be, but out of sight until `place`
        // says where.
        let frame = NSRect::new(NSPoint::new(-30000.0, -30000.0), NSSize::new(f64::from(width.max(1)), f64::from(height.max(1))));
        let view = EditorView::alloc(self.mtm).set_ivars(held);
        let view: Retained<EditorView> = unsafe { msg_send![super(view), initWithFrame: frame] };
        view.setWantsLayer(true);
        // Some draw all that they are told isn't cut off, as ChowTape does: over all of mms.
        view.setClipsToBounds(true);
        outside.addSubview(&view);
        let handle = view.handle();
        self.editors.borrow_mut().push(view);
        Ok(handle)
    }

    pub fn editor(&self, handle: Handle) -> Option<Retained<EditorView>> {
        self.editors.borrow().iter().find(|e| e.handle() == handle).cloned()
    }

    pub fn destroy(&self, handle: Handle) {
        let Some(view) = self.editor(handle) else { return };
        self.editors.borrow_mut().retain(|e| e.handle() != handle);
        // The plugin's own view has gone already, and the keyboard is nobody's if it had it.
        if view.has_keyboard() || self.nobody_has_keyboard() {
            self.take_keyboard();
        }
        view.removeFromSuperview();
    }

    pub fn place(&self, handle: Handle, place: Option<Place>) {
        let Some(view) = self.editor(handle) else { return };
        match place {
            Some(place) => view.put(place),
            None if view.isHidden() => {}
            None => {
                if view.has_keyboard() {
                    self.take_keyboard();
                }
                view.setHidden(true);
            }
        }
    }

    /// Gives mms the keyboard. The system leaves it with a plugin when something else is clicked that has it
    /// already, or that another view is over.
    pub fn take_keyboard(&self) {
        if let Some((outside, window)) = self.window()
            && !is_first(&window, &outside)
        {
            window.makeFirstResponder(Some(&outside));
        }
    }

    pub fn keep_keys(&self, keep: bool) {
        self.keys_kept.set(keep);
    }

    /// Whether what is at this place in mms's window, in pixels from its top left, is a plugin's.
    pub fn is_over(&self, x: f64, y: f64) -> bool {
        self.editors.borrow().iter().any(|e| !e.isHidden() && is_in(&e.ivars().in_sight.borrow(), x, y))
    }

    pub fn take_clicked(&self) -> Vec<Handle> {
        self.clicked.take()
    }

    fn window(&self) -> Option<(Retained<NSView>, Retained<NSWindow>)> {
        let outside = self.outside.load()?;
        let window = outside.window()?;
        Some((outside, window))
    }

    fn nobody_has_keyboard(&self) -> bool {
        self.window().is_some_and(|(_, window)| is_first(&window, &window))
    }

    /// Tells mms of a key that went down.
    fn key_down(&self, event: &NSEvent) {
        self.held.borrow_mut().insert(event.keyCode());
        if let Some(outside) = self.outside.load() {
            outside.keyDown(event);
        }
    }

    /// Hears of an event before anything in the app does; says whether it is to go on to what it is for.
    fn hear(&self, event: &NSEvent) -> bool {
        let Some((outside, window)) = self.window() else { return true };
        if self.editors.borrow().is_empty() || event.window(self.mtm).as_deref() != Some(&*window) {
            return true;
        }
        let under = || {
            let at = outside.convertPoint_fromView(event.locationInWindow(), None);
            self.editors.borrow().iter().find(|e| e.is_at(at)).map(|e| e.handle())
        };
        match event.r#type() {
            NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown => {
                if let Some(editor) = under() {
                    self.clicked.borrow_mut().push(editor);
                    // For mms to look at that now.
                    outside.setNeedsDisplay(true);
                }
                true
            }
            NSEventType::MouseMoved => {
                if under().is_some() {
                    // It has mms's cursor as it comes from there; the plugin says of its own what it wants.
                    if !self.over.replace(true) {
                        NSCursor::arrowCursor().set();
                    }
                    return true;
                }
                self.over.set(false);
                // These go to what has the keyboard, and to a plugin's view also under what is over it.
                outside.mouseMoved(event);
                false
            }
            kind => self.hear_key(kind, event, &outside, &window),
        }
    }

    fn hear_key(&self, kind: NSEventType, event: &NSEvent, outside: &NSView, window: &NSWindow) -> bool {
        // As when a plugin has taken away the view that had it.
        if self.nobody_has_keyboard() {
            self.take_keyboard();
        }
        let (own, kept) = (is_first(window, outside), self.keys_kept.get());
        match kind {
            NSEventType::KeyDown if own => {
                self.held.borrow_mut().insert(event.keyCode());
                true
            }
            NSEventType::KeyDown if kept => {
                // The app's menu, for Cmd+Q, is only asked on the way to what has the keyboard.
                let menu = event.modifierFlags().contains(NSEventModifierFlags::Command).then(|| NSApplication::sharedApplication(self.mtm).mainMenu()).flatten();
                if !menu.is_some_and(|m| m.performKeyEquivalent(event)) {
                    self.key_down(event);
                }
                false
            }
            NSEventType::KeyUp => {
                // One that mms heard go down it hears come up, whatever was clicked meanwhile.
                let held = self.held.borrow_mut().remove(&event.keyCode());
                if held && !own {
                    outside.keyUp(event);
                }
                own || !kept || !held
            }
            NSEventType::FlagsChanged if kept && !own => {
                outside.flagsChanged(event);
                false
            }
            _ => true,
        }
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        if let Some(monitor) = self.monitor.take() {
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// Whether `responder` is what has the keyboard in `window`.
fn is_first(window: &NSWindow, responder: &NSResponder) -> bool {
    window.firstResponder().is_some_and(|first| std::ptr::eq(&*first, responder))
}

#[cfg(test)]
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

    #[test]
    fn a_place_in_pixels_from_the_top_is_one_in_points_from_the_bottom() {
        let rect = |x: f64, y: f64, w: f64, h: f64| CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
        // An editor of 200 by 100 points on a screen of two pixels to the point.
        assert_eq!(own([40, 60, 440, 260], (40, 60), 100.0, 2.0), rect(0.0, 0.0, 200.0, 100.0));
        assert_eq!(own([40, 60, 140, 100], (40, 60), 100.0, 2.0), rect(0.0, 80.0, 50.0, 20.0), "its top left");
        assert_eq!(own([40, 60, 140, 100], (40, 60), 100.0, 1.0), rect(0.0, 60.0, 100.0, 40.0));
        for scale in [1.0, 2.0, 1.5] {
            let size = NSSize::new(801.0, 433.0);
            assert_eq!(points(pixels(size, scale), scale), size);
        }
    }
}
