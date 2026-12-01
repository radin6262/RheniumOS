// ============================================================
// Filesystem
// ============================================================
//
// The kernel mounts a FAT volume that the bootloader loaded into memory
// next to the kernel. Everything the OS can read from "disk" lives there:
//
//     files/            (host)  --- build.rs ---> rusty-files.img
//                                              (FAT image, bootloader ramdisk)
//     kernel            <--- crate::fs --->  fatfs 0.3.6 (vendored)
//
// Using the bootloader ramdisk means the volume is available without a disk
// driver, and it travels inside the UEFI image that makeusb.ps1 writes to a
// USB stick. build.rs regenerates the image from the files/ directory on
// every build, so dropping a file in files/ makes it readable in the OS.
//
// The `fatfs` crate is vendored in kernel/vendor/fatfs: upstream's no_std
// mode needs the abandoned `core_io` crate, so the vendored copy carries a
// small Read/Write/Seek shim instead. See that crate's Cargo.toml.
//
// Mounting is read-only by policy: no syscall writes to the volume. The
// block device itself stays writable so fatfs can update its own metadata
// (accessed dates are disabled, so in practice nothing is written).

use alloc::string::String;
use core::fmt::Write as _;

use fatfs::no_std_io::{Error, ErrorKind, Read, Seek, SeekFrom, Result as IoResult, Write};
use fatfs::{FileSystem, FsOptions};
use spin::Mutex;

use crate::serial;

/// Sector size of the generated volume image (see build.rs).
const SECTOR_SIZE: usize = 512;

/// Longest path a caller may pass to [`read_file`].
pub const MAX_PATH_LENGTH: usize = 255;

// ============================================================
// Errors
// ============================================================

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FsError {
    /// No FAT volume was mounted at boot.
    NotMounted,
    /// The path does not name a file in the volume.
    NotFound,
    /// Reading the file failed.
    Io,
}

// ============================================================
// Block device
// ============================================================

/// A FAT volume image held in memory.
///
/// Wraps the bootloader ramdisk: a raw pointer and a length, so it can live in
/// a static `Mutex` without ever forming a `&mut` alias of the whole region.
struct RamDisk {
    base: *mut u8,
    len: usize,
    position: usize,
}

// The kernel is single threaded; the `Mutex` below serialises access.
unsafe impl Send for RamDisk {}

impl RamDisk {
    fn new(base: *mut u8, len: usize) -> Self {
        Self {
            base,
            len,
            position: 0,
        }
    }
}

impl Read for RamDisk {
    fn read(&mut self, buffer: &mut [u8]) -> IoResult<usize> {
        if self.position >= self.len {
            return Ok(0);
        }

        let count = buffer.len().min(self.len - self.position);

        unsafe {
            core::ptr::copy_nonoverlapping(
                self.base.add(self.position),
                buffer.as_mut_ptr(),
                count,
            );
        }

        self.position += count;

        Ok(count)
    }
}

impl Write for RamDisk {
    fn write(&mut self, buffer: &[u8]) -> IoResult<usize> {
        if self.position >= self.len {
            return Err(Error::new(
                ErrorKind::Other,
                "write past the end of the ramdisk",
            ));
        }

        let count = buffer.len().min(self.len - self.position);

        unsafe {
            core::ptr::copy_nonoverlapping(
                buffer.as_ptr(),
                self.base.add(self.position),
                count,
            );
        }

        self.position += count;

        Ok(count)
    }

    fn flush(&mut self) -> IoResult<()> {
        Ok(())
    }
}

impl Seek for RamDisk {
    fn seek(&mut self, position: SeekFrom) -> IoResult<u64> {
        let resolved = match position {
            SeekFrom::Start(offset) => offset as i128,

            SeekFrom::End(offset) => self.len as i128 + offset as i128,

            SeekFrom::Current(offset) => self.position as i128 + offset as i128,
        };

        if resolved < 0 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "seek before the start of the ramdisk",
            ));
        }

        self.position = resolved.min(self.len as i128) as usize;

        Ok(self.position as u64)
    }
}

