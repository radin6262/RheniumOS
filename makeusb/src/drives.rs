// ============================================================
// Physical drives
// ============================================================
//
// Everything here talks to Windows directly:
//
//     \\.\PhysicalDriveN   raw disk access, writing the image
//     \\.\C:               volume -> disk mapping, to find the
//                          system disk that must never be touched
//
// Writing to a physical drive needs an elevated process; when Windows
// refuses the write the installer tells the user to run it as
// administrator and offers to restart itself elevated.
//
// ============================================================

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// ============================================================
// Device control codes
// ============================================================
//
// Defined here instead of pulling in the struct definitions from
// windows-sys: the fields this tool reads are stable ABI.

const FILE_DEVICE_DISK: u32 = 0x0000_0007;
const FILE_DEVICE_FILE_SYSTEM: u32 = 0x0000_0009;

const METHOD_BUFFERED: u32 = 0;
const FILE_ANY_ACCESS: u32 = 0;
const FILE_READ_ACCESS: u32 = 1;

const fn ctl_code(device: u32, function: u32, method: u32, access: u32) -> u32 {
    (device << 16) | (access << 14) | (function << 2) | method
}

const IOCTL_DISK_GET_LENGTH_INFO: u32 =
    ctl_code(FILE_DEVICE_DISK, 0x0017, METHOD_BUFFERED, FILE_READ_ACCESS);

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = ctl_code(0x2D, 0x0500, METHOD_BUFFERED, FILE_ANY_ACCESS);

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 =
    ctl_code(0x56, 0, METHOD_BUFFERED, FILE_ANY_ACCESS);

const FSCTL_LOCK_VOLUME: u32 =
    ctl_code(FILE_DEVICE_FILE_SYSTEM, 6, METHOD_BUFFERED, FILE_ANY_ACCESS);

const FSCTL_DISMOUNT_VOLUME: u32 =
    ctl_code(FILE_DEVICE_FILE_SYSTEM, 8, METHOD_BUFFERED, FILE_ANY_ACCESS);

const FILE_SHARE_READ_AND_WRITE: u32 = 0x0000_0003;

/// Keeps the helper processes from flashing console windows in the GUI.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// STORAGE_BUS_TYPE::BusTypeUsb
const BUS_TYPE_USB: u32 = 7;

/// How many `\\.\PhysicalDriveN` names to probe.
const MAX_DRIVES: u32 = 32;

// ============================================================
// Drive information
// ============================================================

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub number: u32,

    pub model: String,

    /// Bus name as Windows reports it, for example "USB" or "NVMe".
    pub bus: String,

    pub size: u64,

    /// True for the disk that holds the running Windows installation.
    pub is_system: bool,
}

impl DriveInfo {
    pub fn is_usb(&self) -> bool {
        self.bus.eq_ignore_ascii_case("USB")
    }

    pub fn bus_name(&self) -> &str {
        &self.bus
    }

    pub fn device_path(&self) -> String {
        format!(r"\\.\PhysicalDrive{}", self.number)
    }

    pub fn size_gb(&self) -> f64 {
        self.size as f64 / 1_000_000_000.0
    }

    /// Whether this drive may be erased by the installer.
    pub fn is_writable_target(&self) -> bool {
        self.is_usb() && !self.is_system
    }
}

// ============================================================
// Errors
// ============================================================

#[derive(Debug)]
pub enum FlashError {
    SystemDisk,

    NotUsb,

    NeedsElevation,

    ImageMissing(String),

    Io(String),

    Verify,
}

impl std::fmt::Display for FlashError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlashError::SystemDisk => write!(
                formatter,
                "that drive holds the running system; refusing to overwrite it"
            ),

            FlashError::NotUsb => write!(
                formatter,
                "only USB drives can be written; choose a USB stick"
            ),

            FlashError::NeedsElevation => write!(
                formatter,
                "Windows refused the write; restart the installer as administrator"
            ),

            FlashError::ImageMissing(path) => write!(formatter, "image not found: {path}"),

            FlashError::Io(error) => write!(formatter, "{error}"),

            FlashError::Verify => write!(
                formatter,
                "verification failed: the first megabyte on the drive does not match the image"
            ),
        }
    }
}

