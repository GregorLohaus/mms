//! Screens and windows on Windows. A window is had from Windows Graphics Capture, whether another is over it
//! or not, and cut to what its program draws, without the frame and title bar of the system's. A screen is
//! copied from the desktop, for which the system draws no border round it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ,
    HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumChildWindows, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetClientRect, GetCursorInfo, GetIconInfo, GetWindowLongW, GetWindowTextLengthW, GetWindowThreadProcessId,
    ICONINFO, IsIconic, IsWindow, IsWindowVisible, MONITORINFOF_PRIMARY, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, Interface, factory};

use super::Sources;
use crate::model::TrackInput;
use crate::processes;

/// How long the first picture of a window is waited for.
const FIRST: Duration = Duration::from_millis(500);

fn text(e: windows::core::Error) -> String {
    e.message()
}

/// Has this thread told of pixels as they are, whatever the system scales.
struct Unscaled(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);

impl Unscaled {
    fn new() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for Unscaled {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

/// Where each screen is on the desktop, the first screen first.
fn monitors() -> Vec<[i32; 4]> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<(bool, [i32; 4])>) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            let r = info.rcMonitor;
            out.push((info.dwFlags & MONITORINFOF_PRIMARY != 0, [r.left, r.top, r.right - r.left, r.bottom - r.top]));
        }
        true.into()
    }
    let mut found: Vec<(bool, [i32; 4])> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut found as isize));
    }
    found.sort_by_key(|(primary, r)| (!primary, r[0], r[1]));
    found.into_iter().map(|(_, r)| r).filter(|r| r[2] > 0 && r[3] > 0).collect()
}

/// What all the screens are in.
fn around(screens: &[[i32; 4]]) -> Option<[i32; 4]> {
    let left = screens.iter().map(|r| r[0]).min()?;
    let top = screens.iter().map(|r| r[1]).min()?;
    let right = screens.iter().map(|r| r[0] + r[2]).max()?;
    let bottom = screens.iter().map(|r| r[1] + r[3]).max()?;
    Some([left, top, right - left, bottom - top])
}

unsafe extern "system" fn gather(window: HWND, out: LPARAM) -> BOOL {
    unsafe { &mut *(out.0 as *mut Vec<HWND>) }.push(window);
    true.into()
}

fn pid_of(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// Whether it is a window as one sees it: shown (or minimized), named, one that can be gone to (Windows lets no other be captured), and not one of the desktop's own or
/// one the system hides, as those of the Store's apps that sleep.
fn stands(window: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(window).as_bool() || GetWindowTextLengthW(window) == 0 || GetWindowLongW(window, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        let mut class = [0u16; 64];
        let len = GetClassNameW(window, &mut class).max(0) as usize;
        cloaked == 0 && !matches!(String::from_utf16_lossy(&class[..len]).as_str(), "Progman" | "WorkerW")
    }
}

/// Whose a window is: its program's name and process. A Store app's is in one of the system's.
fn owner(window: HWND) -> Option<(String, u32)> {
    let pid = pid_of(window);
    let name = processes::name(pid)?;
    if !name.eq_ignore_ascii_case("ApplicationFrameHost") {
        return Some((name, pid));
    }
    let mut inside: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(window), Some(gather), LPARAM(&raw mut inside as isize));
    }
    let theirs = inside.into_iter().map(pid_of).find(|p| *p != pid && *p != 0)?;
    Some((processes::name(theirs)?, theirs))
}

/// The windows there are and whose, the one in front first.
fn windows() -> Vec<(HWND, String, u32)> {
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(gather), LPARAM(&raw mut all as isize));
    }
    all.into_iter().filter(|w| stands(*w)).filter_map(|w| owner(w).map(|(name, pid)| (w, name, pid))).collect()
}

pub fn sources() -> Result<Sources, String> {
    let _unscaled = Unscaled::new();
    let mut found: Vec<(String, Vec<u32>)> = Vec::new();
    for (_, name, pid) in windows() {
        match found.iter_mut().find(|(n, _)| *n == name) {
            Some((_, pids)) if pids.contains(&pid) => {}
            Some((_, pids)) => pids.push(pid),
            None => found.push((name, vec![pid])),
        }
    }
    // In an order that doesn't change as another window comes to the front.
    found.iter_mut().for_each(|(_, pids)| pids.sort_unstable());
    found.sort_by_key(|(name, _)| name.to_lowercase());
    Ok((monitors().len(), found))
}