// ============================================================
// Mounted volume
// ============================================================

/// The mounted volume.
///
/// `FileSystem` holds `FsOptions`, which carries an OEM code-page trait
/// object that is not `Sync`. The kernel is single threaded and the mutex
/// serialises access, so the wrapper only asserts `Send`.
struct Volume(FileSystem<RamDisk>);

unsafe impl Send for Volume {}

impl core::ops::Deref for Volume {
    type Target = FileSystem<RamDisk>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

static VOLUME: Mutex<Option<Volume>> = Mutex::new(None);

// ============================================================
// Initialization
// ============================================================

/// Mount the FAT volume the bootloader placed in memory.
///
/// `address` is the virtual address reported in `BootInfo::ramdisk_addr`;
/// `length` is its size. Returns whether a volume was mounted.
pub fn init(address: Option<u64>, length: u64) -> bool {
    let Some(address) = address else {
        serial::write_str("FS: no ramdisk image in the boot image\n");
        return false;
    };

    if address == 0 || length < SECTOR_SIZE as u64 {
        serial::write_str("FS: ramdisk is empty\n");
        return false;
    }

    let length = length as usize;

    let base = address as *mut u8;

    // The bootloader maps the ramdisk page-aligned, so a file that did not
    // start on a page boundary would begin some way into the first mapped
    // page. Find the boot sector instead of assuming offset zero.
    let Some(offset) = find_boot_sector(base, length) else {
        serial::write_str("FS: no FAT boot sector in the ramdisk\n");
        return false;
    };

    if offset != 0 {
        serial::write_str("FS: ramdisk data starts at offset ");
        serial::write_usize(offset);
        serial::write_str("\n");
    }

    let disk = RamDisk::new(
        unsafe { base.add(offset) },
        length - offset,
    );

    let options = FsOptions::new().update_accessed_date(false);

    let filesystem = match FileSystem::new(disk, options) {
        Ok(filesystem) => filesystem,
        Err(error) => {
            serial::write_str("FS: mount failed: ");
            serial::write_str(&alloc::format!("{:?}", error));
            serial::write_str("\n");
            return false;
        }
    };

    let fat_type = match filesystem.fat_type() {
        fatfs::FatType::Fat12 => "FAT12",
        fatfs::FatType::Fat16 => "FAT16",
        fatfs::FatType::Fat32 => "FAT32",
    };

    serial::write_str("FS: mounted ");
    serial::write_str(fat_type);
    serial::write_str(" volume at ");
    serial::write_hex(address);
    serial::write_str(" bytes=");
    serial::write_usize(length);
    serial::write_str("\n");

    // Log the root directory so the boot log shows what the image carries and
    // the desktop test can assert on it.
    {
        let root = filesystem.root_dir();

        let mut count = 0usize;

        for entry in root.iter() {
            let Ok(entry) = entry else {
                continue;
            };

            serial::write_str("FS: file ");
            serial::write_str(&entry.file_name());
            serial::write_str(" size=");
            serial::write_usize(entry.len() as usize);

            if entry.is_dir() {
                serial::write_str(" (directory)");
            }

            serial::write_str("\n");

            count += 1;
        }

        serial::write_str("FS: root entries=");
        serial::write_usize(count);
        serial::write_str("\n");
    }

    *VOLUME.lock() = Some(Volume(filesystem));

    true
}

/// True once a volume is mounted.
pub fn mounted() -> bool {
    VOLUME.lock().is_some()
}

// ============================================================
// Directory listing
// ============================================================

/// Write `name<TAB>size<LF>` for every entry in the volume's root directory.
///
/// The listing is truncated on a line boundary if it does not fit. Returns the
/// number of bytes written.
pub fn list(buffer: &mut [u8]) -> Result<usize, FsError> {
    list_dir("", buffer)
}

/// Write `name<TAB>size<LF>` for every entry in `path`.
///
/// `path` is relative to the volume root and may be empty (or `/`) for the
/// root directory itself. Directory names end with `/`, so callers can tell
/// them apart from files. The listing is truncated on a line boundary if it
/// does not fit; returns the number of bytes written.
pub fn list_dir(path: &str, buffer: &mut [u8]) -> Result<usize, FsError> {
    let guard = VOLUME.lock();

    let Some(filesystem) = guard.as_ref() else {
        return Err(FsError::NotMounted);
    };

    let root = filesystem.root_dir();

    let path = path.trim_matches('/');

    let dir = if path.is_empty() {
        root
    } else {
        match root.open_dir(path) {
            Ok(dir) => dir,

            Err(_) => return Err(FsError::NotFound),
        }
    };

    let mut listing = String::new();

    for entry in dir.iter() {
        let Ok(entry) = entry else {
            continue;
        };

        let mut name = entry.file_name();

        if entry.is_dir() {
            name.push('/');
        }

        let _ = writeln!(listing, "{}\t{}", name, entry.len());
    }

    let bytes = listing.as_bytes();

    let count = truncate_on_line(bytes, buffer.len());

    buffer[..count].copy_from_slice(&bytes[..count]);

    Ok(count)
}

/// Number of entries in the root directory, or `None` if nothing is mounted.
pub fn root_entries() -> Option<usize> {
    let guard = VOLUME.lock();

    let filesystem = guard.as_ref()?;

    Some(filesystem.root_dir().iter().count())
}

// ============================================================
// Reading
// ============================================================

/// Read a file into `buffer`, returning the number of bytes read.
///
/// Paths are relative to the volume root; a leading `/` is accepted. The read
/// stops when the file ends or the buffer is full.
pub fn read_file(path: &str, buffer: &mut [u8]) -> Result<usize, FsError> {
    if path.is_empty() || path.len() > MAX_PATH_LENGTH {
        return Err(FsError::NotFound);
    }

    let guard = VOLUME.lock();

    let Some(filesystem) = guard.as_ref() else {
        return Err(FsError::NotMounted);
    };

    let root = filesystem.root_dir();

    let path = path.trim_start_matches('/').trim_end_matches('\0');

    let mut file = match root.open_file(path) {
        Ok(file) => file,
        Err(error) => {
            serial::write_str("FS: open failed: ");
            serial::write_str(&alloc::format!("{:?}", error));
            serial::write_str("\n");

            return Err(FsError::NotFound);
        }
    };

    let mut total = 0usize;

    while total < buffer.len() {
        match file.read(&mut buffer[total..]) {
            Ok(0) => break,

            Ok(read) => total += read,

            Err(_) => {
                if total == 0 {
                    return Err(FsError::Io);
                }

                break;
            }
        }
    }

    Ok(total)
}

// ============================================================
// Helpers
// ============================================================

/// Locate a FAT boot sector in the first page of the ramdisk.
fn find_boot_sector(base: *const u8, length: usize) -> Option<usize> {
    let mut offset = 0usize;

    while offset + SECTOR_SIZE <= length.min(0x1000) {
        let sector = unsafe { core::slice::from_raw_parts(base.add(offset), SECTOR_SIZE) };

        let bytes_per_sector =
            u16::from_le_bytes([sector[11], sector[12]]) as usize;

        if sector[510] == 0x55
            && sector[511] == 0xAA
            && sector[0] == 0xEB
            && bytes_per_sector == SECTOR_SIZE
        {
            return Some(offset);
        }

        offset += SECTOR_SIZE;
    }

    None
}

/// Length of the longest prefix of `bytes` that fits in `limit` and ends on a
/// line boundary (or `limit` itself when a single line is too long).
fn truncate_on_line(bytes: &[u8], limit: usize) -> usize {
    if bytes.len() <= limit {
        return bytes.len();
    }

    match bytes[..limit].iter().rposition(|byte| *byte == b'\n') {
        Some(position) => position + 1,

        None => limit,
    }
}
