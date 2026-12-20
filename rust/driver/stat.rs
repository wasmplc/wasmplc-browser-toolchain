//! File modes for WASI, which has none: wasi-libc's stat family reports only
//! a file's type, so the standard library sees every file as read-only and
//! rustc refuses to write over its own outputs ("is not writeable"). Linked
//! in place of those functions (rust/build.sh: --wrap), these add the modes a
//! file system with permissions would give: read and write for everyone,
//! and search on directories.
use std::ffi::{c_char, c_int};

use libc::stat;

fn with_modes(ret: c_int, buf: *mut stat) -> c_int {
    if ret == 0 {
        // SAFETY: on success the real function filled *buf.
        let st = unsafe { &mut *buf };
        st.st_mode |= if st.st_mode & libc::S_IFMT == libc::S_IFDIR { 0o777 } else { 0o666 };
    }
    ret
}

unsafe extern "C" {
    fn __real_stat(path: *const c_char, buf: *mut stat) -> c_int;
    fn __real_lstat(path: *const c_char, buf: *mut stat) -> c_int;
    fn __real_fstat(fd: c_int, buf: *mut stat) -> c_int;
    fn __real_fstatat(dirfd: c_int, path: *const c_char, buf: *mut stat, flags: c_int) -> c_int;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_stat(path: *const c_char, buf: *mut stat) -> c_int {
    with_modes(unsafe { __real_stat(path, buf) }, buf)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_lstat(path: *const c_char, buf: *mut stat) -> c_int {
    with_modes(unsafe { __real_lstat(path, buf) }, buf)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_fstat(fd: c_int, buf: *mut stat) -> c_int {
    with_modes(unsafe { __real_fstat(fd, buf) }, buf)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_fstatat(dirfd: c_int, path: *const c_char, buf: *mut stat, flags: c_int) -> c_int {
    with_modes(unsafe { __real_fstatat(dirfd, path, buf, flags) }, buf)
}
