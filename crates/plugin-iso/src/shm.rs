//! The shared-memory region itself: a `memfd` mapped read/write in both
//! processes. The host creates it and passes the descriptor number to the
//! child in `WAVE_PLUGIN_SHM_FD` (`memfd_create` without `MFD_CLOEXEC`, so the
//! fd survives `exec`). Linux only — every other platform reports
//! `Unsupported` and `spawn_*` fails closed into in-process hosting.

use std::io;

/// A mapped `memfd`. Owns the mapping and the file descriptor's lifetime: both
/// sides may close their fd once mapped (Linux `mmap` keeps the region).
pub struct Region {
    ptr: *mut u8,
    len: usize,
    fd: i32,
}

// The pointed-at shared memory is the whole point of the type.
unsafe impl Send for Region {}
unsafe impl Sync for Region {}

#[cfg(target_os = "linux")]
impl Region {
    /// A fresh zeroed region of `len` bytes.
    pub fn create(len: usize) -> io::Result<Region> {
        // SAFETY: `memfd_create` takes a valid C string; 0 = no flags (notably
        // not MFD_CLOEXEC — the fd must survive `exec` into the worker).
        let fd = unsafe { libc::memfd_create(c"wave-plugin-iso".as_ptr(), 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh memfd; `len` is positive.
        if unsafe { libc::ftruncate(fd, len as i64) } != 0 {
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }
        Self::map(fd, len)
    }

    /// Map the fd a worker inherited (`WAVE_PLUGIN_SHM_FD`). Takes over `fd`.
    pub fn from_fd(fd: i32, len: usize) -> io::Result<Region> {
        Self::map(fd, len)
    }

    fn map(fd: i32, len: usize) -> io::Result<Region> {
        // SAFETY: mapping `len` bytes of the fd-shared memory; the region lives
        // until munmap in Drop.
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
        if ptr == libc::MAP_FAILED {
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }
        Ok(Region { ptr: ptr.cast(), len, fd })
    }
}

#[cfg(not(target_os = "linux"))]
impl Region {
    pub fn create(_len: usize) -> io::Result<Region> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "plugin process isolation is Linux-only in this build"))
    }

    pub fn from_fd(fd: i32, _len: usize) -> io::Result<Region> {
        if cfg!(unix) {
            // SAFETY: the caller handed us a real descriptor; close our copy.
            unsafe { libc::close(fd) };
        }
        Err(io::Error::new(io::ErrorKind::Unsupported, "plugin process isolation is Linux-only in this build"))
    }
}

impl Region {
    /// The fd to hand the child.
    pub fn fd(&self) -> i32 {
        self.fd
    }

    /// The region as the protocol struct. The caller must have initialised the
    /// header (the creator) or verified `MAGIC`/`VERSION` (the worker).
    ///
    /// # Safety
    /// The mapping is at least `size_of::<IsoShm>()` and stays for `self`'s
    /// lifetime; fields are only touched through the atomics and the seq-slot
    /// discipline the protocol sets.
    pub unsafe fn shm(&self) -> &crate::proto::IsoShm {
        // SAFETY: per the caller contract above.
        unsafe { &*(self.ptr as *const crate::proto::IsoShm) }
    }

    /// Writable view of the region.
    ///
    /// # Safety
    /// As for [`Region::shm`]; atomics and seq-ordered slots only.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn shm_mut(&self) -> &mut crate::proto::IsoShm {
        // SAFETY: per the caller contract above; the region is map-shared.
        unsafe { &mut *(self.ptr as *mut crate::proto::IsoShm) }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: `ptr`/`len` come from our own mmap; `fd` is ours.
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
            libc::close(self.fd);
        }
    }
}