fn find(class: &str) -> Option<HWND> {
    let theirs: Vec<HWND> = windows().into_iter().filter(|(_, name, _)| name == class).map(|(w, ..)| w).collect();
    let shows = |w: &&HWND| !unsafe { IsIconic(**w) }.as_bool();
    theirs.iter().find(shows).or(theirs.first()).copied()
}

/// Where in the picture there is of a window what its program draws is, left, top, right and bottom: all of
/// it where that can't be told.
fn drawn(window: HWND, [w, h]: [i32; 2]) -> [i32; 4] {
    let (mut frame, mut client, mut origin) = (RECT::default(), RECT::default(), POINT::default());
    let told = unsafe {
        DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut frame).cast(), size_of::<RECT>() as u32).is_ok() && GetClientRect(window, &mut client).is_ok() && ClientToScreen(window, &mut origin).as_bool()
    };
    if told { within([origin.x - frame.left, origin.y - frame.top, client.right, client.bottom], [w, h]) } else { [0, 0, w, h] }
}

fn within([x, y, cw, ch]: [i32; 4], [w, h]: [i32; 2]) -> [i32; 4] {
    let (left, top) = (x.clamp(0, w), y.clamp(0, h));
    let (right, bottom) = ((x + cw).clamp(left, w), (y + ch).clamp(top, h));
    if right - left < 2 || bottom - top < 2 { [0, 0, w, h] } else { [left, top, right, bottom] }
}

/// The desktop copied into memory of one's own.
struct Desktop {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    pixels: *mut u8,
    size: [i32; 2],
}

impl Desktop {
    fn new([w, h]: [i32; 2]) -> Result<Self, String> {
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
            let mut pixels = std::ptr::null_mut();
            match CreateDIBSection(Some(screen), &BITMAPINFO { bmiHeader: header, ..Default::default() }, DIB_RGB_COLORS, &mut pixels, None, 0) {
                Ok(bitmap) => {
                    let before = SelectObject(memory, bitmap.into());
                    Ok(Self { screen, memory, bitmap, before, pixels: pixels.cast(), size: [w, h] })
                }
                Err(e) => {
                    let _ = DeleteDC(memory);
                    ReleaseDC(None, screen);
                    Err(text(e))
                }
            }
        }
    }

    /// Puts what is on the desktop from `x`, `y` on into it: read off the graphics card where `cards` have
    /// it, or else asked of the system, which takes a turn of the screen or two for it.
    fn copy(&self, [x, y]: [i32; 2], cards: Option<&[Duplicate]>, out: &mut Vec<u8>) -> Result<(), String> {
        let [w, h] = self.size;
        unsafe {
            if let Some(cards) = cards {
                let _ = GdiFlush();
                let pixels = std::slice::from_raw_parts_mut(self.pixels, w as usize * h as usize * 4);
                cards.iter().try_for_each(|c| c.read([x, y], self.size, pixels)).map_err(text)?;
            } else {
                BitBlt(self.memory, 0, 0, w, h, Some(self.screen), x, y, SRCCOPY).map_err(|_| "The desktop can't be seen now".to_string())?;
            }
            self.point([x, y]);
            let _ = GdiFlush();
            out.clear();
            out.extend_from_slice(std::slice::from_raw_parts(self.pixels, w as usize * h as usize * 4));
        }
        Ok(())
    }

    /// Draws the pointer, which isn't on the desktop itself.
    unsafe fn point(&self, [x, y]: [i32; 2]) {
        let mut cursor = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        let mut icon = ICONINFO::default();
        unsafe {
            if GetCursorInfo(&mut cursor).is_err() || cursor.flags != CURSOR_SHOWING || GetIconInfo(cursor.hCursor.into(), &mut icon).is_err() {
                return;
            }
            let at = [cursor.ptScreenPos.x - icon.xHotspot as i32 - x, cursor.ptScreenPos.y - icon.yHotspot as i32 - y];
            let _ = DrawIconEx(self.memory, at[0], at[1], cursor.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
            for bitmap in [icon.hbmMask, icon.hbmColor] {
                let _ = DeleteObject(bitmap.into());
            }
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memory, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.memory);
            ReleaseDC(None, self.screen);
        }
    }
}

