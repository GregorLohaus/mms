//! Plugin editor windows on Linux, under X11. In mms each is a child of its window, put where the window that
//! mms draws around it is (`ui::plugin_window`), with what mms draws over it shaped out of it. Without a
//! window of mms's to be in, as under Wayland, in tests and in a plugin process, it is one of the system's.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use eframe::egui;
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ClipOrdering, ConfigureWindowAux, ConnectionExt, CreateWindowAux, Cursor, EventMask, InputFocus, KeyButMask,
    KeyPressEvent, PropMode, Rectangle, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        _NET_WM_NAME,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DIALOG,
        UTF8_STRING,
    }
}

use super::{Handle, Place, WindowEvent, in_sight, is_in};

struct Inside {
    size: (u32, u32),
    place: Option<Place>,
    in_sight: Vec<[i32; 4]>,
}

enum Heard {
    Event(Event),
    Pressed(Window, i32, i32),
}

pub struct Desktop {
    conn: Arc<RustConnection>,
    root: Window,
    depth: u8,
    visual: u32,
    atoms: Atoms,
    outside: Option<Window>,
    keys: Window,
    arrow: Cursor,
    inside: RefCell<HashMap<Window, Inside>>,
    sizes: RefCell<HashMap<Window, (u32, u32)>>,
    heard: Arc<Mutex<Vec<Heard>>>,
    reading: Cell<bool>,
    events: RefCell<Vec<WindowEvent>>,
    typed: RefCell<Vec<egui::Event>>,
    held: RefCell<HashSet<u8>>,
    modifiers: Cell<egui::Modifiers>,
    keymap: RefCell<Option<(u8, usize, Vec<u32>)>>,
}

