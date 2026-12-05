# RheniumOS

RheniumOS is a lightweight hobby operating system written in Rust for x86_64.

> **USB limitations:** Specific devices on some USB 3.x and USB 4.0 hub may not work. USB 2.0 hubs are supported.
- Take Note: *This issue has only happend to my HUB connected keyboard. Altough it works just fine with a hub.*

## Flashing to a USB Drive

1. Download the latest source ZIP from the [GitHub Releases](https://github.com/radin6262/RheniumOs/releases) page and extract it.
2. Make sure you have the required Rust toolchain installed (nightly).
3. Navigate to `makeusb/target/debug/` and run `makeusb.exe`.
4. Click **Build Image** and wait for the image to finish building.
5. Select your USB drive from the list and click **Flash**.
6. If the installer is not running with administrator privileges, a permission error will appear. Click **Restart as Administrator**, then approve the Windows UAC prompt by clicking **Yes**.
7. Once the installer has restarted, select your USB drive again and click **Flash**.

The installer will write the image to your USB drive and verify it when finished. Your USB drive should then be ready to boot RheniumOS in UEFI mode.

**Warning:** Flashing will erase all existing partitions and data on the selected USB drive. Make sure you select the correct drive!

**32 GB Flashing Limit:** For safety reasons, drives larger than 32 GB cannot be flashed. Attempting to flash a drive exceeding this limit will fail.

## Features

- UEFI boot and custom memory management
- GDT, IDT, interrupt handling and system calls
- Ring 3 userspace, isolated address spaces and CR3 context switching
- Cooperative process scheduler
- Framebuffer graphics, window manager and compositor
- Shared memory window buffers for efficient rendering
- Windows 2k inspired desktop
- PS/2 keyboard and mouse support
- Custom xHCI USB host controller driver
- USB HID keyboards, mice and tablets
- USB 2.0 hub support, including nested hubs
- Hotplug support on root ports
- Composite HID and non-boot HID report parsing
- FAT16 RAM disk, read/write from Ring 3, and a built-in file explorer
- Saving in the desktop apps: Notepad writes to the volume and Tetris keeps a high score
- PNG picture decoding: a small streaming DEFLATE decoder in the SDK, used by the Pictures app
- `makeusb`, a graphical USB installer for rhenium img files.



## Desktop

The desktop features a gradient wallpaper, translucent menu bar, rounded windows, drop shadows and a right-aligned dock.

Applications draw directly into shared window buffers mapped into their address spaces. Rectangle rendering requires no system calls; text rendering is handled by the kernel.

### Pictures

Start > Pictures opens a PNG viewer for the files in the boot volume's `PICTURES/` directory. The SDK decodes the PNG (8-bit grayscale, RGB, grayscale+alpha or RGBA, and 1/2/4/8-bit indexed palettes, non-interlaced) one scanline at a time, so a picture is scaled straight into the window without a full-size intermediate copy. Small pictures are enlarged by an integer factor; pictures larger than the window are reduced to fit instead of being clipped. `N` or the right arrow shows the next picture, `P` or the left arrow the previous one. Files it cannot decode (another image format, a 16-bit or interlaced PNG, a damaged file, or one larger than 1 MiB) are named on screen instead of leaving a blank window. Drop extra PNGs into `files/PICTURES/` and rebuild to add them to the volume.

### Saving files

The boot volume is mounted read-write, so applications can keep data with `SYS_FS_WRITE` (wrapped as `rhenium_sdk::syscalls::fs_write`). It creates a file or replaces its contents, and `fs_read` reads it back.

- **Notepad** writes the page to `NOTES.TXT` through the **Save** button in its status bar and loads that file again the next time it starts.
- **Tetris** keeps `HIGH` in its sidebar and writes the best score to `TETRIS.HI` when a game ends above it, so the score is still there after closing and reopening the game.

The volume lives in the ramdisk, so saved data survives until the machine is switched off, and a rebuild regenerates the volume from `files/`.

## Tests

Automated QEMU tests cover shared memory, desktop rendering, USB controllers, HID input and USB 2.0 hubs.

```powershell
node tests/shm-test.mjs
node tests/usb-test.mjs
node tests/usb-hub-test.mjs
node tests/usb-hid-test.mjs
```

Add `--keep` to `shm-test.mjs` to preserve screendumps.

## Running Development Env

Requires nightly Rust and QEMU.

```powershell
.\run.ps1
```

The second command builds the image and flashes physical drive 1.

## USB Implementation

The custom xHCI driver handles PCI discovery, controller initialization, command and event rings, transfer rings, scratchpad buffers, root ports and device enumeration.

The USB stack implements USB 2.0 hub support and HID boot/report protocols without external USB crates.

## License

Licensed under the [MIT License](LICENSE).
