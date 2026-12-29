use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// wgpu everywhere: the video compositor shares egui's GPU device (Metal, Vulkan or DX12).
pub const RENDERER: eframe::Renderer = eframe::Renderer::Wgpu;

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn home() -> Option<PathBuf> {
    var("HOME").or_else(|| var("USERPROFILE"))
}

pub fn config_dir() -> Option<PathBuf> {
    let base = var("XDG_CONFIG_HOME").or_else(|| match cfg!(windows) {
        true => var("APPDATA"),
        false => home().map(|h| h.join(".config")),
    })?;
    Some(base.join("mms"))
}

pub fn data_dir() -> Option<PathBuf> {
    let base = var("XDG_DATA_HOME").or_else(|| match cfg!(windows) {
        true => var("LOCALAPPDATA"),
        false => home().map(|h| h.join(".local").join("share")),
    })?;
    Some(base.join("mms"))
}

pub fn cache_dir() -> Option<PathBuf> {
    match var("XDG_CACHE_HOME") {
        Some(base) => Some(base.join("mms")),
        None if cfg!(windows) => var("LOCALAPPDATA").map(|b| b.join("mms").join("cache")),
        None => home().map(|h| h.join(".cache").join("mms")),
    }
}

/// Puts the file `from` in the place of `to`, by copying it where that is on another disk.
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_err() {
        std::fs::copy(from, to)?;
        let _ = std::fs::remove_file(from);
    }
    Ok(())
}

/// The name one is logged in with.
pub fn user() -> String {
    ["USER", "USERNAME"].iter().find_map(|name| std::env::var(name).ok()).filter(|name| !name.trim().is_empty()).unwrap_or("Someone".into())
}

/// What this computer runs, as someone else reads it: "macOS 26.5, aarch64".
pub fn system() -> String {
    static SYSTEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SYSTEM
        .get_or_init(|| {
            let said = |program: &str, args: &[&str]| command(program).args(args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
            let name = match std::env::consts::OS {
                "macos" => said("sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}")),
                "windows" => said("cmd", &["/c", "ver"]),
                _ => std::fs::read_to_string("/etc/os-release").ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|n| n.trim_matches('"').to_string()))),
            };
            format!("{}, {}", name.unwrap_or(std::env::consts::OS.into()), std::env::consts::ARCH)
        })
        .clone()
}

/// Where a program started by its name is looked for, in this order: beside mms, where the PATH says,
/// and where Homebrew has it, as an app that the Finder starts isn't told of that in its PATH.
fn program_dirs(exe: Option<&Path>, path: &OsStr) -> Vec<PathBuf> {
    let homebrew: &[&str] = if cfg!(target_os = "macos") { &["/opt/homebrew/bin", "/usr/local/bin"] } else { &[] };
    let beside = exe.and_then(Path::parent).map(Path::to_path_buf);
    beside.into_iter().chain(std::env::split_paths(path)).chain(homebrew.iter().map(PathBuf::from)).collect()
}

fn find(program: &OsStr) -> Option<PathBuf> {
    let name = Path::new(program);
    if name.components().count() != 1 {
        return None;
    }
    let dirs = program_dirs(std::env::current_exe().ok().as_deref(), &std::env::var_os("PATH").unwrap_or_default());
    dirs.iter().map(|dir| dir.join(name).with_extension(std::env::consts::EXE_EXTENSION)).find(|p| p.is_file())
}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let program = program.as_ref();
    #[allow(unused_mut)]
    let mut command = Command::new(find(program).as_deref().map_or(program, |p| p.as_os_str()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

pub fn attach_console() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

/// The app's window (on macOS the view in it that mms draws on, on Linux its X11 window and none under
/// Wayland), for what else of the system's wants to know it: plugins' editors that are in it, its cursor,
/// and on Windows whose the system's dialogs are.
#[cfg(editors_inside)]
static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(editors_inside)]
pub fn window() -> Option<isize> {
    Some(WINDOW.load(std::sync::atomic::Ordering::Relaxed)).filter(|w| *w != 0)
}

/// Whether something in the app's window that isn't mms's own has the keyboard: a plugin's editor.
#[cfg(windows)]
pub fn guest_has_keyboard() -> bool {
    use windows_sys::Win32::UI::{Input::KeyboardAndMouse::GetFocus, WindowsAndMessaging::IsChild};
    // SAFETY: neither changes anything, and a window that has gone is no child.
    window().is_some_and(|w| unsafe { IsChild(w as _, GetFocus()) } != 0)
}

/// Real-time threads on Linux are given a limit of how long they may run without a rest, by rtkit, and
/// whoever has a thread made one (cpal, `audio_thread_priority`) lowers the warning short of it to a single
/// buffer, for the whole process. Its signal would end mms at a buffer that took long, as while a plugin
/// loads its sounds; only the limit itself does, for a thread that hangs.
pub fn outlast_soft_rt_limit() {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::signal(libc::SIGXCPU, libc::SIG_IGN);
    }
}

