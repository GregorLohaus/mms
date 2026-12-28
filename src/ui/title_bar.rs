//! The top bar as the window's title bar. On macOS the window has no title bar of its own: what it
//! shows reaches its top edge, the window's close, minimise and zoom buttons sit centred at the
//! left end of the top bar, in a cell kept free for them, and the window is moved by dragging the
//! bar where there is nothing to drag. On Windows it is the same, with the buttons at the right end and
//! drawn by us, as the system only has them in a title bar of its own. Elsewhere that stays.

use eframe::egui::{self, Rect, Ui, ViewportBuilder};

/// Asks for the window without a title bar of its own, where `TitleBar` takes its place. On Windows
/// `TitleBar` takes it off the window there is.
pub fn viewport(builder: ViewportBuilder) -> ViewportBuilder {
    if cfg!(target_os = "macos") {
        builder.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)
    } else {
        builder
    }
}

/// The window's title bar, as far as it is ours.
pub struct TitleBar {
    #[cfg(target_os = "macos")]
    window: Option<macos::Window>,
    #[cfg(windows)]
    window: Option<win::Window>,
    /// Where the pointer was when the bar began to move the window, for `release`.
    #[cfg(target_os = "macos")]
    moved_from: std::cell::Cell<Option<egui::Pos2>>,
}

#[cfg(not(any(target_os = "macos", windows)))]
impl TitleBar {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        Self {}
    }

    pub fn show(&self, ui: &mut Ui) -> Rect {
        ui.available_rect_before_wrap()
    }

    pub fn release(&self, _input: &mut egui::RawInput) {}
}

#[cfg(target_os = "macos")]
impl TitleBar {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self { window: macos::Window::new(cc), moved_from: Default::default() }
    }

    /// Makes the bar `ui` fills the window's title bar: dragging it moves the window and a
    /// double-click does what the system's settings say, wherever what is added to it afterwards
    /// takes neither; and the window's buttons get the cell at its left end. Returns the rest of
    /// the bar.
    pub fn show(&self, ui: &mut Ui) -> Rect {
        use egui::{Sense, ViewportCommand};
        let bar = ui.available_rect_before_wrap();
        let Some(window) = &self.window else { return bar };
        let response = ui.interact(bar, ui.id().with("title_bar"), Sense::click_and_drag());
        super::widgets::name_area(&response, "Title bar");
        if response.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            self.moved_from.set(response.interact_pointer_pos());
            ui.ctx().request_repaint();
        }
        if response.double_clicked() {
            match macos::double_click() {
                macos::DoubleClick::Zoom => ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!window.is_zoomed())),
                macos::DoubleClick::Minimize => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                macos::DoubleClick::Nothing => {}
            }
        }
        // The system's points are egui's without the interface's zoom.
        let zoom = ui.ctx().zoom_factor();
        let width = window.center_buttons(f64::from(bar.height() * zoom)) as f32 / zoom;
        let rest = bar.with_min_x(bar.left() + width);
        ui.painter().vline(rest.left() - 0.5, rest.y_range(), egui::Stroke::new(1.0_f32, super::theme::separator()));
        rest
    }

    /// Lets go of the bar once the system moves the window: the system keeps the button's release
    /// to itself then, and the next press would still be taken for this drag.
    pub fn release(&self, input: &mut egui::RawInput) {
        if let Some(pos) = self.moved_from.take() {
            input.events.insert(0, egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: input.modifiers });
        }
    }
}

