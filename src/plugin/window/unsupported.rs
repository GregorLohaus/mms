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

    pub fn poll(&self) -> Vec<WindowEvent> {
        Vec::new()
    }
}
