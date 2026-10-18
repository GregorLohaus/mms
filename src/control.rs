use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crate::plugin::Waker;

pub const SUBCOMMAND: &str = "--send";

pub struct Request {
    pub line: String,
    pub reply: Sender<String>,
}

pub struct Server {
    rx: Receiver<Request>,
    path: PathBuf,
}

pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir).join("mms.sock"),
        None => PathBuf::from(format!("/tmp/mms-{}.sock", unsafe { libc::getuid() })),
    }
}

fn bind(path: &Path) -> Result<UnixListener, String> {
    match UnixListener::bind(path) {
        Ok(l) => Ok(l),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(format!("another mms instance owns {}", path.display()));
            }
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
            UnixListener::bind(path).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

fn serve(stream: UnixStream, tx: Sender<Request>, waker: Waker) {
    let Ok(mut writer) = stream.try_clone() else { return };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let (reply_tx, reply_rx) = channel();
        if tx.send(Request { line, reply: reply_tx }).is_err() {
            break;
        }
        waker();
        let reply = reply_rx
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|_| "error timed out".into());
        let reply = if reply.ends_with('\n') { reply } else { reply + "\n" };
        if writer.write_all(reply.as_bytes()).is_err() {
            break;
        }
    }
}

impl Server {
    pub fn start(waker: Waker) -> Result<Self, String> {
        let path = socket_path();
        let listener = bind(&path)?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("control".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let tx = tx.clone();
                    let waker = waker.clone();
                    std::thread::spawn(move || serve(stream, tx, waker));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { rx, path })
    }

    pub fn requests(&self) -> Vec<Request> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn split(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => {
                current.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(current);
    }
    out
}

pub fn run_client(args: &[String]) -> i32 {
    let line = args
        .iter()
        .map(|a| if a.contains(char::is_whitespace) { format!("\"{a}\"") } else { a.clone() })
        .collect::<Vec<_>>()
        .join(" ");
    let path = socket_path();
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot connect to {}: {e}", path.display());
            return 2;
        }
    };
    if stream.write_all(format!("{line}\n").as_bytes()).is_err() {
        return 2;
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    print!("{reply}");
    if reply.starts_with("error") { 1 } else { 0 }
}

pub fn write_png(path: &Path, image: &eframe::egui::ColorImage) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.size[0] as u32, image.size[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    let data: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    writer.write_image_data(&data).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn splits_quoted_arguments() {
        assert_eq!(split(r#"add-plugin 0 "Odin2 Synth" clap"#), ["add-plugin", "0", "Odin2 Synth", "clap"]);
        assert_eq!(split("  play  "), ["play"]);
        assert_eq!(split(r#"rename 1 """#), ["rename", "1", ""]);
    }
}
