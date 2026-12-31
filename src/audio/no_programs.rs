//! What one program plays can be had alone only on Linux with PipeWire, on macOS and on Windows.

use super::input::Reader;

pub struct Programs;

pub struct Capture;

impl Programs {
    pub fn start() -> Result<Self, String> {
        Err("Only on Linux, with PipeWire, on macOS and on Windows".into())
    }

    pub fn playing(&self) -> Vec<String> {
        Vec::new()
    }

    pub fn open(&self, _whose: super::Whose, _rate: u32) -> Result<(Capture, Reader), String> {
        Err("Only on Linux, with PipeWire, on macOS and on Windows".into())
    }
}
