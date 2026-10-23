use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask,
    PropMode, Window, WindowClass,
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

use super::{Handle, WindowEvent};

pub struct Desktop {
    conn: RustConnection,
    root: Window,
    depth: u8,
    visual: u32,
    atoms: Atoms,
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
        Ok(Self {
            conn,
            root,
            depth,
            visual,
            atoms,
        })
    }

    pub fn create(&self, title: &str, width: u32, height: u32, resizable: bool) -> Result<Handle, String> {
        let err = |e: &dyn std::fmt::Display| format!("X11: {e}");
        let window = self.conn.generate_id().map_err(|e| err(&e))?;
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
                width.max(1) as u16,
                height.max(1) as u16,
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
        let _ = hints.set_normal_hints(&self.conn, window);
    }

    pub fn resize(&self, window: Handle, width: u32, height: u32, resizable: bool) {
        let window = window as Window;
        self.set_resizable(window, width, height, resizable);
        let _ = self.conn.configure_window(
            window,
            &ConfigureWindowAux::new().width(width.max(1)).height(height.max(1)),
        );
        let _ = self.conn.flush();
    }

    pub fn destroy(&self, window: Handle) {
        let _ = self.conn.destroy_window(window as Window);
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

    pub fn poll(&self) -> Vec<WindowEvent> {
        let mut events = Vec::new();
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            match event {
                Event::ClientMessage(ClientMessageEvent { window, data, .. })
                    if data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW =>
                {
                    events.push(WindowEvent::Close(window as Handle));
                }
                Event::ConfigureNotify(e) => {
                    events.push(WindowEvent::Resized(e.window as Handle, e.width as u32, e.height as u32));
                }
                _ => {}
            }
        }
        events
    }
}