// ============================================================
// Enumeration
// ============================================================

pub fn list_drives() -> Vec<DriveInfo> {
    let native = list_drives_native();

    if !native.is_empty() {
        return native;
    }

    // Raw device handles need elevation, so an unprivileged GUI falls
    // back to the storage information Windows already collected.
    list_drives_powershell()
}

fn list_drives_native() -> Vec<DriveInfo> {
    let system_disk = system_disk_number();

    let mut drives = Vec::new();

    for number in 0..MAX_DRIVES {
        let path = format!(r"\\.\PhysicalDrive{number}");

        let Some(file) = open_shared(&path) else {
            continue;
        };

        let Some(size) = disk_length(&file) else {
            continue;
        };

        if size == 0 {
            continue;
        }

        let (model, bus_type) = storage_description(&file);

        drives.push(DriveInfo {
            number,
            model: if model.is_empty() {
                format!("Physical drive {number}")
            } else {
                model
            },
            bus: bus_name(bus_type).to_string(),
            size,
            is_system: system_disk == Some(number),
        });
    }

    drives
}

fn list_drives_powershell() -> Vec<DriveInfo> {
    let script = "Get-Disk | ForEach-Object { \"$($_.Number)|$($_.FriendlyName)|$($_.BusType)|$($_.Size)|$($_.IsBoot)|$($_.IsSystem)\" }";

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let Ok(output) = output else {
        return Vec::new();
    };

    if !output.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&output.stdout);

    let mut drives = Vec::new();

    for line in text.lines() {
        let parts: Vec<&str> = line.trim().split('|').collect();

        if parts.len() != 6 {
            continue;
        }

        let Ok(number) = parts[0].parse::<u32>() else {
            continue;
        };

        let size = parts[3].parse::<u64>().unwrap_or(0);

        let is_system =
            parts[4].eq_ignore_ascii_case("True") || parts[5].eq_ignore_ascii_case("True");

        drives.push(DriveInfo {
            number,
            model: parts[1].trim().to_string(),
            bus: parts[2].trim().to_string(),
            size,
            is_system,
        });
    }

    drives.sort_by_key(|drive| drive.number);

    drives
}

fn bus_name(bus_type: u32) -> &'static str {
    match bus_type {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "IEEE 1394",
        5 => "SSA",
        6 => "Fibre",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        14 => "Virtual",
        15 => "File backed",
        16 => "Storage Spaces",
        17 => "NVMe",
        18 => "SCM",
        19 => "UFS",
        _ => "Unknown",
    }
}

fn system_disk_number() -> Option<u32> {
    let root = std::env::var("SystemRoot").ok()?;

    let letter: String = root.chars().take(2).collect();

    if letter.len() != 2 {
        return None;
    }

    let path = format!(r"\\.\{letter}");

    volume_disk_numbers(&path).first().copied()
}

// ============================================================
// Flashing
// ============================================================