/// A screen as the graphics card has it, copied to be read whenever it changed.
struct Duplicate {
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    copy: ID3D11Texture2D,
    /// Where it is on the desktop.
    at: [i32; 4],
    /// Whether there has been a picture yet.
    seen: bool,
}

impl Duplicate {
    /// The screen at `at`; none where its card can't give it, or it is turned round.
    fn new(at: [i32; 4]) -> Option<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let adapters = (0..).map_while(|k| factory.EnumAdapters1(k).ok());
            let (adapter, output): (IDXGIAdapter1, IDXGIOutput1) = adapters.flat_map(|a| (0..).map_while(move |k| Some((a.clone(), a.EnumOutputs(k).ok()?)))).find_map(|(adapter, output)| {
                let r = output.GetDesc().ok()?.DesktopCoordinates;
                (at == [r.left, r.top, r.right - r.left, r.bottom - r.top]).then_some((adapter, output.cast().ok()?))
            })?;
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).ok()?;
            let (device, context): (ID3D11Device, ID3D11DeviceContext) = device.zip(context)?;
            let duplication = output.DuplicateOutput(&device).ok()?;
            let mode = duplication.GetDesc().ModeDesc;
            if [mode.Width, mode.Height] != [at[2] as u32, at[3] as u32] || duplication.GetDesc().Rotation.0 > 1 {
                return None;
            }
            let copy = readable(&device, [mode.Width, mode.Height]).ok()??;
            let mut screen = Self { context, duplication, copy, at, seen: false };
            screen.look(FIRST).ok()?;
            Some(screen).filter(|s| s.seen)
        }
    }

    /// Takes the picture there is now if it changed, waiting for the first as long as `wait`.
    fn look(&mut self, wait: Duration) -> windows::core::Result<()> {
        unsafe {
            let (mut info, mut there) = (Default::default(), None);
            match self.duplication.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut there) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(()),
                asked => asked?,
            }
            // Only the pointer moved where nothing was put on the screen since.
            if let Some(there) = there.filter(|_| !self.seen || info.LastPresentTime != 0) {
                self.context.CopyResource(&self.copy, &there.cast::<ID3D11Texture2D>()?);
                self.seen = true;
            }
            self.duplication.ReleaseFrame()
        }
    }

    /// Puts it where it is in `out`, `w` by `h` pixels of the desktop from `x`, `y` on.
    fn read(&self, [x, y]: [i32; 2], [w, h]: [i32; 2], out: &mut [u8]) -> windows::core::Result<()> {
        let [left, top, wide, high] = [self.at[0] - x, self.at[1] - y, self.at[2], self.at[3]];
        if left < 0 || top < 0 || left + wide > w || top + high > h {
            return Ok(());
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.Map(&self.copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for row in 0..high as usize {
                let from = std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize), wide as usize * 4);
                let to = ((top as usize + row) * w as usize + left as usize) * 4;
                out[to..to + from.len()].copy_from_slice(from);
            }
            self.context.Unmap(&self.copy, 0);
        }
        Ok(())
    }
}

/// A picture of this size to copy to and read.
fn readable(device: &ID3D11Device, [w, h]: [u32; 2]) -> windows::core::Result<Option<ID3D11Texture2D>> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    let mut made = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut made))? };
    Ok(made)
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    shared: IDirect3DDevice,
}

impl Gpu {
    fn new() -> Result<Self, String> {
        let (mut device, mut context) = (None, None);
        let mut make = |kind| unsafe { D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)) };
        make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| make(D3D_DRIVER_TYPE_WARP)).map_err(text)?;
        let (device, context): (ID3D11Device, ID3D11DeviceContext) = device.zip(context).ok_or("There is no Direct3D 11")?;
        let shared = device.cast::<IDXGIDevice>().and_then(|d| unsafe { CreateDirect3D11DeviceFromDXGIDevice(&d) }).and_then(|d| d.cast()).map_err(text)?;
        Ok(Self { device, context, shared })
    }
}

/// How many pictures of a window there is room for: the newest, the one being read, and one to come.
const PICTURES: i32 = 3;

