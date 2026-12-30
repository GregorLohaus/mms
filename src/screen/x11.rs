use std::sync::Mutex;
use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::composite::{self, ConnectionExt as _};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, ImageOrder, MapState, Window};
use x11rb::rust_connection::RustConnection;

use super::Sources;
use crate::model::TrackInput;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn usable() -> Result<(), String> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t.eq_ignore_ascii_case("wayland"));
    if wayland {
        return Err("Screens and windows are recorded under X11 only, so far".into());
    }
    if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        return Err("There is no X11 display to record".into());
    }
    Ok(())
}

struct Display {
    conn: RustConnection,
    screen: usize,
    root: Window,
    stacking: u32,
    clients: u32,
    pid: u32,
}

type Seen = (Window, Option<String>, Option<u32>);

impl Display {
    fn connect() -> Result<Self, String> {
        usable()?;
        let (conn, screen) = x11rb::connect(None).map_err(text)?;
        let root = conn.setup().roots.get(screen).ok_or("The X11 display has no such screen")?.root;
        let cookies = ["_NET_CLIENT_LIST_STACKING", "_NET_CLIENT_LIST", "_NET_WM_PID"].map(|name| conn.intern_atom(false, name.as_bytes()));
        let mut atoms = [0; 3];
        for (atom, cookie) in atoms.iter_mut().zip(cookies) {
            *atom = cookie.map_err(text)?.reply().map_err(text)?.atom;
        }
        if conn.extension_information(randr::X11_EXTENSION_NAME).map_err(text)?.is_some() {
            let _ = conn.randr_query_version(1, 5).map_err(text)?.reply();
        }
        let [stacking, clients, pid] = atoms;
        Ok(Self { conn, screen, root, stacking, clients, pid })
    }

    fn whole(&self) -> [i32; 4] {
        let screen = &self.conn.setup().roots[self.screen];
        [0, 0, screen.width_in_pixels.into(), screen.height_in_pixels.into()]
    }

    fn monitors(&self) -> Vec<[i32; 4]> {
        let reply = self.conn.randr_get_monitors(self.root, true).ok().and_then(|c| c.reply().ok());
        let mut listed: Vec<(bool, [i32; 4])> =
            reply.map(|r| r.monitors.iter().map(|m| (m.primary, [m.x.into(), m.y.into(), m.width.into(), m.height.into()])).collect()).unwrap_or_default();
        listed.sort_by_key(|(primary, r)| (!primary, r[0], r[1]));
        let mut out: Vec<[i32; 4]> = listed.into_iter().map(|(_, r)| r).filter(|r| r[2] > 0 && r[3] > 0).collect();
        if out.is_empty() {
            out.push(self.whole());
        }
        out
    }

    fn clients(&self) -> Vec<Window> {
        for atom in [self.stacking, self.clients] {
            let reply = self.conn.get_property(false, self.root, atom, AtomEnum::WINDOW, 0, 1 << 16).ok().and_then(|c| c.reply().ok());
            let listed: Vec<Window> = reply.as_ref().and_then(|r| r.value32()).map(Iterator::collect).unwrap_or_default();
            if !listed.is_empty() {
                return listed;
            }
        }
        let Some(tree) = self.conn.query_tree(self.root).ok().and_then(|c| c.reply().ok()) else { return Vec::new() };
        let mut out = Vec::new();
        for (top, class, _) in self.seen(&tree.children) {
            if class.is_some() {
                out.push(top);
            } else if let Some(inner) = self.conn.query_tree(top).ok().and_then(|c| c.reply().ok()) {
                out.extend(self.seen(&inner.children).into_iter().filter(|(_, c, _)| c.is_some()).map(|(w, ..)| w));
            }
        }
        out
    }

