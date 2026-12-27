//! The errors of the readers and writers: std::io's with the `std` feature, so that a caller's `?` and `kind()`
//! work on them, else ones of the same shape.
#[cfg(feature = "std")]
pub use std::io::{Error, ErrorKind, Result};

#[cfg(not(feature = "std"))]
pub use own::{Error, ErrorKind, Result};

#[cfg(not(feature = "std"))]
mod own {
    use alloc::string::String;
    use core::fmt;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ErrorKind {
        /// What a format cannot hold.
        InvalidInput,
        /// Bytes that are not what the format says.
        InvalidData,
        /// A source that does not read.
        Other,
    }

    #[derive(Debug)]
    pub struct Error {
        kind: ErrorKind,
        why: String,
    }

    impl Error {
        pub fn new(kind: ErrorKind, why: String) -> Self {
            Error { kind, why }
        }

        pub fn kind(&self) -> ErrorKind {
            self.kind
        }
    }

    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.why)
        }
    }

    pub type Result<T> = core::result::Result<T, Error>;
}
