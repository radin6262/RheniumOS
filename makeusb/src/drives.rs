// ============================================================
// Physical drives
// ============================================================
//
// Windows raw-disk access used by the image flasher.
//
// Safety rules enforced here (not merely by the UI):
//   - Only USB disks may be flashed.
//   - The Windows/system disk may never be flashed.
//   - Physical disks larger than 32,000,000,000 bytes (32 GB decimal)
//     may never be flashed.
//   - The image must fit on the selected physical disk.
//   - Volumes belonging to the target disk must be locked and dismounted
//     before writing. If that cannot be done, flashing is aborted.
//   - The complete image is read back and verified after writing.
//
// ============================================================

use std::collections::BTreeMap;
use std::ffi::{c_void, OsStr};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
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
// Limits and Win32 constants
// ============================================================

/// Hard maximum physical-disk size accepted by the flasher.
/// This is decimal GB, matching `DriveInfo::size_gb()`.
pub const MAX_FLASH_DRIVE_BYTES: u64 = 32_000_000_000;
pub const MAX_FLASH_DRIVE_GB: u64 = 32;

/// How many `\\.\PhysicalDriveN` names to probe.
const MAX_DRIVES: u32 = 32;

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

const IOCTL_STORAGE_QUERY_PROPERTY: u32 =
    ctl_code(0x2D, 0x0500, METHOD_BUFFERED, FILE_ANY_ACCESS);

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 =
    ctl_code(0x56, 0, METHOD_BUFFERED, FILE_ANY_ACCESS);

const FSCTL_LOCK_VOLUME: u32 =
    ctl_code(FILE_DEVICE_FILE_SYSTEM, 6, METHOD_BUFFERED, FILE_ANY_ACCESS);

const FSCTL_DISMOUNT_VOLUME: u32 =
    ctl_code(FILE_DEVICE_FILE_SYSTEM, 8, METHOD_BUFFERED, FILE_ANY_ACCESS);

const FILE_SHARE_READ_AND_WRITE: u32 = 0x0000_0003;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BUS_TYPE_USB: u32 = 7;
const ERROR_NO_MORE_FILES: i32 = 18;
const ERROR_MORE_DATA: i32 = 234;

// ============================================================
// Drive information
// ============================================================

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub number: u32,
    pub model: String,

    /// Bus name reported by Windows, for example "USB", "NVMe" or "SATA".
    pub bus: String,

    /// Physical disk size in bytes.
    pub size: u64,

    /// True if this disk contains the running Windows or boot volume.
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

    /// Uses decimal GB, matching the 32 GB hard limit.
    pub fn size_gb(&self) -> f64 {
        self.size as f64 / 1_000_000_000.0
    }

    /// Whether this drive may be offered as a flash target by the UI.
    /// `flash_image` repeats all safety checks using live disk information.
    pub fn is_writable_target(&self) -> bool {
        self.is_usb()
            && !self.is_system
            && self.size > 0
            && self.size <= MAX_FLASH_DRIVE_BYTES
    }
}

// ============================================================
// Errors
// ============================================================

#[derive(Debug)]
pub enum FlashError {
    SystemDisk,
    SystemDiskCheckFailed,
    NotUsb,
    DriveTooLarge { size: u64, max: u64 },
    ImageTooLarge { image: u64, drive: u64 },
    NeedsElevation,
    VolumeBusy(String),
    DeviceBusy(String),
    WriteProtected,
    ImageMissing(String),
    Io(String),
    Verify,
}

impl std::fmt::Display for FlashError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlashError::SystemDisk => write!(
                formatter,
                "that drive contains the running Windows or boot system; refusing to overwrite it"
            ),
            FlashError::SystemDiskCheckFailed => write!(
                formatter,
                "could not reliably identify the Windows system disk; refusing to flash any drive"
            ),
            FlashError::NotUsb => write!(
                formatter,
                "only USB drives can be written; choose a USB stick"
            ),
            FlashError::DriveTooLarge { size, max } => write!(
                formatter,
                "drive is too large to flash ({:.2} GB); the maximum allowed size is 32 GB ({:.2} GB)",
                *size as f64 / 1_000_000_000.0,
                *max as f64 / 1_000_000_000.0
            ),
            FlashError::ImageTooLarge { image, drive } => write!(
                formatter,
                "image does not fit on the selected drive (image: {:.2} GB, drive: {:.2} GB)",
                *image as f64 / 1_000_000_000.0,
                *drive as f64 / 1_000_000_000.0
            ),
            FlashError::NeedsElevation => write!(
                formatter,
                "Windows denied raw-disk access. Run the installer as administrator. If it is already elevated, close Explorer windows, Disk Management, antivirus scanners, and other apps using the drive, then try again."
            ),
            FlashError::VolumeBusy(volume) => write!(
                formatter,
                "could not lock or dismount {volume}; close Explorer windows and any apps using the drive, then retry"
            ),
            FlashError::DeviceBusy(error) => write!(
                formatter,
                "Windows reports that the selected disk is busy: {error}; close apps using the drive and retry"
            ),
            FlashError::WriteProtected => write!(
                formatter,
                "Windows reports that the selected drive is write-protected"
            ),
            FlashError::ImageMissing(path) => write!(formatter, "could not read image: {path}"),
            FlashError::Io(error) => write!(formatter, "{error}"),
            FlashError::Verify => write!(
                formatter,
                "verification failed: the data read back from the drive does not match the image"
            ),
        }
    }
}

