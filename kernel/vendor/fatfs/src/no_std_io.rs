// ============================================================
// no_std I/O shim
// ============================================================
//
// Upstream fatfs talks to `std::io` (or to the abandoned `core_io` crate in
// no_std builds). This module provides the small subset of that interface the
// filesystem actually uses, so the crate builds in a no_std kernel:
//
//   Read   read, read_exact
//   Write  write, write_all, flush
//   Seek   seek
//
// Errors carry only a kind: a kernel has no place to stash an error string,
// and fatfs only ever inspects the kind.

use core::fmt;

/// Result type used by every filesystem operation.
pub type Result<T> = core::result::Result<T, Error>;

/// Categories of I/O error. Only the variants fatfs produces are defined.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ErrorKind {
    NotFound,
    AlreadyExists,
    InvalidInput,
    UnexpectedEof,
    Other,
}

/// An I/O error.
#[derive(Copy, Clone, Eq, PartialEq)]
pub struct Error {
    kind: ErrorKind,
}

impl Error {
    /// Create a new error with the given kind. The message is accepted for
    /// source compatibility with std and discarded.
    pub fn new(kind: ErrorKind, _message: &str) -> Self {
        Self { kind }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Self { kind }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{:?}", self.kind)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{:?}", self.kind)
    }
}

/// Offset for [`Seek::seek`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SeekFrom {
    Start(u64),
    End(i64),
    Current(i64),
}

// ============================================================
// Traits
// ============================================================

pub trait Read {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize>;

    /// Fill the whole buffer, failing with `UnexpectedEof` if the source
    /// ends first.
    fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.read(buf) {
                Ok(0) => {
                    return Err(Error::new(
                        ErrorKind::UnexpectedEof,
                        "failed to fill whole buffer",
                    ));
                }

                Ok(read) => buf = &mut buf[read..],

                Err(error) => {
                    if error.kind() == ErrorKind::UnexpectedEof {
                        continue;
                    }

                    return Err(error);
                }
            }
        }

        Ok(())
    }
}

pub trait Write {
    fn write(&mut self, buf: &[u8]) -> Result<usize>;

    fn flush(&mut self) -> Result<()>;

    fn write_all(&mut self, mut buf: &[u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.write(buf) {
                Ok(0) => {
                    return Err(Error::new(
                        ErrorKind::Other,
                        "failed to write whole buffer",
                    ));
                }

                Ok(written) => buf = &buf[written..],

                Err(error) => {
                    if error.kind() == ErrorKind::Other {
                        // Upstream (core_io) retries an interrupted write;
                        // this kernel never reports interruption.
                        return Err(error);
                    }

                    return Err(error);
                }
            }
        }

        Ok(())
    }
}

pub trait Seek {
    fn seek(&mut self, position: SeekFrom) -> Result<u64>;
}

// ============================================================
// Blanket implementations for &mut T
// ============================================================
//
// fatfs passes `&mut disk` to helpers that take any ReadWriteSeek. std
// provides these blanket impls; core does not, so they are repeated here.

impl<R: Read + ?Sized> Read for &mut R {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        (**self).read(buf)
    }
}

impl<W: Write + ?Sized> Write for &mut W {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        (**self).write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        (**self).flush()
    }
}

impl<S: Seek + ?Sized> Seek for &mut S {
    fn seek(&mut self, position: SeekFrom) -> Result<u64> {
        (**self).seek(position)
    }
}

// ============================================================
// In-memory cursor
// ============================================================

/// A byte slice with a position, enough for the directory-entry decoder.
pub struct Cursor<T> {
    inner: T,
    position: usize,
}

impl<T> Cursor<T> {
    pub fn new(inner: T) -> Self {
        Self {
            inner,
            position: 0,
        }
    }

    pub fn position(&self) -> u64 {
        self.position as u64
    }

    pub fn into_inner(self) -> T {
        self.inner
    }
}

impl<T: AsRef<[u8]>> Read for Cursor<T> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let data = self.inner.as_ref();

        if self.position >= data.len() {
            return Ok(0);
        }

        let count = buf.len().min(data.len() - self.position);

        buf[..count].copy_from_slice(&data[self.position..self.position + count]);

        self.position += count;

        Ok(count)
    }
}

impl<T: AsRef<[u8]>> Seek for Cursor<T> {
    fn seek(&mut self, position: SeekFrom) -> Result<u64> {
        let length = self.inner.as_ref().len() as i128;

        let resolved = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => length + offset as i128,
            SeekFrom::Current(offset) => self.position as i128 + offset as i128,
        };

        if resolved < 0 {
            return Err(Error::new(ErrorKind::InvalidInput, "negative seek"));
        }

        self.position = (resolved as usize).min(length as usize);

        Ok(self.position as u64)
    }
}

pub mod prelude {
    pub use super::{Cursor, Read, Seek, Write};
}