/// A window that is captured, and the last picture there was of it: there is a new one only when it changed.
struct Seen {
    window: HWND,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    pool_size: SizeInt32,
    /// The newest picture that has come, taken as it comes: left in the pool the first few would fill it,
    /// and Windows leaves out those after them, the last before the window stands still too.
    newest: Arc<Mutex<Option<Direct3D11CaptureFrame>>>,
    last: Option<(ID3D11Texture2D, [u32; 2])>,
}

impl Seen {
    fn new(window: HWND, gpu: &Gpu) -> windows::core::Result<Self> {
        let item: GraphicsCaptureItem = unsafe { factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(window)? };
        let size = item.Size()?;
        // Room for it as large as it can be made: made anew once it is larger, there would be no picture of
        // it before it changes again.
        let [_, _, w, h] = around(&monitors()).unwrap_or_default();
        let pool_size = SizeInt32 { Width: size.Width.max(w).max(1), Height: size.Height.max(h).max(1) };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.shared, DirectXPixelFormat::B8G8R8A8UIntNormalized, PICTURES, pool_size)?;
        let newest = Arc::<Mutex<Option<Direct3D11CaptureFrame>>>::default();
        let into = newest.clone();
        pool.FrameArrived(&TypedEventHandler::new(move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
            let frame = pool.ok()?.TryGetNextFrame()?;
            match into.lock().map(|mut newest| newest.replace(frame)) {
                Ok(Some(old)) => old.Close(),
                _ => Ok(()),
            }
        }))?;
        let session = pool.CreateCaptureSession(&item)?;
        // Where it can be left out, from Windows 11 on, there is no border round what is recorded.
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Self { window, item, pool, session, pool_size, newest, last: None })
    }

    /// The newest picture since it was last asked for.
    fn next(&self) -> Option<Direct3D11CaptureFrame> {
        self.newest.lock().ok()?.take()
    }

    fn take(&mut self, frame: &Direct3D11CaptureFrame, gpu: &Gpu) -> windows::core::Result<()> {
        let size = frame.ContentSize()?;
        let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
        let mut has = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut has) };
        let [left, top, right, bottom] = drawn(self.window, [size.Width.min(has.Width as i32), size.Height.min(has.Height as i32)]).map(|v| v as u32);
        let wanted = [right - left, bottom - top];
        if wanted[0] > 0 && wanted[1] > 0 {
            if self.last.as_ref().is_none_or(|(_, size)| *size != wanted) {
                self.last = readable(&gpu.device, wanted)?.map(|t| (t, wanted));
            }
            if let Some((into, _)) = &self.last {
                let part = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
                unsafe { gpu.context.CopySubresourceRegion(into, 0, 0, 0, 0, &texture, 0, Some(&part)) };
            }
        }
        if size.Width > self.pool_size.Width || size.Height > self.pool_size.Height {
            self.pool_size = SizeInt32 { Width: size.Width.max(self.pool_size.Width), Height: size.Height.max(self.pool_size.Height) };
            self.pool.Recreate(&gpu.shared, DirectXPixelFormat::B8G8R8A8UIntNormalized, PICTURES, self.pool_size)?;
        }
        Ok(())
    }

    fn read(&self, gpu: &Gpu, out: &mut Vec<u8>) -> windows::core::Result<Option<[usize; 2]>> {
        let Some((texture, size)) = &self.last else { return Ok(None) };
        let [w, h] = size.map(|v| v as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        out.clear();
        unsafe {
            gpu.context.Map(texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for y in 0..h {
                out.extend_from_slice(std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize), w * 4));
            }
            gpu.context.Unmap(texture, 0);
        }
        Ok(Some([w, h]))
    }
}

impl Drop for Seen {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        let _ = &self.item;
    }
}

/// How long the screens are asked of the system before the graphics card is asked again, after it wouldn't
/// give them or they changed.
const AGAIN: Duration = Duration::from_secs(2);

pub struct Grabber {
    input: TrackInput,
    desktop: Option<Desktop>,
    /// The screens it takes as the graphics card has them, and when that was last asked for.
    cards: Option<Vec<Duplicate>>,
    asked: Option<Instant>,
    seen: Option<Seen>,
    gpu: Option<Gpu>,
    looked: Option<Instant>,
    _unscaled: Unscaled,
}