#[cfg(windows)]
impl TitleBar {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self { window: win::Window::new(cc) }
    }

    /// Makes the bar `ui` fills the window's title bar: dragging it moves the window and a double-click
    /// maximises it or puts it back, wherever what is added to it afterwards takes neither; and the
    /// window's buttons are at its right end. Returns the rest of the bar.
    pub fn show(&self, ui: &mut Ui) -> Rect {
        use egui::{Sense, ViewportCommand};
        let bar = ui.available_rect_before_wrap();
        let Some(window) = &self.window else { return bar };
        let maximised = window.is_maximised();
        let response = ui.interact(bar, ui.id().with("title_bar"), Sense::click_and_drag());
        super::widgets::name_area(&response, "Title bar");
        if response.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if response.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximised));
        }
        let rest = bar.with_max_x(bar.right() - BUTTON_W * Button::ALL.len() as f32);
        for (i, button) in Button::ALL.into_iter().enumerate() {
            let cell = Rect::from_min_size(egui::pos2(rest.right() + BUTTON_W * i as f32, bar.top()), egui::vec2(BUTTON_W, bar.height()));
            if button.show(ui, cell, maximised).clicked() {
                ui.ctx().send_viewport_cmd(match button {
                    Button::Minimise => ViewportCommand::Minimized(true),
                    Button::Maximise => ViewportCommand::Maximized(!maximised),
                    Button::Close => ViewportCommand::Close,
                });
            }
        }
        ui.painter().vline(rest.right() - 0.5, rest.y_range(), egui::Stroke::new(1.0_f32, super::theme::separator()));
        rest
    }

    /// winit says itself that the button was let go of once the system has moved the window.
    pub fn release(&self, _input: &mut egui::RawInput) {}
}

/// How wide each of the window's buttons is, as the system has them.
#[cfg(windows)]
const BUTTON_W: f32 = 46.0;

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    Minimise,
    Maximise,
    Close,
}

#[cfg(windows)]
impl Button {
    /// From left to right.
    const ALL: [Self; 3] = [Self::Minimise, Self::Maximise, Self::Close];

    fn show(self, ui: &Ui, cell: Rect, maximised: bool) -> egui::Response {
        use egui::{Color32, Stroke, StrokeKind, pos2, vec2};
        let response = ui.interact(cell, ui.id().with(("window_button", self as usize)), egui::Sense::click());
        super::widgets::name_area(&response, match self {
            Self::Minimise => "Minimise",
            Self::Maximise if maximised => "Restore",
            Self::Maximise => "Maximise",
            Self::Close => "Close",
        });
        let lit = if response.is_pointer_button_down_on() { 0.7 } else { 1.0 };
        let mut color = super::theme::text();
        if response.hovered() {
            let fill = if self == Self::Close { Color32::from_rgb(232, 17, 35) } else { color.gamma_multiply(0.12) };
            ui.painter().rect_filled(cell, 0.0, fill.gamma_multiply(lit));
            if self == Self::Close {
                color = Color32::WHITE;
            }
        }
        // On whole pixels, as they are lines a pixel or so wide.
        let pixel = 1.0 / ui.ctx().pixels_per_point();
        let snap = |v: f32| (v / pixel).floor() * pixel + 0.5 * pixel;
        let at = pos2(snap(cell.center().x), snap(cell.center().y));
        let (r, stroke) = (snap(5.0) - 0.5 * pixel, Stroke::new(1.0_f32.max(pixel), color));
        let painter = ui.painter();
        match self {
            Self::Minimise => {
                painter.hline(at.x - r..=at.x + r, at.y, stroke);
            }
            Self::Maximise if maximised => {
                // One window before another, of which only what isn't covered is seen.
                let by = snap(2.0) - 0.5 * pixel;
                painter.rect_stroke(Rect::from_min_max(at + vec2(-r, by - r), at + vec2(r - by, r)), 0.0, stroke, StrokeKind::Middle);
                painter.line(vec![at + vec2(by - r, by - r), at + vec2(by - r, -r), at + vec2(r, -r), at + vec2(r, r - by), at + vec2(r - by, r - by)], stroke);
            }
            Self::Maximise => {
                painter.rect_stroke(Rect::from_center_size(at, vec2(2.0 * r, 2.0 * r)), 0.0, stroke, StrokeKind::Middle);
            }
            Self::Close => {
                painter.line_segment([at - vec2(r, r), at + vec2(r, r)], stroke);
                painter.line_segment([at + vec2(-r, r), at + vec2(r, -r)], stroke);
            }
        }
        response
    }
}

#[cfg(windows)]
mod win {
    use std::ptr;

