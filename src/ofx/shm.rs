use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Segment {
    name: String,
    ptr: *mut u8,
    len: usize,
    owner: bool,
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

unsafe impl Send for Segment {}

fn unique_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    if cfg!(windows) { format!("Local\\mms-{}-{n}", std::process::id()) } else { format!("/mms-{}-{n}", std::process::id()) }
}

/// Opens shared memory called `name`. The sandbox has none for apps outside a group of them, so there it
/// is a file in the temporary folder, which the processes of mms share.
#[cfg(unix)]
fn open_shared(name: &std::ffi::CStr, flags: libc::c_int) -> libc::c_int {
    match sandboxed(name) {
        Some(file) => unsafe { libc::open(file.as_ptr(), flags | libc::O_CLOEXEC, 0o600 as libc::c_uint) },
        None => unsafe { libc::shm_open(name.as_ptr(), flags, 0o600 as libc::c_uint) },
    }
}

#[cfg(unix)]
fn unlink_shared(name: &std::ffi::CStr) {
    match sandboxed(name) {
        Some(file) => unsafe { libc::unlink(file.as_ptr()) },
        None => unsafe { libc::shm_unlink(name.as_ptr()) },
    };
}

/// The file that stands for shared memory called `name` in the sandbox; none outside it.
#[cfg(unix)]
fn sandboxed(name: &std::ffi::CStr) -> Option<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::path::Path::new(std::ffi::OsStr::from_bytes(name.to_bytes())).file_name()?;
    crate::sandbox::active().then(|| std::ffi::CString::new(std::env::temp_dir().join(name).as_os_str().as_bytes()).ok())?
}

impl Segment {
    pub fn create(len: usize) -> io::Result<Self> {
        Self::map(unique_name(), len.max(1), true)
    }

    pub fn open(name: &str, len: usize) -> io::Result<Self> {
        Self::map(name.to_string(), len.max(1), false)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    #[cfg(unix)]
    fn map(name: String, len: usize, owner: bool) -> io::Result<Self> {
        let cname = std::ffi::CString::new(name.as_str()).map_err(io::Error::other)?;
        unsafe {
            let flags = if owner { libc::O_CREAT | libc::O_EXCL | libc::O_RDWR } else { libc::O_RDWR };
            let fd = open_shared(&cname, flags);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            if owner && libc::ftruncate(fd, len as libc::off_t) != 0 {
                let error = io::Error::last_os_error();
                libc::close(fd);
                unlink_shared(&cname);
                return Err(error);
            }
            let ptr = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0);
            libc::close(fd);
            if ptr == libc::MAP_FAILED {
                let error = io::Error::last_os_error();
                if owner {
                    unlink_shared(&cname);
                }
                return Err(error);
            }
            Ok(Self { name, ptr: ptr as *mut u8, len, owner })
        }
    }

    #[cfg(windows)]
    fn map(name: String, len: usize, owner: bool) -> io::Result<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, OpenFileMappingW, PAGE_READWRITE};
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let handle = if owner {
                CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, (len as u64 >> 32) as u32, len as u32, wide.as_ptr())
            } else {
                OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, wide.as_ptr())
            };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len);
            if view.Value.is_null() {
                let error = io::Error::last_os_error();
                windows_sys::Win32::Foundation::CloseHandle(handle);
                return Err(error);
            }
            Ok(Self { name, ptr: view.Value as *mut u8, len, owner, handle })
        }
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.len);
            if self.owner
                && let Ok(name) = std::ffi::CString::new(self.name.as_str())
            {
                unlink_shared(&name);
            }
        }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.ptr as *mut core::ffi::c_void });
            windows_sys::Win32::Foundation::CloseHandle(self.handle);
            let _ = self.owner;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_mappings_share_their_bytes() {
        let mut a = Segment::create(4096).unwrap();
        a.bytes_mut()[..5].copy_from_slice(b"hello");
        let mut b = Segment::open(a.name(), 4096).unwrap();
        assert_eq!(&b.bytes()[..5], b"hello");
        b.bytes_mut()[4095] = 7;
        assert_eq!(a.bytes()[4095], 7);
        assert_eq!(a.len(), 4096);
    }
}