/// Write `image` to the start of `drive`, then verify the first megabyte.
///
/// `progress` is called with (bytes written, total bytes).
pub fn flash_image(
    image: &Path,
    drive: &DriveInfo,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, FlashError> {
    if drive.is_system {
        return Err(FlashError::SystemDisk);
    }

    if !drive.is_usb() {
        return Err(FlashError::NotUsb);
    }

    let image_bytes = std::fs::metadata(image)
        .map_err(|error| FlashError::ImageMissing(format!("{}: {error}", image.display())))?
        .len();

    if image_bytes == 0 {
        return Err(FlashError::ImageMissing(image.display().to_string()));
    }

    // --------------------------------------------------------
    // Dismount every volume on the disk so Windows releases it.
    //
    // The handles stay open until the write finishes; closing them
    // earlier lets Windows mount the drive again mid-write.
    // --------------------------------------------------------

    let mut volume_locks = Vec::new();

    for name in volume_names() {
        if !volume_disk_numbers(&name).contains(&drive.number) {
            continue;
        }

        let Ok(file) = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&name)
        else {
            continue;
        };

        unsafe {
            let handle = file.as_raw_handle() as HANDLE;

            let mut returned = 0u32;

            ioctl(handle, FSCTL_LOCK_VOLUME, &[], &mut [], &mut returned);

            ioctl(handle, FSCTL_DISMOUNT_VOLUME, &[], &mut [], &mut returned);
        }

        volume_locks.push(file);
    }

    // --------------------------------------------------------
    // Raw write
    // --------------------------------------------------------

    let mut target = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ_AND_WRITE)
        .open(drive.device_path())
        .map_err(map_open_error)?;

    let mut source = File::open(image)
        .map_err(|error| FlashError::ImageMissing(format!("{}: {error}", image.display())))?;

    target
        .seek(SeekFrom::Start(0))
        .map_err(|error| FlashError::Io(error.to_string()))?;

    let mut buffer = vec![0u8; 1024 * 1024];

    let mut written = 0u64;

    loop {
        let read = source
            .read(&mut buffer)
            .map_err(|error| FlashError::Io(error.to_string()))?;

        if read == 0 {
            break;
        }

        target
            .write_all(&buffer[..read])
            .map_err(map_write_error)?;

        written += read as u64;

        progress(written, image_bytes);
    }

    target
        .sync_all()
        .map_err(|error| FlashError::Io(error.to_string()))?;

    // --------------------------------------------------------
    // Verify the first megabyte
    // --------------------------------------------------------

    let verify = (image_bytes.min(buffer.len() as u64)) as usize;

    let mut expected = vec![0u8; verify];

    let mut actual = vec![0u8; verify];

    source
        .seek(SeekFrom::Start(0))
        .and_then(|_| source.read_exact(&mut expected))
        .map_err(|error| FlashError::Io(error.to_string()))?;

    target
        .seek(SeekFrom::Start(0))
        .and_then(|_| target.read_exact(&mut actual))
        .map_err(|error| FlashError::Io(error.to_string()))?;

    if expected != actual {
        return Err(FlashError::Verify);
    }

    drop(volume_locks);

    Ok(written)
}

fn map_open_error(error: std::io::Error) -> FlashError {
    if error.kind() == std::io::ErrorKind::PermissionDenied
        || error.raw_os_error() == Some(5)
        || error.raw_os_error() == Some(32)
    {
        FlashError::NeedsElevation
    } else {
        FlashError::Io(error.to_string())
    }
}

fn map_write_error(error: std::io::Error) -> FlashError {
    map_open_error(error)
}

// ============================================================
// Elevation
// ============================================================

/// Restart this executable with the UAC "runas" verb.
pub fn relaunch_elevated() -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;

    let verb = wide("runas");

    let file = wide(&executable.to_string_lossy());

    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };

    if result as isize <= 32 {
        Err(
            "Windows did not start the elevated installer (the request may have been cancelled)."
                .into(),
        )
    } else {
        Ok(())
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

// ============================================================
// Win32 helpers
// ============================================================

fn open_shared(path: &str) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_AND_WRITE)
        .open(path)
        .ok()
}

unsafe fn ioctl(
    handle: HANDLE,
    code: u32,
    input: &[u8],
    output: &mut [u8],
    returned: &mut u32,
) -> bool {
    let ok = unsafe {
        DeviceIoControl(
            handle,
            code,
            if input.is_empty() {
                ptr::null()
            } else {
                input.as_ptr() as *const c_void
            },
            input.len() as u32,
            if output.is_empty() {
                ptr::null_mut()
            } else {
                output.as_mut_ptr() as *mut c_void
            },
            output.len() as u32,
            returned,
            ptr::null_mut(),
        )
    };

    ok != 0
}