fn arrow(conn: &RustConnection, screen: usize) -> Option<Cursor> {
    let database = x11rb::resource_manager::new_from_default(conn).ok()?;
    let handle = x11rb::cursor::Handle::new(conn, screen, &database).ok()?.reply().ok()?;
    handle.load_cursor(conn, "left_ptr").ok()
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| format!("X11: {e}"))?;
        let atoms = Atoms::new(&conn)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let s = &conn.setup().roots[screen];
        let (root, depth, visual) = (s.root, s.root_depth, s.root_visual);
        let outside = crate::platform::window().map(|w| w as Window);
        let (mut keys, mut arrow_cursor) = (x11rb::NONE, x11rb::NONE);
        if let Some(outside) = outside {
            arrow_cursor = arrow(&conn, screen).unwrap_or(x11rb::NONE);
            keys = conn.generate_id().map_err(|e| e.to_string())?;
            let aux = CreateWindowAux::new().event_mask(EventMask::KEY_PRESS | EventMask::KEY_RELEASE);
            conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, keys, outside, -1, -1, 1, 1, 0, WindowClass::INPUT_ONLY, x11rb::COPY_FROM_PARENT, &aux)
                .map_err(|e| e.to_string())?;
            conn.map_window(keys).map_err(|e| e.to_string())?;
            if conn.xinput_xi_query_version(2, 2).ok().and_then(|c| c.reply().ok()).is_some() {
                let mask = xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![xinput::XIEventMask::RAW_BUTTON_PRESS] };
                let _ = conn.xinput_xi_select_events(root, &[mask]);
            }
            if conn.xkb_use_extension(1, 0).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.supported) {
                let auto = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
                let _ = conn.xkb_per_client_flags(xkb::ID::USE_CORE_KBD.into(), auto, auto, xkb::BoolCtrl::from(0u32), xkb::BoolCtrl::from(0u32), xkb::BoolCtrl::from(0u32));
            }
            conn.flush().map_err(|e| e.to_string())?;
        }
        Ok(Self {
            conn: Arc::new(conn),
            root,
            depth,
            visual,
            atoms,
            outside,
            keys,
            arrow: arrow_cursor,
            inside: RefCell::default(),
            sizes: RefCell::default(),
            heard: Arc::default(),
            reading: Cell::new(false),
            events: RefCell::default(),
            typed: RefCell::default(),
            held: RefCell::default(),
            modifiers: Cell::default(),
            keymap: RefCell::default(),
        })
    }

    pub fn wake(&self, waker: crate::plugin::Waker) {
        if self.outside.is_none() || self.reading.replace(true) {
            return;
        }
        let (conn, heard, outside) = (self.conn.clone(), self.heard.clone(), self.outside.unwrap_or_default());
        let _ = std::thread::Builder::new().name("x11-editors".into()).spawn(move || {
            while let Ok(event) = conn.wait_for_event() {
                let heard_now = match event {
                    Event::XinputRawButtonPress(press) if (1..=3).contains(&press.detail) => {
                        let Some(pointer) = conn.query_pointer(outside).ok().and_then(|c| c.reply().ok()) else { continue };
                        if !pointer.same_screen || pointer.child == x11rb::NONE {
                            continue;
                        }
                        Heard::Pressed(pointer.child, pointer.win_x.into(), pointer.win_y.into())
                    }
                    Event::XinputRawButtonPress(_) => continue,
                    event => Heard::Event(event),
                };
                heard.lock().unwrap_or_else(|e| e.into_inner()).push(heard_now);
                waker();
            }
        });
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        let err = |e: &dyn std::fmt::Display| format!("X11: {e}");
        let window = self.conn.generate_id().map_err(|e| err(&e))?;
        let (w, h) = (width.max(1), height.max(1));
        if let Some(outside) = self.outside {
            let aux = CreateWindowAux::new().background_pixel(0).event_mask(EventMask::STRUCTURE_NOTIFY).cursor(self.arrow);
            self.conn
                .create_window(x11rb::COPY_DEPTH_FROM_PARENT, window, outside, -30000, -30000, w as u16, h as u16, 0, WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT, &aux)
                .map_err(|e| err(&e))?;
            self.conn.map_window(window).map_err(|e| err(&e))?;
            self.conn.flush().map_err(|e| err(&e))?;
            self.inside.borrow_mut().insert(window, Inside { size: (w, h), place: None, in_sight: Vec::new() });
            self.sizes.borrow_mut().insert(window, (w, h));
            return Ok(window as Handle);
        }
        let aux = CreateWindowAux::new()
            .background_pixel(0x1c1c1e)
            .event_mask(EventMask::STRUCTURE_NOTIFY);
        self.conn
            .create_window(
                self.depth,
                window,
                self.root,
                0,
                0,
                w as u16,
                h as u16,
                0,
                WindowClass::INPUT_OUTPUT,
                self.visual,
                &aux,
            )
            .map_err(|e| err(&e))?;
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                self.atoms.WM_PROTOCOLS,
                AtomEnum::ATOM,
                &[self.atoms.WM_DELETE_WINDOW],
            )
            .map_err(|e| err(&e))?;
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                self.atoms._NET_WM_WINDOW_TYPE,
                AtomEnum::ATOM,
                &[self.atoms._NET_WM_WINDOW_TYPE_DIALOG],
            )
            .map_err(|e| err(&e))?;
        self.set_title(window, title);
        self.set_resizable(window, width, height, resizable);
        self.conn.map_window(window).map_err(|e| err(&e))?;
        self.conn.flush().map_err(|e| err(&e))?;
        self.sizes.borrow_mut().insert(window, (w, h));
        Ok(window as Handle)
    }

    fn set_title(&self, window: Window, title: &str) {
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        );
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            window,
            self.atoms._NET_WM_NAME,
            self.atoms.UTF8_STRING,
            title.as_bytes(),
        );
    }

    fn set_resizable(&self, window: Window, width: u32, height: u32, resizable: bool) {
        let mut hints = WmSizeHints::new();
        if !resizable {
            hints.min_size = Some((width as i32, height as i32));
            hints.max_size = Some((width as i32, height as i32));
        }
        let _ = hints.set_normal_hints(&*self.conn, window);
    }

    pub fn resize(&self, window: Handle, width: u32, height: u32, resizable: bool) {
        let window = window as Window;
        let (w, h) = (width.max(1), height.max(1));
        match self.inside.borrow_mut().get_mut(&window) {
            Some(inside) => inside.size = (w, h),
            None => self.set_resizable(window, width, height, resizable),
        }
        let _ = self.conn.configure_window(window, &ConfigureWindowAux::new().width(w).height(h));
        let _ = self.conn.flush();
    }

    pub fn destroy(&self, window: Handle) {
        let window = window as Window;
        if self.inside.borrow_mut().remove(&window).is_some() && self.focus().is_some_and(|f| f != self.keys && self.is_under(f, window)) {
            self.take_keyboard();
        }
        self.sizes.borrow_mut().remove(&window);
        let _ = self.conn.destroy_window(window);
        let _ = self.conn.flush();
    }

    /// For a plugin process, which makes its editors' windows itself.
    pub fn connect_for_host() -> Result<Self, String> {
        Self::connect()
    }

    /// Shows or hides every editor window; only a plugin process on macOS needs telling.
    pub fn show_all(&self, _show: bool) {}

    /// Waits up to `wait` seconds; window events are read by `poll`.
    pub fn pump(&self, wait: f64) {
        std::thread::sleep(std::time::Duration::from_secs_f64(wait));
    }

    pub fn inside(&self, window: Handle) -> Option<(u32, u32)> {
        self.inside.borrow().get(&(window as Window)).map(|i| i.size)
    }

    pub fn ask(&self, window: Handle, width: u32, height: u32, resizable: bool) {
        self.resize(window, width, height, resizable);
    }

    pub fn place(&self, window: Handle, place: Option<Place>) {
        let window = window as Window;
        let mut inside = self.inside.borrow_mut();
        let Some(editor) = inside.get_mut(&window) else { return };
        if editor.place == place {
            return;
        }
        let was = std::mem::replace(&mut editor.place, place.clone());
        let Some(new) = place else {
            editor.in_sight.clear();
            drop(inside);
            if self.focus().is_some_and(|f| f != self.keys && self.is_under(f, window)) {
                self.take_keyboard();
            }
            let _ = self.conn.unmap_window(window);
            let _ = self.conn.flush();
            return;
        };
        let (w, h) = editor.size;
        let (at, [left, top, right, bottom]) = (new.at, new.shown);
        editor.in_sight = in_sight(&new);
        let whole = new.over.is_empty() && left <= at.0 && top <= at.1 && right >= at.0 + w as i32 && bottom >= at.1 + h as i32;
        if whole {
            let _ = self.conn.shape_mask(SO::SET, SK::BOUNDING, window, 0, 0, x11rb::NONE);
        } else {
            let rects: Vec<Rectangle> = editor
                .in_sight
                .iter()
                .map(|[l, t, r, b]| Rectangle { x: (l - at.0) as i16, y: (t - at.1) as i16, width: (r - l) as u16, height: (b - t) as u16 })
                .collect();
            let _ = self.conn.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, window, 0, 0, &rects);
        }
        if was.as_ref().map(|p| p.at) != Some(at) {
            let _ = self.conn.configure_window(window, &ConfigureWindowAux::new().x(at.0).y(at.1));
        }
        if was.is_none() {
            let _ = self.conn.map_window(window);
        }
        let _ = self.conn.flush();
    }

    fn focus(&self) -> Option<Window> {
        self.conn.get_input_focus().ok()?.reply().ok().map(|r| r.focus)
    }

    fn is_under(&self, mut window: Window, above: Window) -> bool {
        for _ in 0..32 {
            if window == above {
                return true;
            }
            match self.conn.query_tree(window).ok().and_then(|c| c.reply().ok()) {
                Some(tree) if tree.parent != x11rb::NONE && window != tree.root => window = tree.parent,
                _ => return false,
            }
        }
        false
    }

    fn set_focus(&self, window: Window) {
        let _ = self.conn.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME);
        let _ = self.conn.flush();
    }

    pub fn take_keyboard(&self) {
        let Some(outside) = self.outside else { return };
        if let Some(focus) = self.focus()
            && focus != outside
            && focus != self.keys
            && self.is_under(focus, outside)
        {
            self.set_focus(outside);
        }
    }

    pub fn guest_has_keyboard(&self) -> bool {
        let Some(outside) = self.outside else { return false };
        self.focus().is_some_and(|f| f != outside && self.is_under(f, outside))
    }

    pub fn keep_keys(&self, keep: bool) {
        let Some(outside) = self.outside else { return };
        let Some(focus) = self.focus() else { return };
        if keep && !self.inside.borrow().is_empty() {
            if focus != self.keys && (focus == outside || self.is_under(focus, outside)) {
                self.set_focus(self.keys);
            }
        } else if focus == self.keys {
            self.set_focus(outside);
        }
    }

    pub fn typed(&self) -> (egui::Modifiers, Vec<egui::Event>) {
        self.read();
        (self.modifiers.get(), std::mem::take(&mut *self.typed.borrow_mut()))
    }

    pub fn poll(&self) -> Vec<WindowEvent> {
        self.read();
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn read(&self) {
        let heard: Vec<Heard> = if self.reading.get() {
            std::mem::take(&mut *self.heard.lock().unwrap_or_else(|e| e.into_inner()))
        } else {
            std::iter::from_fn(|| self.conn.poll_for_event().ok().flatten()).map(Heard::Event).collect()
        };
        for heard in heard {
            match heard {
                Heard::Pressed(window, x, y) => {
                    if self.inside.borrow().get(&window).is_some_and(|i| is_in(&i.in_sight, f64::from(x), f64::from(y))) {
                        self.events.borrow_mut().push(WindowEvent::Clicked(window as Handle));
                    }
                }
                Heard::Event(Event::ClientMessage(ClientMessageEvent { window, data, .. })) if data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW => {
                    self.events.borrow_mut().push(WindowEvent::Close(window as Handle));
                }
                Heard::Event(Event::ConfigureNotify(e)) => {
                    let size = (u32::from(e.width), u32::from(e.height));
                    let mut sizes = self.sizes.borrow_mut();
                    if sizes.get(&e.window).is_some_and(|s| *s != size) {
                        sizes.insert(e.window, size);
                        if let Some(inside) = self.inside.borrow_mut().get_mut(&e.window) {
                            inside.size = size;
                        }
                        self.events.borrow_mut().push(WindowEvent::Resized(e.window as Handle, size.0, size.1));
                    }
                }
                Heard::Event(Event::KeyPress(e)) if e.event == self.keys => self.key(&e, true),
                Heard::Event(Event::KeyRelease(e)) if e.event == self.keys => self.key(&e, false),
                Heard::Event(Event::MappingNotify(_)) => *self.keymap.borrow_mut() = None,
                _ => {}
            }
        }
    }

    fn keysym(&self, keycode: u8, level: usize) -> u32 {
        let mut keymap = self.keymap.borrow_mut();
        if keymap.is_none() {
            let setup = self.conn.setup();
            let (min, count) = (setup.min_keycode, setup.max_keycode - setup.min_keycode + 1);
            let reply = self.conn.get_keyboard_mapping(min, count).ok().and_then(|c| c.reply().ok());
            *keymap = reply.map(|r| (min, usize::from(r.keysyms_per_keycode), r.keysyms));
        }
        let Some((min, per, syms)) = keymap.as_ref() else { return 0 };
        let at = |level: usize| syms.get(usize::from(keycode.wrapping_sub(*min)) * per + level).copied().unwrap_or(0);
        match at(level) {
            0 if level > 0 => at(0),
            sym => sym,
        }
    }

    fn key(&self, event: &KeyPressEvent, pressed: bool) {
        let state = event.state;
        let shift = state.contains(KeyButMask::SHIFT);
        let mut sym = self.keysym(event.detail, usize::from(shift));
        if state.contains(KeyButMask::LOCK) && !shift && (0x61..=0x7a).contains(&sym) {
            sym -= 0x20;
        }
        let mut modifiers = egui::Modifiers { alt: state.contains(KeyButMask::MOD1), ctrl: state.contains(KeyButMask::CONTROL), shift, mac_cmd: false, command: state.contains(KeyButMask::CONTROL) };
        match sym {
            0xffe1 | 0xffe2 => modifiers.shift = pressed,
            0xffe3 | 0xffe4 => (modifiers.ctrl, modifiers.command) = (pressed, pressed),
            0xffe9 | 0xffea => modifiers.alt = pressed,
            _ => {}
        }
        self.modifiers.set(modifiers);
        let repeat = pressed && !self.held.borrow_mut().insert(event.detail);
        if !pressed {
            self.held.borrow_mut().remove(&event.detail);
        }
        let physical = physical_key(event.detail);
        let mut typed = self.typed.borrow_mut();
        if let Some(key) = logical_key(sym).or(physical) {
            typed.push(egui::Event::Key { key, physical_key: physical, pressed, repeat, modifiers });
        }
        if pressed
            && !modifiers.ctrl
            && !modifiers.alt
            && let Some(text) = text(sym)
        {
            typed.push(egui::Event::Text(text.into()));
        }
    }
}