// ============================================================
// Drive enumeration
// ============================================================

/// Enumerate physical drives. Native information is merged with `Get-Disk`
/// information so that Windows' boot/system flags are not lost when the
/// native query succeeds for only some disks.
pub fn list_drives() -> Vec<DriveInfo> {
    let mut drives = BTreeMap::<u32, DriveInfo>::new();

    for drive in list_drives_native() {
        drives.insert(drive.number, drive);
    }

    if let Some(power_shell_drives) = list_drives_powershell() {
        for drive in power_shell_drives {
            match drives.get_mut(&drive.number) {
                Some(existing) => {
                    if existing.model.trim().is_empty()
                        || existing.model.starts_with("Physical drive ")
                    {
                        existing.model = drive.model;
                    }

                    if existing.bus.is_empty() || existing.bus == "Unknown" {
                        existing.bus = drive.bus;
                    }

                    if drive.size > 0 {
                        existing.size = drive.size;
                    }

                    // Never clear a system-disk flag discovered by either source.
                    existing.is_system |= drive.is_system;
                }
                None => {
                    drives.insert(drive.number, drive);
                }
            }
        }
    }

    drives.into_values().collect()
}

fn list_drives_native() -> Vec<DriveInfo> {
    let system_disks = system_disk_numbers_native().unwrap_or_default();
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
            is_system: system_disks.contains(&number),
        });
    }

    drives
}

/// Returns `None` only when PowerShell/Get-Disk could not be queried.
/// Hex-encoding the model keeps the line protocol safe even if a model name
/// contains separators or non-ASCII characters.
fn list_drives_powershell() -> Option<Vec<DriveInfo>> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Get-Disk -ErrorAction Stop | ForEach-Object {
    $modelHex = [BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes([string]$_.FriendlyName)).Replace('-', '')
    '{0}|{1}|{2}|{3}|{4}|{5}' -f $_.Number, $modelHex, $_.BusType, $_.Size, $_.IsBoot, $_.IsSystem
}
"#;

    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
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

        let model = decode_hex_utf8(parts[1]).unwrap_or_default();
        let size = parts[3].parse::<u64>().unwrap_or(0);
        let is_system = parse_windows_bool(parts[4]) || parse_windows_bool(parts[5]);

        drives.push(DriveInfo {
            number,
            model: if model.trim().is_empty() {
                format!("Physical drive {number}")
            } else {
                model.trim().to_string()
            },
            bus: parts[2].trim().to_string(),
            size,
            is_system,
        });
    }

    drives.sort_by_key(|drive| drive.number);
    if drives.is_empty() {
        None
    } else {
        Some(drives)
    }
}

