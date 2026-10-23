use super::{Handle, WindowEvent};

pub struct Desktop;

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        Err("Plugin editor windows are not supported on this platform yet".into())
    }

    pub fn create(&self, _title: &str, _width: u32, _height: u32, _resizable: bool) -> Result<Handle, String> {
        Err("Plugin editor windows are not supported on this platform yet".into())
    }

    pub fn resize(&self, _window: Handle, _width: u32, _height: u32, _resizable: bool) {}

    pub fn destroy(&self, _window: Handle) {}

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
        Vec::new()
    }
}