fn logical_key(sym: u32) -> Option<egui::Key> {
    use egui::Key::*;
    const DIGITS: [egui::Key; 10] = [Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9];
    const LETTERS: [egui::Key; 26] = [A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z];
    const FUNCTIONS: [egui::Key; 24] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24];
    Some(match sym {
        0x20 => Space,
        0x21 => Exclamationmark,
        0x27 => Quote,
        0x2b | 0xffab => Plus,
        0x2c => Comma,
        0x2d | 0xffad => Minus,
        0x2e | 0xffae => Period,
        0x2f | 0xffaf => Slash,
        0x30..=0x39 => DIGITS[(sym - 0x30) as usize],
        0xffb0..=0xffb9 => DIGITS[(sym - 0xffb0) as usize],
        0x3a => Colon,
        0x3b => Semicolon,
        0x3d | 0xffbd => Equals,
        0x3f => Questionmark,
        0x41..=0x5a => LETTERS[(sym - 0x41) as usize],
        0x61..=0x7a => LETTERS[(sym - 0x61) as usize],
        0x5b => OpenBracket,
        0x5c => Backslash,
        0x5d => CloseBracket,
        0x60 => Backtick,
        0x7b => OpenCurlyBracket,
        0x7c => Pipe,
        0x7d => CloseCurlyBracket,
        0xff08 => Backspace,
        0xff09 | 0xfe20 => Tab,
        0xff0d | 0xff8d => Enter,
        0xff1b => Escape,
        0xffff | 0xff9f => Delete,
        0xff50 | 0xff95 => Home,
        0xff51 | 0xff96 => ArrowLeft,
        0xff52 | 0xff97 => ArrowUp,
        0xff53 | 0xff98 => ArrowRight,
        0xff54 | 0xff99 => ArrowDown,
        0xff55 | 0xff9a => PageUp,
        0xff56 | 0xff9b => PageDown,
        0xff57 | 0xff9c => End,
        0xff63 | 0xff9e => Insert,
        0xffbe..=0xffd5 => FUNCTIONS[(sym - 0xffbe) as usize],
        _ => return None,
    })
}