/// Ends mms at once, for when what is left to do would never end.
pub fn end() -> ! {
    // Without telling the libraries in it, which `exit` does: one of them is what hangs.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0)
}

/// Takes note of the app's window as it opens, and on Windows gives it the icon mms.exe has.
pub fn opened(cc: &eframe::CreationContext<'_>) {
    #[cfg(windows)]
    {
        use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON};
        let Ok(RawWindowHandle::Win32(handle)) = cc.window_handle().map(|h| h.as_raw()) else { return };
        let window = handle.hwnd.get();
        WINDOW.store(window, std::sync::atomic::Ordering::Relaxed);
        for (which, size) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            // SAFETY: the window is live and this thread's. The icon is the first in mms.exe (build.rs), if
            // there is one, and kept.
            unsafe {
                let size = GetSystemMetrics(size);
                let icon = LoadImageW(GetModuleHandleW(std::ptr::null()), 1 as *const u16, IMAGE_ICON, size, size, 0);
                if !icon.is_null() {
                    SendMessageW(window as _, WM_SETICON, which as usize, icon as isize);
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
        if let Ok(RawWindowHandle::AppKit(handle)) = cc.window_handle().map(|h| h.as_raw()) {
            WINDOW.store(handle.ns_view.as_ptr() as isize, std::sync::atomic::Ordering::Relaxed);
        }
    }
    #[cfg(target_os = "linux")]
    {
        use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
        let window = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(handle)) => handle.window as isize,
            Ok(RawWindowHandle::Xcb(handle)) => handle.window.get() as isize,
            _ => 0,
        };
        WINDOW.store(window, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(editors_inside))]
    let _ = cc;
}

pub fn embeds_editors() -> bool {
    #[cfg(target_os = "linux")]
    return window().is_some();
    #[cfg(not(target_os = "linux"))]
    cfg!(editors_inside)
}

/// A dialog of the system's to pick files with. On Windows it belongs to the app's window: without one it
/// could go behind it, where mms would seem to hang.
pub fn file_dialog() -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    #[cfg(windows)]
    {
        use eframe::wgpu::rwh::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
        struct Owner(std::num::NonZeroIsize);
        impl HasWindowHandle for Owner {
            fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
                // SAFETY: the app's window is there until mms ends.
                Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(self.0))) })
            }
        }
        impl HasDisplayHandle for Owner {
            fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
                Ok(DisplayHandle::windows())
            }
        }
        if let Some(window) = window().and_then(std::num::NonZeroIsize::new) {
            return dialog.set_parent(&Owner(window));
        }
    }
    dialog
}

pub const FD_READ: u32 = 1;
pub const FD_WRITE: u32 = 2;
pub const FD_ERROR: u32 = 4;

#[cfg(unix)]
pub fn ready_fds(fds: &[(i32, u32)]) -> Vec<(i32, u32)> {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|&(fd, flags)| libc::pollfd {
            fd,
            events: (if flags & FD_READ != 0 { libc::POLLIN } else { 0 }) | (if flags & FD_WRITE != 0 { libc::POLLOUT } else { 0 }),
            revents: 0,
        })
        .collect();
    if unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, 0) } <= 0 {
        return Vec::new();
    }
    polls
        .iter()
        .filter(|p| p.revents != 0)
        .map(|p| {
            let mut flags = 0;
            if p.revents & libc::POLLIN != 0 {
                flags |= FD_READ;
            }
            if p.revents & libc::POLLOUT != 0 {
                flags |= FD_WRITE;
            }
            if p.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
                flags |= FD_ERROR;
            }
            (p.fd, flags)
        })
        .collect()
}

#[cfg(not(unix))]
pub fn ready_fds(_fds: &[(i32, u32)]) -> Vec<(i32, u32)> {
    Vec::new()
}

pub fn lower_thread_priority() {
    #[cfg(unix)]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Has the thread that calls it give way to what plays and draws: for work that can take its time.
pub fn background_thread() {
    // There lowering its priority would lower that of all of mms.
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(not(target_os = "macos"))]
    lower_thread_priority();
}

/// Shows a folder or file in the system's file manager.
pub fn open_path(path: &Path) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(path).spawn();
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn programs_are_found_without_homebrew_in_the_path() {
        let dirs = program_dirs(Some(Path::new("/Applications/mms.app/Contents/MacOS/mms")), OsStr::new("/usr/bin:/bin"));
        assert_eq!(dirs, ["/Applications/mms.app/Contents/MacOS", "/usr/bin", "/bin", "/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
}