    fn seen(&self, windows: &[Window]) -> Vec<Seen> {
        let asked: Vec<_> = windows
            .iter()
            .map(|&w| (w, self.conn.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256).ok(), self.conn.get_property(false, w, self.pid, AtomEnum::CARDINAL, 0, 1).ok()))
            .collect();
        asked
            .into_iter()
            .map(|(w, class, pid)| {
                let class = class.and_then(|c| c.reply().ok()).and_then(|r| class_of(&r.value));
                let pid = pid.and_then(|c| c.reply().ok()).and_then(|r| r.value32().and_then(|mut v| v.next()));
                (w, class, pid)
            })
            .collect()
    }

    fn found(&self) -> Result<Sources, String> {
        let screens = self.monitors().len();
        let mut windows: Vec<(String, Vec<u32>)> = Vec::new();
        for (_, class, pid) in self.seen(&self.clients()) {
            let Some(class) = class else { continue };
            match windows.iter_mut().find(|(c, _)| *c == class) {
                Some((_, pids)) => {
                    if let Some(p) = pid
                        && !pids.contains(&p)
                    {
                        pids.push(p);
                    }
                }
                None => windows.push((class, pid.into_iter().collect())),
            }
        }
        windows.sort_by_key(|(c, _)| c.to_lowercase());
        self.conn.get_input_focus().map_err(text)?.reply().map_err(text)?;
        Ok((screens, windows))
    }

    fn find(&self, class: &str) -> Option<Window> {
        let mut matching: Vec<Window> = self.seen(&self.clients()).into_iter().filter(|(_, c, _)| c.as_deref() == Some(class)).map(|(w, ..)| w).collect();
        matching.reverse();
        let shows = |w: &Window| self.conn.get_window_attributes(*w).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE);
        matching.iter().copied().find(shows).or(matching.first().copied())
    }
}

fn class_of(value: &[u8]) -> Option<String> {
    let class = value.split(|b| *b == 0).nth(1)?;
    let class = String::from_utf8_lossy(class).trim().to_owned();
    (!class.is_empty()).then_some(class)
}

static DISPLAY: Mutex<Option<Display>> = Mutex::new(None);

pub fn sources() -> Result<Sources, String> {
    usable()?;
    let mut held = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    let display = match held.take() {
        Some(display) => display,
        None => Display::connect()?,
    };
    let found = display.found();
    if found.is_ok() {
        *held = Some(display);
    }
    found
}

struct Shm {
    seg: u32,
    addr: *mut u8,
    size: usize,
}

impl Shm {
    fn new(conn: &RustConnection, size: usize) -> Result<Self, String> {
        let id = unsafe { libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600) };
        if id < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let addr = unsafe { libc::shmat(id, std::ptr::null(), libc::SHM_RDONLY) };
        if addr as isize == -1 {
            let e = std::io::Error::last_os_error().to_string();
            unsafe { libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut()) };
            return Err(e);
        }
        let attached = conn.generate_id().map_err(text).and_then(|seg| {
            conn.shm_attach(seg, id as u32, false).map_err(text)?.check().map_err(text)?;
            Ok(seg)
        });
        unsafe { libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut()) };
        match attached {
            Ok(seg) => Ok(Self { seg, addr: addr.cast(), size }),
            Err(e) => {
                unsafe { libc::shmdt(addr) };
                Err(e)
            }
        }
    }

    fn release(self, conn: &RustConnection) {
        let _ = conn.shm_detach(self.seg);
        unsafe { libc::shmdt(self.addr.cast()) };
    }
}

pub struct Grabber {
    display: Display,
    input: TrackInput,
    shm: Option<Shm>,
    shared: bool,
    cursor: bool,
    composite: bool,
    window: Option<(Window, bool)>,
    looked: Option<Instant>,
}

type Target = (u32, [i32; 4], [i32; 2], Option<u32>);

impl Grabber {
    pub fn new(input: TrackInput) -> Result<Self, String> {
        let display = Display::connect()?;
        let (cursor, composite, shared) = {
            let conn = &display.conn;
            let setup = conn.setup();
            let screen = &setup.roots[display.screen];
            let visual = screen.allowed_depths.iter().flat_map(|d| &d.visuals).find(|v| v.visual_id == screen.root_visual);
            let ordered = visual.is_some_and(|v| v.red_mask == 0xff0000 && v.green_mask == 0xff00 && v.blue_mask == 0xff);
            let bits = setup.pixmap_formats.iter().find(|f| f.depth == screen.root_depth).map(|f| f.bits_per_pixel);
            if setup.image_byte_order != ImageOrder::LSB_FIRST || !ordered || bits != Some(32) {
                return Err("The display's pixels are in a form mms doesn't read".into());
            }
            let has = |name: &'static str| conn.extension_information(name).ok().flatten().is_some();
            let cursor = has(xfixes::X11_EXTENSION_NAME) && conn.xfixes_query_version(5, 0).ok().and_then(|c| c.reply().ok()).is_some();
            let composite = has(composite::X11_EXTENSION_NAME)
                && conn.composite_query_version(0, 4).ok().and_then(|c| c.reply().ok()).is_some_and(|v| v.major_version > 0 || v.minor_version >= 2);
            let shared = has(shm::X11_EXTENSION_NAME) && conn.shm_query_version().ok().and_then(|c| c.reply().ok()).is_some();
            (cursor, composite, shared)
        };
        Ok(Self { display, input, shm: None, shared, cursor, composite, window: None, looked: None })
    }