fn disk_length(file: &File) -> Option<u64> {
    let mut output = [0u8; 8];

    let mut returned = 0u32;

    let ok = unsafe {
        ioctl(
            file.as_raw_handle() as HANDLE,
            IOCTL_DISK_GET_LENGTH_INFO,
            &[],
            &mut output,
            &mut returned,
        )
    };

    if !ok {
        return None;
    }

    Some(u64::from_le_bytes(output))
}

fn storage_description(file: &File) -> (String, u32) {
    // STORAGE_PROPERTY_QUERY { StorageDeviceProperty, PropertyStandardQuery, 0 }
    let query = [0u8; 12];

    let mut output = [0u8; 1024];

    let mut returned = 0u32;

    let ok = unsafe {
        ioctl(
            file.as_raw_handle() as HANDLE,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query,
            &mut output,
            &mut returned,
        )
    };

    if !ok {
        return (String::new(), 0);
    }

    // STORAGE_DEVICE_DESCRIPTOR:
    //
    //   0  Version          u32
    //   4  Size             u32
    //   8  VendorIdOffset   u32
    //  12  ProductIdOffset  u32
    //  16  ProductRevision  u32
    //  20  SerialNumber     u32
    //  24  BusType          u32
    //
    // The struct starts one field (u32 Version) before those offsets:
    // offsets 8 and 12 are vendor and product, and BusType sits at 28.

    let vendor_offset = read_u32(&output, 8);

    let product_offset = read_u32(&output, 12);

    let bus = read_u32(&output, 28);

    let model = if product_offset != 0 {
        c_string(&output, product_offset as usize)
    } else {
        c_string(&output, vendor_offset as usize)
    };

    (model, bus)
}

fn read_u32(buffer: &[u8], offset: usize) -> u32 {
    buffer
        .get(offset..offset + 4)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}

fn c_string(buffer: &[u8], offset: usize) -> String {
    if offset == 0 || offset >= buffer.len() {
        return String::new();
    }

    let end = buffer[offset..]
        .iter()
        .position(|byte| *byte == 0)
        .map(|position| offset + position)
        .unwrap_or(buffer.len());

    String::from_utf8_lossy(&buffer[offset..end])
        .trim()
        .to_string()
}

/// Disk numbers backing a volume such as `\\.\C:`.
fn volume_disk_numbers(path: &str) -> Vec<u32> {
    let file = OpenOptions::new()
        .share_mode(FILE_SHARE_READ_AND_WRITE)
        .open(path)
        .ok()
        .or_else(|| open_shared(path));

    let Some(file) = file else {
        return Vec::new();
    };

    let mut output = [0u8; 1024];

    let mut returned = 0u32;

    let ok = unsafe {
        ioctl(
            file.as_raw_handle() as HANDLE,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            &[],
            &mut output,
            &mut returned,
        )
    };

    if !ok {
        return Vec::new();
    }

    // VOLUME_DISK_EXTENTS { NumberOfDiskExtents: u32, Extents: [DISK_EXTENT] }
    //
    // DISK_EXTENT { DiskNumber: u32, StartingOffset: i64, ExtentLength: i64 }
    // is 24 bytes, and the first extent starts at offset 8.

    let count = read_u32(&output, 0) as usize;

    let mut disks = Vec::new();

    for index in 0..count.min(16) {
        disks.push(read_u32(&output, 8 + index * 24));
    }

    disks
}

fn volume_names() -> Vec<String> {
    let mut names = Vec::new();

    let mut buffer = [0u16; 512];

    let search = unsafe { FindFirstVolumeW(buffer.as_mut_ptr(), buffer.len() as u32) };

    if search.is_null() || search == INVALID_HANDLE_VALUE {
        return names;
    }

    loop {
        let length = buffer.iter().position(|value| *value == 0).unwrap_or(0);

        names.push(String::from_utf16_lossy(&buffer[..length]));

        let next = unsafe { FindNextVolumeW(search, buffer.as_mut_ptr(), buffer.len() as u32) };

        if next == 0 {
            break;
        }
    }

    unsafe {
        FindVolumeClose(search);
    }

    names
}
