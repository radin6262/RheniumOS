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
- Windows 2000 inspired desktop: teal wallpaper, taskbar with Start menu, beveled window frames
- Text rasterized in Ring 3 from the TrueType faces on the boot volume
- PS/2 keyboard and mouse support
- Custom xHCI USB host controller driver
- USB HID keyboards, mice and tablets
- USB 2.0 hub support, including nested hubs
- Hotplug support on root ports
- Composite HID and non-boot HID report parsing
- FAT16 RAM disk, read/write from Ring 3, and a built-in file explorer
- Saving in the desktop apps: Notepad writes to the volume and Tetris keeps a high score
- PNG picture decoding: a small streaming DEFLATE decoder in the ABI, used by the Pictures app
- `makeusb`, a graphical USB installer for rhenium img files.

## Desktop

The desktop follows the Windows 2000 style: a flat teal wallpaper, a taskbar with the Start button, one button per open window, a Files shortcut and a clock. Windows have beveled frames with a title bar, minimize, maximize and close controls.

Applications are separate `no_std` Ring 3 binaries in `user/`. Each one gets its window's pixel buffer mapped into its address space, so rectangles and text are written without a system call. Text is rasterized in userspace by the Rhenium ABI, reading the font files from the boot volume. The kernel's own rasterizer is only used for the desktop chrome: window title bars, the taskbar, the Start menu and the boot screen.

### Fonts

The available faces live on the RAM disk as `FONTS/*.TTF`. `FONT.CFG` stores the selected path and defaults to `FONTS/CASCADIA.TTF`. Open **Start > Control Panel**, then **Fonts**, and click a face to make it the system font: the choice is written to `FONT.CFG` at once and every application started afterwards uses it. Applications that are already open keep the face they started with until they are restarted.

### Control Panel

The Control Panel opens on a home page with a **Fonts** category. Its font window lists the faces found in `FONTS/`, marks the active one, previews it and writes the selection to the RAM disk.

### System Info

**Start > System Info** opens a small read-only panel with the operating system's name, version and build.

### Pictures

Start > Pictures opens a PNG viewer for the files in the boot volume's `PICTURES/` directory. The ABI decodes the PNG (8-bit grayscale, RGB, grayscale+alpha or RGBA, and 1/2/4/8-bit indexed palettes, non-interlaced) one scanline at a time, so a picture is scaled straight into the window without a full-size intermediate copy. Small pictures are enlarged by an integer factor; pictures larger than the window are reduced to fit instead of being clipped. `N` or the right arrow shows the next picture, `P` or the left arrow the previous one. Files it cannot decode (another image format, a 16-bit or interlaced PNG, a damaged file, or one larger than 1 MiB) are named on screen instead of leaving a blank window. Drop extra PNGs into `files/PICTURES/` and rebuild to add them to the volume.

### Saving files

The boot volume is mounted read-write, so applications can keep data with `SYS_FS_WRITE` (wrapped as `rhenium_abi::syscalls::fs_write`). It creates a file or replaces its contents, and `fs_read` reads it back.

- **Notepad** writes the page to `NOTES.TXT` through the **Save** button in its status bar and loads that file again the next time it starts.
- **Tetris** keeps `HIGH` in its sidebar and writes the best score to `TETRIS.HI` when a game ends above it, so the score is still there after closing and reopening the game.

The volume lives in the ramdisk, so saved data survives until the machine is switched off, and a rebuild regenerates the volume from `files/`.

## Rhenium ABI

The userspace interface ships inside this repository in `abi/` (formerly the separate RustySDK repository), so a checkout always carries the ABI that matches the kernel's syscalls.

- `abi/src/syscalls` - the `int 0x80` wrappers
- `abi/src/ui` - windows, shared buffers, colours and the userspace TrueType rasterizer
- `abi/src/image` - the streaming PNG decoder

Applications depend on it by path:

```toml
rhenium-abi = { path = "../../../abi" }
```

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

Build the applications first (the kernel embeds their ELFs), then build and run the image:

```powershell
.\apps.ps1
.\run.ps1
```

`makeusb` is the graphical way to write a built image to a USB drive.

## USB Implementation

The custom xHCI driver handles PCI discovery, controller initialization, command and event rings, transfer rings, scratchpad buffers, root ports and device enumeration.

The USB stack implements USB 2.0 hub support and HID boot/report protocols without external USB crates.

## License

Licensed under the [MIT License](LICENSE).
