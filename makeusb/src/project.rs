// ============================================================
// Project helpers
// ============================================================
//
// Everything the installer touches lives in the RheniumOS project:
//
//     files/                       extra files packed into the image
//     target/debug/build/...       rhenium-uefi.img produced by build.rs
//
// ============================================================

use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// Keep cargo from opening a console window behind the GUI.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Longest file name accepted by the New text file dialog.
const MAX_NAME_LENGTH: usize = 64;

// ============================================================
// Locations
// ============================================================

/// The RheniumOS checkout: `makeusb/` is a crate in its root.
pub fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The `files/` directory that `build.rs` packs into the FAT volume.
pub fn files_dir() -> PathBuf {
    project_root().join("files")
}

// ============================================================
// Files
// ============================================================

#[derive(Clone, Debug)]
pub struct FileEntry {
    /// Path relative to `files/`, with forward slashes.
    pub relative: String,

    pub path: PathBuf,

    pub size: u64,
}

/// Every file under `files/`, recursively, sorted by path.
pub fn list_files() -> io::Result<Vec<FileEntry>> {
    let root = files_dir();

    let mut entries = Vec::new();

    if root.is_dir() {
        walk(&root, &root, &mut entries)?;
    }

    entries.sort_by(|a, b| {
        a.relative
            .to_lowercase()
            .cmp(&b.relative.to_lowercase())
    });

    Ok(entries)
}

fn walk(root: &Path, dir: &Path, entries: &mut Vec<FileEntry>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;

        let path = entry.path();

        let metadata = entry.metadata()?;

        if metadata.is_dir() {
            walk(root, &path, entries)?;

            continue;
        }

        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");

        entries.push(FileEntry {
            relative,
            path,
            size: metadata.len(),
        });
    }

    Ok(())
}

/// Read at most `limit` bytes of a file as text.
pub fn read_text(path: &Path, limit: usize) -> io::Result<String> {
    let data = fs::read(path)?;

    let slice = &data[..data.len().min(limit)];

    Ok(String::from_utf8_lossy(slice).to_string())
}

// ============================================================
// Adding files
// ============================================================

/// Reject names that would escape `files/` or confuse FAT.
pub fn sanitize_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim().trim_end_matches('.');

    if trimmed.is_empty() {
        return Err("Enter a file name first.".into());
    }

    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        return Err("A file name cannot contain / \\ : * ? \" < > |".into());
    }

    if trimmed.len() > MAX_NAME_LENGTH {
        return Err("That file name is too long.".into());
    }

    Ok(trimmed.to_string())
}

/// Create `files/<name>` (adding `.TXT` when no extension is typed).
pub fn create_text_file(name: &str, body: &str) -> Result<PathBuf, String> {
    create_text_file_in(&files_dir(), name, body)
}

pub fn create_text_file_in(dir: &Path, name: &str, body: &str) -> Result<PathBuf, String> {
    let mut file = sanitize_name(name)?;

    if !file.contains('.') {
        file.push_str(".TXT");
    }

    fs::create_dir_all(dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;

    let path = unique_path(dir, &file);

    fs::write(&path, body.as_bytes())
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;

    Ok(path)
}

/// Copy a file chosen with the file dialog into `files/`.
pub fn add_existing_file(source: &Path) -> Result<PathBuf, String> {
    add_existing_file_in(&files_dir(), source)
}

pub fn add_existing_file_in(dir: &Path, source: &Path) -> Result<PathBuf, String> {
    let name = source
        .file_name()
        .ok_or_else(|| "That path does not name a file.".to_string())?;

    let name = sanitize_name(&name.to_string_lossy())?;

    fs::create_dir_all(dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;

    let path = unique_path(dir, &name);

    fs::copy(source, &path)
        .map_err(|error| format!("Could not copy {}: {error}", path.display()))?;

    Ok(path)
}

/// `name`, or `name_1`, `name_2`, ... when the target already exists.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);

    if !candidate.exists() {
        return candidate;
    }

    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, format!(".{extension}")),

        None => (name, String::new()),
    };

    for index in 1..1000 {
        let candidate = dir.join(format!("{stem}_{index}{extension}"));

        if !candidate.exists() {
            return candidate;
        }
    }

    candidate
}

// ============================================================
// Image
// ============================================================

/// Newest `rhenium-uefi.img` under `target/debug/build`.
///
/// The image lives in `target/debug/build/<package>/<hash>/out/`.
pub fn find_image() -> Option<(PathBuf, u64, SystemTime)> {
    let root = project_root().join("target").join("debug").join("build");

    let mut best: Option<(PathBuf, u64, SystemTime)> = None;

    for package in fs::read_dir(root).ok()? {
        let Ok(package) = package else {
            continue;
        };

        let Ok(hashes) = fs::read_dir(package.path()) else {
            continue;
        };

        for hash in hashes {
            let Ok(hash) = hash else {
                continue;
            };

            let image = hash.path().join("out").join("rhenium-uefi.img");

            let Ok(metadata) = fs::metadata(&image) else {
                continue;
            };

            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);

            let newer = best
                .as_ref()
                .map(|(_, _, previous)| modified > *previous)
                .unwrap_or(true);

            if newer {
                best = Some((image, metadata.len(), modified));
            }
        }
    }

    best
}

/// Run `cargo build` in the project root, then locate the new image.
pub fn build_image() -> Result<(PathBuf, u64, String), String> {
    let output = Command::new("cargo")
        .arg("build")
        .current_dir(project_root())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("Could not run cargo: {error}"))?;

    let mut log = String::new();

    log.push_str(&String::from_utf8_lossy(&output.stderr));

    log.push_str(&String::from_utf8_lossy(&output.stdout));

    if !output.status.success() {
        return Err(format!("cargo build failed\n{log}"));
    }

    let (path, size, _) = find_image()
        .ok_or_else(|| "rhenium-uefi.img was not found under target/debug/build".to_string())?;

    Ok((path, size, log))
}

/// Copy the image somewhere the user can keep or write with another tool.
pub fn save_image(image: &Path, destination: &Path) -> Result<(), String> {
    fs::copy(image, destination)
        .map(|_| ())
        .map_err(|error| format!("Could not save the image: {error}"))
}

// ============================================================
// Formatting
// ============================================================

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];

    let mut value = bytes as f64;

    let mut unit = 0;

    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;

        unit += 1;
    }

    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
