use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::net::{TcpListener as Listener, TcpStream as Stream};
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

#[cfg(unix)]
pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir).join("mms.sock"),
        // In the sandbox its own folder is all it may make one in. `--send` is in it too, and looks there.
        None if crate::sandbox::active() => std::env::temp_dir().join("mms.sock"),
        None => PathBuf::from(format!("/tmp/mms-{}.sock", unsafe { libc::getuid() })),
    }
}

#[cfg(windows)]
pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => PathBuf::from(dir).join("mms.port"),
        None => crate::platform::data_dir().unwrap_or_else(std::env::temp_dir).join("control.port"),
    }
}

#[cfg(unix)]
fn bind(path: &Path) -> Result<(Listener, Option<String>), String> {
    match Listener::bind(path) {
        Ok(l) => Ok((l, None)),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if Stream::connect(path).is_ok() {
                return Err(format!("another mms instance owns {}", path.display()));
            }
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
            Listener::bind(path).map(|l| (l, None)).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(windows)]
fn bind(path: &Path) -> Result<(Listener, Option<String>), String> {
    if connect(path).is_ok() {
        return Err(format!("another mms instance owns {}", path.display()));
    }
    let listener = Listener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let token = token();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, format!("{port} {token}")).map_err(|e| e.to_string())?;
    Ok((listener, Some(token)))
}

#[cfg(windows)]
fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

#[cfg(unix)]
fn connect(path: &Path) -> std::io::Result<Stream> {
    Stream::connect(path)
}

#[cfg(windows)]
fn connect(path: &Path) -> std::io::Result<Stream> {
    let text = std::fs::read_to_string(path)?;
    let mut parts = text.split_whitespace();
    let port: u16 = parts.next().and_then(|p| p.parse().ok()).ok_or_else(|| std::io::Error::other("bad port file"))?;
    let token = parts.next().unwrap_or_default().to_string();
    let mut stream = Stream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))?;
    stream.write_all(format!("{token}\n").as_bytes())?;
    Ok(stream)
}

fn serve(stream: Stream, token: Option<String>, tx: Sender<Request>, waker: Waker) {
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut lines = BufReader::new(stream).lines();
    if let Some(token) = token
        && lines.next().and_then(Result::ok).is_none_or(|first| first.trim() != token)
    {
        return;
    }
    for line in lines {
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
        let (listener, token) = bind(&path)?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("control".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let tx = tx.clone();
                    let waker = waker.clone();
                    let token = token.clone();
                    std::thread::spawn(move || serve(stream, token, tx, waker));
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
    let mut stream = match connect(&path) {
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
    std::fs::write(path, png(image)?).map_err(|e| e.to_string())
}

pub fn png(image: &eframe::egui::ColorImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.size[0] as u32, image.size[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    let data: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    writer.write_image_data(&data).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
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
