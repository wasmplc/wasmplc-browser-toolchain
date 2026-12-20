//! libloading's API, for a target without dynamic libraries: opening one
//! always fails. rustc uses it for proc-macro and Enzyme/offload dylibs,
//! none of which exist for rustc as one WebAssembly program.
use std::ffi::OsStr;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    DlOpenUnknown,
    DlSymUnknown,
    LoadLibraryExW { source: std::io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("dynamic libraries are not supported on this target")
    }
}

impl std::error::Error for Error {}

pub struct Library(());

impl Library {
    pub unsafe fn new<P: AsRef<OsStr>>(_filename: P) -> Result<Library, Error> {
        Err(Error::DlOpenUnknown)
    }
    pub unsafe fn get<T>(&self, _symbol: &[u8]) -> Result<Symbol<'_, T>, Error> {
        Err(Error::DlSymUnknown)
    }
}

pub struct Symbol<'lib, T> {
    inner: os::unix::Symbol<T>,
    pd: PhantomData<&'lib T>,
}

impl<'lib, T> Symbol<'lib, T> {
    pub unsafe fn into_raw(self) -> os::unix::Symbol<T> {
        self.inner
    }
    pub fn try_as_raw_ptr(self) -> Option<*mut std::ffi::c_void> {
        match self.inner.never {}
    }
}

impl<T> Deref for Symbol<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.inner
    }
}

pub mod os {
    pub mod unix {
        use std::marker::PhantomData;
        use std::ops::Deref;

        pub struct Symbol<T> {
            pub(crate) never: std::convert::Infallible,
            pub(crate) pd: PhantomData<T>,
        }

        impl<T> Deref for Symbol<T> {
            type Target = T;
            fn deref(&self) -> &T {
                match self.never {}
            }
        }
    }
}