    pub fn grab(&mut self, out: &mut Vec<u8>) -> Result<[usize; 2], String> {
        let (drawable, area, origin, pixmap) = self.target()?;
        let read = self.read(drawable, area, out);
        if let Some(pixmap) = pixmap {
            let _ = self.display.conn.free_pixmap(pixmap);
        }
        read?;
        let size = [area[2] as usize, area[3] as usize];
        if self.cursor {
            self.draw_cursor(out, size, origin);
        }
        Ok(size)
    }

    fn target(&mut self) -> Result<Target, String> {
        match self.input {
            TrackInput::Screens => Ok((self.display.root, self.display.whole(), [0, 0], None)),
            TrackInput::Screen(k) => {
                let m = *self.display.monitors().get(k as usize).ok_or_else(|| format!("There is no screen {}", u16::from(k) + 1))?;
                Ok((self.display.root, m, [m[0], m[1]], None))
            }
            TrackInput::Window(class) => self.window(class.name()),
            _ => Err("Not a screen or a window".into()),
        }
    }

    fn window(&mut self, class: &str) -> Result<Target, String> {
        let (window, own) = match self.window {
            Some(found) => found,
            None => {
                if self.looked.is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
                    return Err(format!("No window of {class} is open"));
                }
                self.looked = Some(Instant::now());
                let window = self.display.find(class).ok_or_else(|| format!("No window of {class} is open"))?;
                let own = self.composite && self.display.conn.composite_redirect_window(window, composite::Redirect::AUTOMATIC).map_err(text)?.check().is_ok();
                self.window = Some((window, own));
                (window, own)
            }
        };
        let conn = &self.display.conn;
        let Ok(geometry) = conn.get_geometry(window).map_err(text)?.reply() else {
            self.window = None;
            return Err(format!("The window of {class} has closed"));
        };
        let position = conn.translate_coordinates(window, self.display.root, 0, 0).map_err(text)?.reply().map_err(text)?;
        let (w, h, border) = (i32::from(geometry.width), i32::from(geometry.height), i32::from(geometry.border_width));
        let origin = [position.dst_x.into(), position.dst_y.into()];
        if own {
            let pixmap = conn.generate_id().map_err(text)?;
            if conn.composite_name_window_pixmap(window, pixmap).map_err(text)?.check().is_ok() {
                return Ok((pixmap, [border, border, w, h], origin, Some(pixmap)));
            }
        }
        Ok((window, [0, 0, w, h], origin, None))
    }

    fn read(&mut self, drawable: u32, [x, y, w, h]: [i32; 4], out: &mut Vec<u8>) -> Result<(), String> {
        if w <= 0 || h <= 0 {
            return Err("There is nothing to see of it".into());
        }
        let size = w as usize * h as usize * 4;
        out.resize(size, 0);
        let (x, y, w, h) = (x as i16, y as i16, w as u16, h as u16);
        if self.shared {
            if self.shm.as_ref().is_none_or(|s| s.size < size) {
                if let Some(old) = self.shm.take() {
                    old.release(&self.display.conn);
                }
                match Shm::new(&self.display.conn, size) {
                    Ok(shm) => self.shm = Some(shm),
                    Err(_) => self.shared = false,
                }
            }
            if let Some(shm) = &self.shm {
                let reply = self.display.conn.shm_get_image(drawable, x, y, w, h, !0, ImageFormat::Z_PIXMAP.into(), shm.seg, 0).map_err(text)?.reply().map_err(text)?;
                if reply.depth != 24 && reply.depth != 32 {
                    return Err("The window's pixels are in a form mms doesn't read".into());
                }
                unsafe { std::ptr::copy_nonoverlapping(shm.addr, out.as_mut_ptr(), size) };
                return Ok(());
            }
        }
        let reply = self.display.conn.get_image(ImageFormat::Z_PIXMAP, drawable, x, y, w, h, !0).map_err(text)?.reply().map_err(text)?;
        if reply.depth != 24 && reply.depth != 32 || reply.data.len() < size {
            return Err("The window's pixels are in a form mms doesn't read".into());
        }
        out.copy_from_slice(&reply.data[..size]);
        Ok(())
    }

    fn draw_cursor(&self, out: &mut [u8], size: [usize; 2], [ox, oy]: [i32; 2]) {
        let Some(c) = self.display.conn.xfixes_get_cursor_image().ok().and_then(|c| c.reply().ok()) else { return };
        let left = i64::from(c.x) - i64::from(c.xhot) - i64::from(ox);
        let top = i64::from(c.y) - i64::from(c.yhot) - i64::from(oy);
        blend_cursor(out, size, &c.cursor_image, [c.width.into(), c.height.into()], [left, top]);
    }
}

