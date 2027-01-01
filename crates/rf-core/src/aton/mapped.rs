//! Zero-dependency memory-mapped read-only file backing for ATON v2 segments.
//!
//! Uses Win32 `CreateFileMappingW` + `MapViewOfFile` on Windows so opening a
//! 1M-doc segment takes ~1 ms and faults only the pages touched by queries.
//! Falls back cleanly to `std::fs::read` on non-Windows targets (or if mapping fails).

use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

pub enum MappedBytes {
    Owned(Arc<[u8]>),
    #[cfg(windows)]
    WinMmap(WinMap),
}

impl Deref for MappedBytes {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            Self::Owned(b) => b,
            #[cfg(windows)]
            Self::WinMmap(m) => m.as_slice(),
        }
    }
}

impl MappedBytes {
    pub fn from_vec(v: Vec<u8>) -> Self {
        Self::Owned(Arc::from(v))
    }

    pub fn open(path: &Path) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            if let Ok(m) = WinMap::open(path) {
                return Ok(Self::WinMmap(m));
            }
        }
        Ok(Self::Owned(Arc::from(std::fs::read(path)?)))
    }

    #[allow(dead_code)]
    pub fn is_mapped(&self) -> bool {
        #[cfg(windows)]
        {
            return matches!(self, Self::WinMmap(_));
        }
        #[cfg(not(windows))]
        false
    }
}

#[cfg(windows)]
pub struct WinMap {
    ptr: *const u8,
    len: usize,
    mapping: isize,
    file: isize,
}

#[cfg(windows)]
unsafe impl Send for WinMap {}
#[cfg(windows)]
unsafe impl Sync for WinMap {}

#[cfg(windows)]
impl WinMap {
    fn open(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::ffi::OsStrExt;
        const GENERIC_READ: u32 = 0x8000_0000;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_DELETE: u32 = 0x0000_0004;
        const OPEN_EXISTING: u32 = 3;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        const PAGE_READONLY: u32 = 0x02;
        const FILE_MAP_READ: u32 = 0x0004;
        const INVALID_HANDLE: isize = -1;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateFileW(
                name: *const u16,
                access: u32,
                share: u32,
                sec: *const core::ffi::c_void,
                disp: u32,
                flags: u32,
                template: isize,
            ) -> isize;
            fn GetFileSizeEx(handle: isize, size: *mut i64) -> i32;
            fn CreateFileMappingW(
                file: isize,
                sec: *const core::ffi::c_void,
                protect: u32,
                max_high: u32,
                max_low: u32,
                name: *const u16,
            ) -> isize;
            fn MapViewOfFile(
                mapping: isize,
                access: u32,
                off_high: u32,
                off_low: u32,
                bytes: usize,
            ) -> *mut core::ffi::c_void;
            fn CloseHandle(handle: isize) -> i32;
        }

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let file = CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                0,
            );
            if file == INVALID_HANDLE || file == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut size_i64: i64 = 0;
            if GetFileSizeEx(file, &mut size_i64) == 0 || size_i64 <= 0 {
                let err = std::io::Error::last_os_error();
                let _ = CloseHandle(file);
                return Err(err);
            }
            let len = size_i64 as usize;
            let mapping = CreateFileMappingW(file, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
            if mapping == 0 {
                let err = std::io::Error::last_os_error();
                let _ = CloseHandle(file);
                return Err(err);
            }
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len);
            if view.is_null() {
                let err = std::io::Error::last_os_error();
                let _ = CloseHandle(mapping);
                let _ = CloseHandle(file);
                return Err(err);
            }
            Ok(Self {
                ptr: view as *const u8,
                len,
                mapping,
                file,
            })
        }
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

#[cfg(windows)]
impl Drop for WinMap {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn UnmapViewOfFile(addr: *const core::ffi::c_void) -> i32;
            fn CloseHandle(handle: isize) -> i32;
        }
        unsafe {
            let _ = UnmapViewOfFile(self.ptr as *const core::ffi::c_void);
            let _ = CloseHandle(self.mapping);
            let _ = CloseHandle(self.file);
        }
    }
}