fn parse_windows_bool(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

fn decode_hex_utf8(value: &str) -> Option<String> {
    let encoded = value.as_bytes();
    if encoded.is_empty() {
        return Some(String::new());
    }
    if encoded.len() % 2 != 0 {
        return None;
    }

    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.chunks_exact(2) {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        bytes.push((high << 4) | low);
    }

    String::from_utf8(bytes).ok()
}

fn hex_nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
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

/// Physical disks containing the volume on which Windows is installed.
fn system_disk_numbers_native() -> Option<Vec<u32>> {
    let root = std::env::var("SystemRoot").ok()?;
    let drive: String = root.chars().take(2).collect();
    if drive.len() != 2 || !drive.ends_with(':') {
        return None;
    }

    let volume_path = format!(r"\\.\{drive}");
    let numbers = volume_disk_numbers(&volume_path).ok()?;

    if numbers.is_empty() {
        None
    } else {
        Some(numbers)
    }
}

// ============================================================
// Flashing
// ============================================================

/// Write `image` to the start of `drive`, then read back and verify the
/// complete image. `progress` receives (bytes written, total image bytes).
///
/// The 32 GB limit and all target checks are repeated here using live Windows
/// device information. Do not rely on the UI's `is_writable_target()` alone.
pub fn flash_image(
    image: &Path,
    drive: &DriveInfo,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, FlashError> {
    // Fast checks against the enumerated entry. Live checks follow below.
    if drive.is_system {
        return Err(FlashError::SystemDisk);
    }

    if drive.size > MAX_FLASH_DRIVE_BYTES {
        return Err(FlashError::DriveTooLarge {
            size: drive.size,
            max: MAX_FLASH_DRIVE_BYTES,
        });
    }

    if !drive.is_usb() {
        return Err(FlashError::NotUsb);
    }

    let mut source = File::open(image)
        .map_err(|error| FlashError::ImageMissing(format!("{}: {error}", image.display())))?;
    let image_bytes = source
        .metadata()
        .map_err(|error| FlashError::Io(format!("could not read image metadata: {error}")))?
        .len();

    if image_bytes == 0 {
        return Err(FlashError::ImageMissing(image.display().to_string()));
    }

    // Refresh system-disk detection immediately before opening the target.
    // The native check catches the Windows installation volume; Get-Disk also
    // catches a separate boot disk through IsBoot/IsSystem.
    let native_system_disks = system_disk_numbers_native();
    let power_shell_drives = list_drives_powershell();

    if native_system_disks.is_none() && power_shell_drives.is_none() {
        return Err(FlashError::SystemDiskCheckFailed);
    }

    let is_system = native_system_disks
        .as_ref()
        .map(|disks| disks.contains(&drive.number))
        .unwrap_or(false)
        || power_shell_drives
            .as_ref()
            .map(|disks| {
                disks
                    .iter()
                    .any(|disk| disk.number == drive.number && disk.is_system)
            })
            .unwrap_or(false);

    if is_system {
        return Err(FlashError::SystemDisk);
    }

    // Open the physical device, then check its true capacity and bus type.
    // This prevents a stale or fabricated DriveInfo from bypassing the limit.
    let mut target = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ_AND_WRITE)
        .open(drive.device_path())
        .map_err(map_open_error)?;

    let actual_size = disk_length(&target).ok_or_else(|| {
        FlashError::Io("Windows could not determine the selected disk's capacity".into())
    })?;

    if actual_size == 0 {
        return Err(FlashError::Io(
            "Windows reported a zero-byte physical disk".into(),
        ));
    }

    // HARD LIMIT: this is based on the live physical device size, not the UI.
    if actual_size > MAX_FLASH_DRIVE_BYTES {
        return Err(FlashError::DriveTooLarge {
            size: actual_size,
            max: MAX_FLASH_DRIVE_BYTES,
        });
    }

    let (_, actual_bus_type) = storage_description(&target);
    if actual_bus_type != BUS_TYPE_USB {
        return Err(FlashError::NotUsb);
    }

    if image_bytes > actual_size {
        return Err(FlashError::ImageTooLarge {
            image: image_bytes,
            drive: actual_size,
        });
    }

    // Lock and dismount every volume whose extents belong to this disk.
    // Any failure aborts before the first byte is written.
    let _volume_locks = lock_and_dismount_volumes(drive.number)?;

    target
        .seek(SeekFrom::Start(0))
        .map_err(|error| FlashError::Io(error.to_string()))?;

    let mut buffer = vec![0u8; 1024 * 1024];
    let mut written = 0u64;

    while written < image_bytes {
        let remaining = image_bytes - written;
        let chunk_len = remaining.min(buffer.len() as u64) as usize;

        source
            .read_exact(&mut buffer[..chunk_len])
            .map_err(|error| FlashError::Io(format!("could not read image: {error}")))?;

        target
            .write_all(&buffer[..chunk_len])
            .map_err(map_open_error)?;

        written += chunk_len as u64;
        progress(written, image_bytes);
    }

    target
        .sync_all()
        .map_err(|error| map_open_error(error))?;

    // Verify the entire image, not merely its first megabyte.
    source
        .seek(SeekFrom::Start(0))
        .map_err(|error| FlashError::Io(error.to_string()))?;
    target
        .seek(SeekFrom::Start(0))
        .map_err(|error| FlashError::Io(error.to_string()))?;

    let mut expected = vec![0u8; 1024 * 1024];
    let mut actual = vec![0u8; 1024 * 1024];
    let mut verified = 0u64;

    while verified < image_bytes {
        let remaining = image_bytes - verified;
        let chunk_len = remaining.min(expected.len() as u64) as usize;

        source
            .read_exact(&mut expected[..chunk_len])
            .map_err(|error| FlashError::Io(format!("could not reread image: {error}")))?;
        target
            .read_exact(&mut actual[..chunk_len])
            .map_err(|error| FlashError::Io(format!("could not read back the drive: {error}")))?;

        if expected[..chunk_len] != actual[..chunk_len] {
            return Err(FlashError::Verify);
        }

        verified += chunk_len as u64;
    }

    // `_volume_locks` is intentionally kept alive through write + verification.
    Ok(written)
}

// ============================================================
// Volume locking / dismounting
// ============================================================

fn lock_and_dismount_volumes(disk_number: u32) -> Result<Vec<File>, FlashError> {
    let names = volume_names().map_err(|error| {
        FlashError::Io(format!("could not enumerate Windows volumes: {error}"))
    })?;

    let mut locked_volumes = Vec::new();

    for name in names {
        let disk_numbers = volume_disk_numbers(&name).map_err(|error| {
            FlashError::Io(format!("could not inspect volume {name}: {error}"))
        })?;

        if !disk_numbers.contains(&disk_number) {
            continue;
        }

        // FindFirstVolumeW returns a trailing slash. CreateFile volume paths
        // should be opened without that final slash.
        let open_name = name.trim_end_matches('\\');
        let volume = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(open_name)
            .map_err(|error| map_volume_error(&name, error))?;

        let handle = volume.as_raw_handle() as HANDLE;
        let mut returned = 0u32;

        let locked = unsafe { ioctl(handle, FSCTL_LOCK_VOLUME, &[], &mut [], &mut returned) };
        if !locked {
            return Err(map_volume_error(&name, io::Error::last_os_error()));
        }

        let dismounted = unsafe {
            ioctl(
                handle,
                FSCTL_DISMOUNT_VOLUME,
                &[],
                &mut [],
                &mut returned,
            )
        };
        if !dismounted {
            return Err(map_volume_error(&name, io::Error::last_os_error()));
        }

        // Retain this exclusive handle until the entire flash has completed.
        locked_volumes.push(volume);
    }

    Ok(locked_volumes)
}

fn map_volume_error(volume: &str, error: io::Error) -> FlashError {
    match error.raw_os_error() {
        Some(5) => FlashError::NeedsElevation, // ERROR_ACCESS_DENIED
        Some(19) => FlashError::WriteProtected, // ERROR_WRITE_PROTECT
        Some(32) | Some(33) => FlashError::VolumeBusy(format!("{volume} ({error})")),
        _ => FlashError::Io(format!("could not lock/dismount {volume}: {error}")),
    }
}

fn map_open_error(error: io::Error) -> FlashError {
    match error.raw_os_error() {
        Some(5) => FlashError::NeedsElevation, // ERROR_ACCESS_DENIED
        Some(19) => FlashError::WriteProtected, // ERROR_WRITE_PROTECT
        Some(32) | Some(33) => FlashError::DeviceBusy(error.to_string()),
        _ if error.kind() == io::ErrorKind::PermissionDenied => FlashError::NeedsElevation,
        _ => FlashError::Io(error.to_string()),
    }
}

// ============================================================
// Elevation
// ============================================================

/// Restart this executable with the UAC "runas" verb.
///
/// The original command-line arguments and working directory are preserved.
/// The caller should exit the unelevated process after this returns `Ok(())`.
pub fn relaunch_elevated() -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let verb = wide("runas");
    let file = wide_os(executable.as_os_str());

    let mut parameters = Vec::new();
    for (index, argument) in std::env::args_os().skip(1).enumerate() {
        if index > 0 {
            parameters.push(b' ' as u16);
        }
        append_quoted_windows_arg(&argument, &mut parameters);
    }
    if !parameters.is_empty() {
        parameters.push(0);
    }

    let current_dir = std::env::current_dir().ok();
    let directory = current_dir.as_ref().map(|path| wide_os(path.as_os_str()));

    let parameters_ptr = if parameters.is_empty() {
        ptr::null()
    } else {
        parameters.as_ptr()
    };
    let directory_ptr = directory
        .as_ref()
        .map(|value| value.as_ptr())
        .unwrap_or(ptr::null());

    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            parameters_ptr,
            directory_ptr,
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

fn append_quoted_windows_arg(argument: &OsStr, output: &mut Vec<u16>) {
    let units: Vec<u16> = argument.encode_wide().collect();
    let needs_quotes = units.is_empty()
        || units
            .iter()
            .any(|unit| *unit == b' ' as u16 || *unit == b'\t' as u16 || *unit == b'"' as u16);

    if !needs_quotes {
        output.extend(units);
        return;
    }

    output.push(b'"' as u16);
    let mut backslashes = 0usize;

    for unit in units {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            output.extend(std::iter::repeat(b'\\' as u16).take(backslashes * 2 + 1));
            output.push(unit);
            backslashes = 0;
        } else {
            output.extend(std::iter::repeat(b'\\' as u16).take(backslashes));
            output.push(unit);
            backslashes = 0;
        }
    }

    // Backslashes immediately before the closing quote must be doubled.
    output.extend(std::iter::repeat(b'\\' as u16).take(backslashes * 2));
    output.push(b'"' as u16);
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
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
    let result = unsafe {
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

    result != 0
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

    if !ok || returned < 8 {
        return None;
    }

    Some(u64::from_le_bytes(output))
}

/// Returns (model, STORAGE_BUS_TYPE). STORAGE_DEVICE_DESCRIPTOR offsets:
/// VendorIdOffset=12, ProductIdOffset=16, BusType=28.
fn storage_description(file: &File) -> (String, u32) {
    // STORAGE_PROPERTY_QUERY: PropertyId, QueryType, AdditionalParameters[1].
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

    if !ok || returned < 36 {
        return (String::new(), 0);
    }

    let returned_len = (returned as usize).min(output.len());
    let descriptor_size = read_u32(&output, 4) as usize;
    let valid_len = returned_len.min(descriptor_size.max(36));

    let vendor_offset = read_u32(&output, 12) as usize;
    let product_offset = read_u32(&output, 16) as usize;
    let bus = read_u32(&output, 28);

    let vendor = c_string(&output[..valid_len], vendor_offset);
    let product = c_string(&output[..valid_len], product_offset);

    let model = match (vendor.is_empty(), product.is_empty()) {
        (false, false) if vendor.eq_ignore_ascii_case(&product) => product,
        (false, false) => format!("{vendor} {product}"),
        (false, true) => vendor,
        (true, false) => product,
        (true, true) => String::new(),
    };

    (model, bus)
}

fn read_u32(buffer: &[u8], offset: usize) -> u32 {
    buffer
        .get(offset..offset.saturating_add(4))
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

/// Disk numbers backing a volume such as `\\.\C:` or a volume-GUID path.
fn volume_disk_numbers(path: &str) -> io::Result<Vec<u32>> {
    let open_path = path.trim_end_matches('\\');

    let file = OpenOptions::new()
        .share_mode(FILE_SHARE_READ_AND_WRITE)
        .open(open_path)
        .or_else(|_| {
            OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ_AND_WRITE)
                .open(open_path)
        })?;

    // Retry with a larger buffer when a spanned/dynamic volume has many extents.
    let mut output = vec![0u8; 4096];
    let mut returned = 0u32;

    loop {
        let ok = unsafe {
            ioctl(
                file.as_raw_handle() as HANDLE,
                IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
                &[],
                &mut output,
                &mut returned,
            )
        };

        if ok {
            break;
        }

        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_MORE_DATA) && output.len() < 1024 * 1024 {
            output.resize(output.len() * 2, 0);
            continue;
        }

        return Err(error);
    }

    let valid_len = (returned as usize).min(output.len());
    if valid_len < 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows returned an incomplete VOLUME_DISK_EXTENTS structure",
        ));
    }

    let count = read_u32(&output, 0) as usize;
    let required_len = 8usize
        .checked_add(count.checked_mul(24).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "invalid disk extent count")
        })?)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid disk extent size"))?;

    if required_len > valid_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows returned a truncated disk extent list",
        ));
    }

    let mut disks = Vec::with_capacity(count);
    for index in 0..count {
        disks.push(read_u32(&output, 8 + index * 24));
    }

    Ok(disks)
}

fn volume_names() -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let mut buffer = [0u16; 512];

    let search = unsafe { FindFirstVolumeW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if search.is_null() || search == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    let result = loop {
        let length = buffer.iter().position(|value| *value == 0).unwrap_or(0);
        if length > 0 {
            names.push(String::from_utf16_lossy(&buffer[..length]));
        }

        let next = unsafe { FindNextVolumeW(search, buffer.as_mut_ptr(), buffer.len() as u32) };
        if next == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NO_MORE_FILES) {
                break Ok(());
            }
            break Err(error);
        }
    };

    unsafe {
        FindVolumeClose(search);
    }

    result.map(|()| names)
}
