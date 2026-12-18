//! One writer, one reader. The parent's pipe grants a read lease until the
//! helper acknowledges the copy. Frame data never enters a filesystem file.
use std::{io, ptr::NonNull};
pub const CAPACITY: usize = 4096 * 2304 * 4;
pub struct Mapping {
    ptr: NonNull<u8>,
    writable: bool,
    #[cfg(unix)]
    unlink: Option<std::ffi::CString>,
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}
// The mapping has a stable address; all local accesses require exclusive ownership.
unsafe impl Send for Mapping {}
impl Mapping {
    pub fn write(&mut self, bytes: &[u8]) {
        assert!(self.writable && bytes.len() <= CAPACITY);
        // SAFETY: full-size writable mapping and a non-overlapping source.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.ptr.as_ptr(), bytes.len()) }
    }
    pub fn clear(&mut self, n: usize) {
        assert!(self.writable && n <= CAPACITY);
        unsafe { self.ptr.as_ptr().write_bytes(0, n) }
    }
    pub fn read(&mut self, bytes: &mut [u8]) {
        assert!(!self.writable && bytes.len() <= CAPACITY);
        unsafe { std::ptr::copy_nonoverlapping(self.ptr.as_ptr(), bytes.as_mut_ptr(), bytes.len()) }
    }
    pub fn seal(&mut self) {
        #[cfg(unix)]
        if let Some(name) = self.unlink.take() {
            unsafe {
                libc::shm_unlink(name.as_ptr());
            }
        }
    }
    pub fn open(key: &str, create: bool) -> io::Result<Self> {
        if key.len() != 24 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            let name = std::ffi::CString::new(format!("/ks{key}")).unwrap();
            let flags = if create {
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR
            } else {
                libc::O_RDONLY
            };
            // SAFETY: valid terminated name, unique ownership of a successful fd.
            let fd = unsafe { libc::shm_open(name.as_ptr(), flags, 0o600i32) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            let result = (|| {
                if create {
                    file.set_len(CAPACITY as u64)?;
                    #[cfg(target_os = "linux")]
                    {
                        // Do not risk SIGBUS on a full tmpfs.
                        let code =
                            unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, CAPACITY as _) };
                        if code != 0 {
                            return Err(io::Error::from_raw_os_error(code));
                        }
                    }
                } else if file.metadata()?.len() != CAPACITY as u64 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let prot = if create {
                    libc::PROT_READ | libc::PROT_WRITE
                } else {
                    libc::PROT_READ
                };
                let ptr = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        CAPACITY,
                        prot,
                        libc::MAP_SHARED,
                        file.as_raw_fd(),
                        0,
                    )
                };
                if ptr == libc::MAP_FAILED {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self {
                    ptr: NonNull::new(ptr.cast()).unwrap(),
                    writable: create,
                    unlink: create.then(|| name.clone()),
                })
            })();
            if create && result.is_err() {
                unsafe {
                    libc::shm_unlink(name.as_ptr());
                }
            }
            result
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::{Foundation::*, System::Memory::*};
            let name: Vec<u16> = format!("Local\\KiriSlint{key}\0").encode_utf16().collect();
            // SAFETY: pagefile-backed named section with a random per-child key.
            unsafe {
                let handle = if create {
                    CreateFileMappingW(
                        INVALID_HANDLE_VALUE,
                        std::ptr::null(),
                        PAGE_READWRITE,
                        0,
                        CAPACITY as u32,
                        name.as_ptr(),
                    )
                } else {
                    OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr())
                };
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                if create && GetLastError() == ERROR_ALREADY_EXISTS {
                    CloseHandle(handle);
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                let view = MapViewOfFile(
                    handle,
                    if create {
                        FILE_MAP_WRITE
                    } else {
                        FILE_MAP_READ
                    },
                    0,
                    0,
                    CAPACITY,
                );
                let Some(ptr) = NonNull::new(view.Value.cast()) else {
                    let err = io::Error::last_os_error();
                    CloseHandle(handle);
                    return Err(err);
                };
                Ok(Self {
                    ptr,
                    writable: create,
                    handle,
                })
            }
        }
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        self.seal();
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast(), CAPACITY);
        }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::{Foundation::CloseHandle, System::Memory::*};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr.as_ptr().cast(),
            });
            CloseHandle(self.handle);
        }
    }
}