    use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, GetWindowRect, HTCLIENT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_NCCALCSIZE,
        WM_NCDESTROY, WM_NCHITTEST, WS_CAPTION,
    };

    /// Which of the window's subclasses this is; the cursor's is 1.
    const ID: usize = 2;

    pub struct Window(HWND);

    impl Window {
        /// Takes the title bar off the window. The rest of its frame stays the system's: its shadow, the
        /// edges it is resized by, and that it goes to a half of the screen when it is dragged there.
        pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
            let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else { return None };
            let window = handle.hwnd.get() as HWND;
            // SAFETY: the window is this thread's, and `answer` is there for as long as mms runs.
            unsafe {
                if SetWindowSubclass(window, Some(answer), ID, 0) == 0 {
                    return None;
                }
                // Has the system ask again how much of it the frame takes.
                SetWindowPos(window, ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            Some(Self(window))
        }

        pub fn is_maximised(&self) -> bool {
            // SAFETY: a plain question to the system.
            unsafe { IsZoomed(self.0) != 0 }
        }
    }

    /// How thick the edge is that a window is resized by, in pixels.
    unsafe fn edge(window: HWND) -> i32 {
        unsafe {
            let dpi = GetDpiForWindow(window);
            GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        }
    }

    unsafe extern "system" fn answer(window: HWND, message: u32, w: WPARAM, l: LPARAM, id: usize, _: usize) -> LRESULT {
        unsafe {
            match message {
                // What we draw on reaches up to the window's top; the other sides are where the system has
                // them. In full screen it has no title bar to begin with.
                WM_NCCALCSIZE if GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION => {
                    // Whatever `w` says, this begins with the window's own rectangle.
                    let rect = l as *mut RECT;
                    let top = (*rect).top;
                    let result = DefSubclassProc(window, message, w, l);
                    // Maximised, a window reaches past the screen by its edges.
                    (*rect).top = top + if IsZoomed(window) != 0 { edge(window) } else { 0 };
                    return result;
                }
                // The upper edge is ours now, so it is for us to say that the window is resized by it.
                WM_NCHITTEST => {
                    let hit = DefSubclassProc(window, message, w, l);
                    let mut rect = RECT::default();
                    if hit == HTCLIENT as LRESULT && IsZoomed(window) == 0 && GetWindowRect(window, &mut rect) != 0 {
                        // Signed, as another screen may be to the left of or above the first.
                        let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
                        let edge = edge(window);
                        // Half as thick as the others, which lie outside of what is drawn.
                        if y < rect.top + edge / 2 {
                            return match x {
                                x if x < rect.left + 2 * edge => HTTOPLEFT,
                                x if x >= rect.right - 2 * edge => HTTOPRIGHT,
                                _ => HTTOP,
                            } as LRESULT;
                        }
                    }
                    return hit;
                }
                WM_NCDESTROY => {
                    RemoveWindowSubclass(window, Some(answer), id);
                }
                _ => {}
            }
            DefSubclassProc(window, message, w, l)
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::Cell;

    use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, Imp, Sel};
    use objc2::{DefinedClass, MainThreadOnly, define_class, ffi, msg_send, sel};
    use objc2_app_kit::{NSButton, NSView, NSViewFrameDidChangeNotification, NSWindow, NSWindowButton, NSWindowStyleMask};
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject, NSPoint, NSUserDefaults, ns_string};

    /// The space between the window's buttons, as the system sets them.
    const GAP: f64 = 9.0;

    /// What a double-click on a title bar does, from the system's Desktop & Dock settings.
    pub enum DoubleClick {
        Zoom,
        Minimize,
        Nothing,
    }

    pub fn double_click() -> DoubleClick {
        let action = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleActionOnDoubleClick"));
        match action.map(|a| a.to_string()).as_deref() {
            Some("Minimize") => DoubleClick::Minimize,
            Some("None") => DoubleClick::Nothing,
            _ => DoubleClick::Zoom,
        }
    }

    pub struct Window {
        window: Retained<NSWindow>,
        buttons: Retained<Buttons>,
    }

    impl Window {
        pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
            let RawWindowHandle::AppKit(handle) = cc.window_handle().ok()?.as_raw() else { return None };
            // SAFETY: the handle is of the window's live content view, and this is the main thread.
            let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
            keep_drags(view);
            let window = view.window()?;
            let buttons = Buttons::new(&window)?;
            Some(Self { window, buttons })
        }

        pub fn is_zoomed(&self) -> bool {
            self.window.isZoomed()
        }

        /// Centres the window's buttons in a bar `height` tall along its top, as far from its left
        /// edge as from its top, and returns the width of the cell they are centred in. In full
        /// screen they are in the system's own bar, which slides in over ours: no cell then.
        pub fn center_buttons(&self, height: f64) -> f64 {
            self.buttons.ivars().height.set(height.round());
            self.buttons.center()
        }
    }

    pub struct ButtonsIvars {
        window: Retained<NSWindow>,
        /// Close, minimise and zoom, from left to right.
        buttons: [Retained<NSButton>; 3],
        /// The view along the window's top that the buttons' own view fills. The system makes it
        /// as tall as its title bar; outside it, the buttons would be cut off and take no clicks.
        container: Retained<NSView>,
        /// How tall the bar is that they are centred in.
        height: Cell<f64>,
        /// Whether they are being centred: moving them tells of itself too, and going in and out of
        /// full screen the system answers it by moving them again, without end.
        centering: Cell<bool>,
    }

    define_class!(
        /// The window's buttons, kept centred: the system puts them back whenever it lays the
        /// window out, as at every step of resizing it, and is corrected there and then, before
        /// that is seen.
        // SAFETY: NSObject has no subclassing requirements, and there is no Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "MmsWindowButtons"]
        #[ivars = ButtonsIvars]
        pub struct Buttons;

        impl Buttons {
            #[unsafe(method(frameChanged:))]
            fn frame_changed(&self, _: &NSNotification) {
                if !self.ivars().centering.get() {
                    self.center();
                }
            }
        }
    );

    impl Buttons {
        fn new(window: &Retained<NSWindow>) -> Option<Retained<Self>> {
            let button = |b| window.standardWindowButton(b);
            let buttons = [button(NSWindowButton::CloseButton)?, button(NSWindowButton::MiniaturizeButton)?, button(NSWindowButton::ZoomButton)?];
            // SAFETY: views of a live window, on the main thread.
            let container = unsafe { buttons[0].superview()?.superview()? };
            let height = Cell::new(container.frame().size.height);
            let this = Self::alloc(window.mtm()).set_ivars(ButtonsIvars { window: window.clone(), buttons, container, height, centering: Cell::new(false) });
            // SAFETY: NSObject's init.
            let this: Retained<Self> = unsafe { msg_send![super(this), init] };
            let ButtonsIvars { buttons, container, .. } = this.ivars();
            for view in buttons.iter().map(|b| &***b as &NSView).chain([&**container]) {
                view.setPostsFrameChangedNotifications(true);
                // SAFETY: `frameChanged:` takes the notification; an observer that is gone is
                // dropped from the centre by the system.
                unsafe {
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(&this, sel!(frameChanged:), Some(NSViewFrameDidChangeNotification), Some(view));
                }
            }
            Some(this)
        }

        fn center(&self) -> f64 {
            let ButtonsIvars { window, buttons, container, height, centering } = self.ivars();
            let height = height.get();
            let away = buttons[0].window().is_none_or(|w| w != *window);
            if away || window.styleMask().contains(NSWindowStyleMask::FullScreen) {
                return 0.0;
            }
            centering.set(true);
            let mut frame = container.frame();
            if frame.size.height != height {
                frame.origin.y += frame.size.height - height;
                frame.size.height = height;
                container.setFrame(frame);
            }
            let size = buttons[0].frame().size;
            let margin = ((height - size.height) / 2.0).round();
            let step = size.width + GAP;
            for (i, button) in buttons.iter().enumerate() {
                let origin = NSPoint::new(margin + step * i as f64, margin);
                if button.frame().origin != origin {
                    button.setFrameOrigin(origin);
                }
            }
            centering.set(false);
            margin * 2.0 + step * 2.0 + size.width
        }
    }

    /// Has the system leave drags along the window's top to its content view, where it would move
    /// the window by them, whatever is being dragged there.
    fn keep_drags(view: &NSView) {
        extern "C-unwind" fn no(_: &AnyObject, _: Sel) -> Bool {
            Bool::NO
        }
        let class = view.class() as *const _ as *mut _;
        // SAFETY: the method takes no arguments and returns a BOOL, as `no` does and the type
        // encoding says. The class is winit's own, which doesn't define the method.
        unsafe {
            let imp = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(no);
            ffi::class_addMethod(class, sel!(mouseDownCanMoveWindow), imp, c"B@:".as_ptr());
        }
    }
}