fn physical_key(keycode: u8) -> Option<egui::Key> {
    use egui::Key::*;
    const ROWS: [(u8, &[egui::Key]); 5] = [
        (1, &[Escape, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, Num0, Minus, Equals, Backspace, Tab]),
        (16, &[Q, W, E, R, T, Y, U, I, O, P, OpenBracket, CloseBracket, Enter]),
        (30, &[A, S, D, F, G, H, J, K, L, Semicolon, Quote, Backtick]),
        (43, &[Backslash, Z, X, C, V, B, N, M, Comma, Period, Slash]),
        (57, &[Space]),
    ];
    let code = keycode.checked_sub(8)?;
    ROWS.iter().find_map(|(from, keys)| code.checked_sub(*from).and_then(|i| keys.get(usize::from(i))).copied())
}

fn text(sym: u32) -> Option<char> {
    match sym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(sym),
        0x0100_0000..=0x0110_ffff => char::from_u32(sym - 0x0100_0000),
        0xffb0..=0xffb9 => char::from_u32(sym - 0xffb0 + 0x30),
        0xffaa..=0xffaf => char::from_u32(sym - 0xffaa + 0x2a),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_found_by_where_they_are_and_by_what_they_say() {
        assert_eq!(physical_key(38), Some(egui::Key::A));
        assert_eq!(physical_key(24), Some(egui::Key::Q));
        assert_eq!(physical_key(65), Some(egui::Key::Space));
        assert_eq!(physical_key(10), Some(egui::Key::Num1));
        assert_eq!(physical_key(51), Some(egui::Key::Backslash));
        assert_eq!(physical_key(7), None);
        assert_eq!(logical_key(0x61), Some(egui::Key::A));
        assert_eq!(logical_key(0x5a), Some(egui::Key::Z));
        assert_eq!(logical_key(0xffc9), Some(egui::Key::F12));
        assert_eq!(logical_key(0xff0d), Some(egui::Key::Enter));
        assert_eq!(text(0x61), Some('a'));
        assert_eq!(text(0xe9), Some('é'));
        assert_eq!(text(0x0100_20ac), Some('€'));
        assert_eq!(text(0xff0d), None);
    }
}