impl Grabber {
    pub fn new(input: TrackInput) -> Result<Self, String> {
        let _unscaled = Unscaled::new();
        let gpu = match input {
            TrackInput::Window(_) => {
                // Said to be there already where it is, which is as well.
                let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
                if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
                    return Err("Windows are recorded from Windows 10 version 1903 on".into());
                }
                Some(Gpu::new()?)
            }
            _ => None,
        };
        Ok(Self { input, desktop: None, cards: None, asked: None, seen: None, gpu, looked: None, _unscaled })
    }

    pub fn grab(&mut self, out: &mut Vec<u8>) -> Result<[usize; 2], String> {
        match self.input {
            TrackInput::Screens => self.screen(&monitors(), out),
            TrackInput::Screen(k) => self.screen(&[*monitors().get(k as usize).ok_or_else(|| format!("There is no screen {}", u16::from(k) + 1))?], out),
            TrackInput::Window(class) => self.window(class.name(), out),
            _ => Err("Not a screen or a window".into()),
        }
    }

    fn screen(&mut self, screens: &[[i32; 4]], out: &mut Vec<u8>) -> Result<[usize; 2], String> {
        let [x, y, w, h] = around(screens).ok_or("There is no screen")?;
        if self.desktop.as_ref().is_none_or(|d| d.size != [w, h]) {
            self.desktop = Some(Desktop::new([w, h])?);
        }
        let Some(desktop) = &self.desktop else { return Err("There is no screen".into()) };
        // A screen that changed, or a card that has them no more (a game took it, someone locked the
        // computer), is asked for anew in a while.
        let same = |cards: &Vec<Duplicate>| cards.iter().map(|c| c.at).eq(screens.iter().copied());
        if !self.cards.as_mut().is_some_and(|cards| same(cards) && cards.iter_mut().all(|c| c.look(Duration::ZERO).is_ok())) {
            self.cards = None;
            if self.asked.is_none_or(|at| at.elapsed() >= AGAIN) {
                self.asked = Some(Instant::now());
                self.cards = screens.iter().map(|at| Duplicate::new(*at)).collect();
            }
        }
        if let Err(e) = desktop.copy([x, y], self.cards.as_deref(), out) {
            (self.desktop, self.cards) = (None, None);
            return Err(e);
        }
        Ok([w as usize, h as usize])
    }

    fn window(&mut self, class: &str, out: &mut Vec<u8>) -> Result<[usize; 2], String> {
        let Some(gpu) = &self.gpu else { return Err("There is no Direct3D 11".into()) };
        if self.seen.as_ref().is_some_and(|s| !unsafe { IsWindow(Some(s.window)) }.as_bool()) {
            self.seen = None;
            return Err(format!("The window of {class} has closed"));
        }
        if self.seen.is_none() {
            if self.looked.is_some_and(|at| at.elapsed() < FIRST) {
                return Err(format!("No window of {class} is open"));
            }
            self.looked = Some(Instant::now());
            let window = find(class).ok_or_else(|| format!("No window of {class} is open"))?;
            self.seen = Some(Seen::new(window, gpu).map_err(text)?);
        }
        let Some(seen) = &mut self.seen else { return Err(format!("No window of {class} is open")) };
        let asked = Instant::now();
        let mut frame = seen.next();
        while frame.is_none() && seen.last.is_none() && asked.elapsed() < FIRST {
            std::thread::sleep(Duration::from_millis(5));
            frame = seen.next();
        }
        let read = match frame {
            Some(frame) => {
                let taken = seen.take(&frame, gpu);
                let _ = frame.Close();
                taken
            }
            None => Ok(()),
        }
        .and_then(|()| seen.read(gpu, out));
        match read {
            Ok(Some(size)) => Ok(size),
            Ok(None) if unsafe { IsIconic(seen.window) }.as_bool() => Err(format!("The window of {class} is minimized")),
            Ok(None) => Err("There is nothing to see of it".into()),
            Err(e) => {
                // The graphics card was taken away, as when its driver is updated.
                self.seen = None;
                self.gpu = Gpu::new().ok().or(self.gpu.take());
                Err(text(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_cut_to_what_its_program_draws_and_screens_are_put_together() {
        assert_eq!(within([1, 31, 800, 600], [802, 632]), [1, 31, 801, 631]);
        assert_eq!(within([1, 31, 800, 600], [500, 400]), [1, 31, 500, 400], "smaller than it was a moment ago");
        assert_eq!(within([0, 0, 0, 0], [500, 400]), [0, 0, 500, 400], "minimized");
        assert_eq!(within([600, 0, 10, 10], [500, 400]), [0, 0, 500, 400]);
        assert_eq!(around(&[[0, 0, 1920, 1080], [-1280, 100, 1280, 1024]]), Some([-1280, 0, 3200, 1124]));
        assert_eq!(around(&[]), None);
    }

    /// Shows two windows for a moment: `cargo test windows_and_screens_are_recorded -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn windows_and_screens_are_recorded() {
        use windows::Win32::Foundation::{COLORREF, LRESULT, WPARAM};
        use windows::Win32::Graphics::Gdi::CreateSolidBrush;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, ShowWindow, WNDCLASSW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;
        unsafe extern "system" fn proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        fn pump(time: Duration) {
            let began = Instant::now();
            while began.elapsed() < time {
                let mut message = MSG::default();
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&message) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let _unscaled = Unscaled::new();
        let open = |class, title, colour: u32, over| unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: class, hbrBackground: CreateSolidBrush(COLORREF(colour)), ..Default::default() });
            let style = if over { WS_EX_TOPMOST | WS_EX_TOOLWINDOW } else { WS_EX_TOPMOST };
            let window = CreateWindowExW(style, class, title, WS_OVERLAPPEDWINDOW, 60, 60, 420, 320, None, None, None, None).unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            window
        };
        let window = open(w!("mms test under"), w!("mms test"), 0x0010_40c0, false);
        pump(Duration::from_millis(400));
        let over = open(w!("mms test over"), w!("mms over"), 0x0000_ff00, true);
        pump(Duration::from_millis(400));
        let name = processes::name(std::process::id()).unwrap();
        let (screens, found) = sources().unwrap();
        println!("{screens} screens, windows of {:?}", found.iter().map(|(n, p)| (n, p.len())).collect::<Vec<_>>());
        assert!(found.iter().any(|(n, pids)| *n == name && pids.contains(&std::process::id())));
        let input = TrackInput::from_key(&format!("window:{name}")).unwrap();
        let grabbing = std::thread::spawn(move || {
            let mut grabber = Grabber::new(input).unwrap();
            let mut out = Vec::new();
            let began = Instant::now();
            let size = grabber.grab(&mut out).unwrap();
            println!("window {size:?}, the first after {:?}", began.elapsed());
            let first = out.clone();
            std::thread::sleep(Duration::from_millis(900));
            let again = grabber.grab(&mut out).unwrap();
            (size, first, again)
        });
        pump(Duration::from_millis(700));
        unsafe { SetWindowPos(window, None, 0, 0, 520, 400, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap() };
        while !grabbing.is_finished() {
            pump(Duration::from_millis(20));
        }
        let ([w, h], out, again) = grabbing.join().unwrap();
        for (x, y) in [(3, 3), (w / 2, h / 2), (w - 4, h - 4)] {
            let i = (y * w + x) * 4;
            assert_eq!(&out[i..i + 3], &[0x10, 0x40, 0xc0], "at {x} {y} of {w} x {h}, with another window over it and without its frame");
        }
        assert_eq!(again, [w + 100, h + 80], "once it is larger");
        for input in [TrackInput::Screen(0), TrackInput::Screens] {
            let mut grabber = Grabber::new(input).unwrap();
            let mut out = Vec::new();
            let began = Instant::now();
            let mut size = [0; 2];
            for _ in 0..30 {
                size = grabber.grab(&mut out).unwrap();
            }
            println!("{input:?} {size:?}: {:?} a picture", began.elapsed() / 30);
            assert_eq!(out.len(), size[0] * size[1] * 4);
            let i = ((60 + 200) * size[0] + 60 + 200) * 4;
            if input == TrackInput::Screen(0) {
                assert_eq!(&out[i..i + 3], &[0x00, 0xff, 0x00], "the window that is over the other");
            }
        }
        unsafe {
            let _ = DestroyWindow(over);
            let _ = DestroyWindow(window);
        }
    }
}
