use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use fatfs::{FileSystem, FormatVolumeOptions, FsOptions};

/// Sector size of the generated FAT volume.
const SECTOR_SIZE: u64 = 512;

/// Smallest volume image build.rs produces.
const MIN_VOLUME_BYTES: u64 = 4 * 1024 * 1024;

fn main() {
    let kernel = PathBuf::from(
        env::var_os("CARGO_BIN_FILE_KERNEL_kernel").expect("kernel artifact was not built"),
    );

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR was not set"));

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR was not set"));

    let uefi_image = out_dir.join("rhenium-uefi.img");

    // Regenerate the volume whenever files/ changes, and when files are added
    // or removed.
    println!("cargo:rerun-if-changed=files");

    let mut boot = bootloader::UefiBoot::new(&kernel);

    if let Some(volume) = build_files_volume(&manifest_dir, &out_dir) {
        boot.set_ramdisk(&volume);
    }

    boot.create_disk_image(&uefi_image)
        .expect("failed to create UEFI disk image");

    println!("cargo:rustc-env=RHENIUM_UEFI_IMAGE={}", uefi_image.display());
}

// ============================================================
// files/ -> FAT volume image
// ============================================================
//
// The kernel mounts this image from the bootloader ramdisk, so everything in
// files/ is readable from the OS with no disk driver involved. build.rs runs
// on the host, where fatfs is available with its std backend, so the same
// library that reads the volume in the kernel also formats and fills it here.

fn build_files_volume(manifest_dir: &Path, out_dir: &Path) -> Option<PathBuf> {
    let source = manifest_dir.join("files");

    if !source.is_dir() {
        println!("cargo:warning=no files/ directory; the OS will boot without a FAT volume");
        return None;
    }

    let image = out_dir.join("rhenium-files.img");

    let content_bytes = directory_size(&source).unwrap_or(0);

    // Enough room for the content plus the FAT tables and root directory.
    let mut volume_bytes = align_up(content_bytes + 2 * 1024 * 1024, 1024 * 1024)
        .unwrap_or(MIN_VOLUME_BYTES)
        .max(MIN_VOLUME_BYTES);

    // Keep the cluster count inside FAT16's range: 512-byte clusters up to
    // 16 MiB, 4 KiB clusters above that.
    let bytes_per_cluster: u32 = if volume_bytes <= 16 * 1024 * 1024 {
        512
    } else {
        4096
    };

    volume_bytes = align_up(volume_bytes, bytes_per_cluster as u64).unwrap_or(volume_bytes);

    let total_sectors = (volume_bytes / SECTOR_SIZE) as u32;

    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&image)
        .expect("failed to create the files volume image");

    file.set_len(volume_bytes)
        .expect("failed to size the files volume image");

    let mut disk = file;

    fatfs::format_volume(
        &mut disk,
        FormatVolumeOptions::new()
            .bytes_per_sector(SECTOR_SIZE as u16)
            .bytes_per_cluster(bytes_per_cluster)
            .total_sectors(total_sectors)
            .fat_type(fatfs::FatType::Fat16),
    )
    .expect("failed to format the files volume");

    drop(disk);

    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&image)
        .expect("failed to reopen the files volume");

    let filesystem = FileSystem::new(file, FsOptions::new().update_accessed_date(false))
        .expect("failed to mount the fresh files volume");

    copy_directory(&source, &filesystem.root_dir())
        .expect("failed to copy files/ into the volume");

    filesystem
        .unmount()
        .expect("failed to unmount the files volume");

    Some(image)
}

fn copy_directory(source: &Path, target: &fatfs::Dir<'_, fs::File>) -> std::io::Result<()> {
    let mut entries = fs::read_dir(source)?
        .filter_map(|entry| entry.ok())
        .collect::<Vec<_>>();

    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();

        if entry.path().is_dir() {
            let directory = target.create_dir(&name)?;

            copy_directory(&path, &directory)?;
        } else {
            let contents = fs::read(&path)?;

            let mut file = target.create_file(&name)?;

            file.write_all(&contents)?;
            file.flush()?;
        }
    }

    Ok(())
}

fn directory_size(path: &Path) -> std::io::Result<u64> {
    let mut total = 0u64;

    for entry in fs::read_dir(path)? {
        let entry = entry?;

        let metadata = entry.metadata()?;

        if metadata.is_dir() {
            total += directory_size(&entry.path())?;
        } else {
            total += metadata.len();
        }
    }

    Ok(total)
}

fn align_up(value: u64, alignment: u64) -> Option<u64> {
    Some((value + alignment - 1) & !(alignment - 1))
}