fn blend_cursor(out: &mut [u8], [w, h]: [usize; 2], image: &[u32], [cw, ch]: [usize; 2], [left, top]: [i64; 2]) {
    for row in 0..ch {
        let y = top + row as i64;
        if y < 0 || y >= h as i64 {
            continue;
        }
        for col in 0..cw {
            let x = left + col as i64;
            if x < 0 || x >= w as i64 {
                continue;
            }
            let Some(&p) = image.get(row * cw + col) else { return };
            let a = p >> 24;
            if a == 0 {
                continue;
            }
            let i = (y as usize * w + x as usize) * 4;
            for (c, shift) in [0, 8, 16].into_iter().enumerate() {
                let over = (p >> shift) & 255;
                out[i + c] = (over + out[i + c] as u32 * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        if let Some(shm) = self.shm.take() {
            shm.release(&self.display.conn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xproto::{CreateWindowAux, EventMask, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    fn bgra(pixels: &[[u8; 3]]) -> Vec<u8> {
        pixels.iter().flat_map(|[r, g, b]| [*b, *g, *r, 0]).collect()
    }

    #[test]
    fn the_pointer_is_laid_over_the_picture() {
        let mut frame = bgra(&[[100, 100, 100]; 4]);
        let opaque_red = 0xffff_0000;
        let half_blue = 0x8000_0080;
        blend_cursor(&mut frame, [2, 2], &[opaque_red, half_blue], [2, 1], [1, 1]);
        assert_eq!(&frame[..12], &bgra(&[[100, 100, 100]; 3])[..]);
        assert_eq!(&frame[12..15], &[0, 0, 255]);
        blend_cursor(&mut frame, [2, 2], &[half_blue], [1, 1], [0, 0]);
        assert_eq!(&frame[..3], &[128 + 49, 49, 49]);
    }

    #[test]
    fn a_class_is_the_second_name_of_a_window() {
        assert_eq!(class_of(b"Navigator\0firefox-esr\0").as_deref(), Some("firefox-esr"));
        assert_eq!(class_of(b"only\0"), None);
        assert_eq!(class_of(b"a\0 \0"), None);
    }

    #[test]
    #[ignore]
    fn a_window_and_the_screen_are_recorded() {
        let display = std::env::var("MMS_TEST_DISPLAY").expect("MMS_TEST_DISPLAY, an X server to draw on: Xephyr :7");
        unsafe { std::env::set_var("DISPLAY", &display) };
        let (conn, screen) = x11rb::connect(Some(&display)).unwrap();
        let root = &conn.setup().roots[screen];
        let window = conn.generate_id().unwrap();
        let colour = 0x00c0_4010;
        let aux = CreateWindowAux::new().background_pixel(colour).event_mask(EventMask::EXPOSURE);
        conn.create_window(root.root_depth, window, root.root, 30, 40, 200, 100, 0, WindowClass::INPUT_OUTPUT, root.root_visual, &aux).unwrap();
        conn.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, b"test\0mms-screen-test\0").unwrap();
        conn.map_window(window).unwrap();
        conn.flush().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let (_, windows) = sources().unwrap();
        assert!(windows.iter().any(|(c, _)| c == "mms-screen-test"), "{windows:?}");
        let input = TrackInput::from_key("window:mms-screen-test").unwrap();
        let mut grabber = Grabber::new(input).unwrap();
        let mut out = Vec::new();
        let size = grabber.grab(&mut out).unwrap();
        assert_eq!(size, [200, 100]);
        let middle = (50 * 200 + 100) * 4;
        assert_eq!(&out[middle..middle + 3], &[0x10, 0x40, 0xc0]);
        let mut whole = Grabber::new(TrackInput::Screen(0)).unwrap();
        let size = whole.grab(&mut out).unwrap();
        assert_eq!(size, [root.width_in_pixels as usize, root.height_in_pixels as usize]);
        let inside = ((40 + 50) * size[0] + 30 + 100) * 4;
        assert_eq!(&out[inside..inside + 3], &[0x10, 0x40, 0xc0]);
    }
}
