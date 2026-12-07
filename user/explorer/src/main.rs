// ============================================================
// RheniumOS File Explorer
// ============================================================
//
// A Ring 3 application that starts with a list of the mounted
// volumes and browses the directory tree of the one the user
// picks. The boot ramdisk is always present; a USB mass storage
// drive appears once the kernel has mounted its FAT volume.
//
// Layout:
//
//     +--------------------------------------------------+
//     | File Explorer                                    |
//     | RAM Disk:/                                       |
//     | [Up]                                             |
//     | Name                              Size | content |
//     | DOCS/                                0 | ...     |
//     | HELLO.TXT                          169 | ...     |
//     | ...                                    |         |
//     | [Prev] [Next]   3 entries              |         |
//     +--------------------------------------------------+
//
// Clicking a directory opens it, clicking a file previews the
// first pages of it. The Up button returns to the parent
// directory.
//
// Everything the application needs lives in .bss: the user
// stack is a single page, so no large buffer may live in a
// stack frame.
//
// ============================================================

#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicI32, Ordering};

use rhenium_abi::{
    syscalls,
    ui::{
        Color,
        Dimensions,
        Position,
        Window,
    },
};

// ============================================================
// Window
// ============================================================

const WIDTH: usize = 700;
const HEIGHT: usize = 450;

const WINDOW_X: i32 = 290;
const WINDOW_Y: i32 = 175;

// ============================================================
// Layout
// ============================================================

const TITLE_Y: usize = 10;
const PATH_Y: usize = 38;
const TOOLBAR_Y: usize = 58;
const TOOLBAR_HEIGHT: usize = 20;
const SEPARATOR_Y: usize = 86;

const LIST_X: usize = 16;
const LIST_Y: usize = 106;
const LIST_WIDTH: usize = 396;

const ROW_HEIGHT: usize = 22;
const ROWS: usize = 13;

const PREVIEW_X: usize = 430;
const PREVIEW_Y: usize = 92;
const PREVIEW_WIDTH: usize = 254;
const PREVIEW_HEIGHT: usize = 316;
const PREVIEW_COLUMNS: usize = 26;
const PREVIEW_ROWS: usize = 17;

const SCROLL_Y: usize = 396;

const FOOTER_Y: usize = 422;

const UP_RECT: Rect = Rect::new(18, TOOLBAR_Y, 46, TOOLBAR_HEIGHT);

const PREV_RECT: Rect = Rect::new(18, SCROLL_Y, 52, TOOLBAR_HEIGHT);

const NEXT_RECT: Rect = Rect::new(76, SCROLL_Y, 52, TOOLBAR_HEIGHT);

// ============================================================
// Limits
// ============================================================

const NAME_CAPACITY: usize = 64;
const MAX_ENTRIES: usize = 64;
const PATH_CAPACITY: usize = 128;
const LIST_BUFFER_SIZE: usize = 8192;
const PREVIEW_BUFFER_SIZE: usize = 4096;

// ============================================================
// Colors
// ============================================================

const BACKGROUND: Color = Color::rgb(0x1E, 0x1E, 0x26);
const PANEL: Color = Color::rgb(0x2A, 0x2A, 0x36);
const BORDER: Color = Color::rgb(0x6A, 0x6A, 0x82);
const SELECTED: Color = Color::rgb(0x2E, 0x4A, 0x8C);
const BUTTON_FACE: Color = Color::rgb(0xB8, 0xB8, 0xC4);
const BUTTON_SHADE: Color = Color::rgb(0x78, 0x78, 0x88);

// ============================================================
// Filesystem syscalls
// ============================================================
//
// The SDK does not wrap the filesystem syscalls, so they are
// issued from here directly.

mod fs {
    use core::arch::asm;

    const SYS_FS_LIST_DIR: u64 = 202;
    const SYS_FS_READ: u64 = 201;

    /// Write "name<TAB>size<LF>" for every entry of `path`.
    pub fn list_dir(
        path: &[u8],
        buffer: &mut [u8],
    ) -> Option<usize> {
        let result: u64;

        unsafe {
            asm!(
                "int 0x80",
                in("rax") SYS_FS_LIST_DIR,
                in("rdi") path.as_ptr() as u64,
                in("rsi") path.len() as u64,
                in("rdx") buffer.as_mut_ptr() as u64,
                in("rcx") buffer.len() as u64,
                lateout("rax") result,
                options(nostack),
            );
        }

        if result == u64::MAX {
            None
        } else {
            Some(result as usize)
        }
    }

    /// Read a file from the boot volume into `buffer`.
    pub fn read(
        path: &[u8],
        buffer: &mut [u8],
    ) -> Option<usize> {
        let result: u64;

        unsafe {
            asm!(
                "int 0x80",
                in("rax") SYS_FS_READ,
                in("rdi") path.as_ptr() as u64,
                in("rsi") path.len() as u64,
                in("rdx") buffer.as_mut_ptr() as u64,
                in("rcx") buffer.len() as u64,
                lateout("rax") result,
                options(nostack),
            );
        }

        if result == u64::MAX {
            None
        } else {
            Some(result as usize)
        }
    }
}

// ============================================================
// Rectangle
// ============================================================

#[derive(Clone, Copy)]
struct Rect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

/// Screen origin of this window.
///
/// The window can be moved by dragging its title bar, so click hit
/// testing asks the compositor for the current origin instead of
/// assuming the position it was created at.
static ORIGIN_X: AtomicI32 =
    AtomicI32::new(WINDOW_X);

static ORIGIN_Y: AtomicI32 =
    AtomicI32::new(WINDOW_Y);

mod window_geometry {
    use core::arch::asm;

    const SYS_WINDOW_ORIGIN: u64 = 203;

    /// Screen position of `window`, packed by the kernel as
    /// `(y << 32) | x`.
    pub fn origin(
        window: u64,
    ) -> (i32, i32) {
        let result: u64;

        unsafe {
            asm!(
                "int 0x80",
                in("rax") SYS_WINDOW_ORIGIN,
                in("rdi") window,
                lateout("rax") result,
                options(nostack),
            );
        }

        if result == u64::MAX {
            return (0, 0);
        }

        let x = (result & 0xFFFF_FFFF) as u32 as i32;

        let y = (result >> 32) as u32 as i32;

        (x, y)
    }
}

fn refresh_origin(
    window: &Window,
) {
    let (x, y) =
        window_geometry::origin(window.id());

    ORIGIN_X.store(x, Ordering::Relaxed);

    ORIGIN_Y.store(y, Ordering::Relaxed);
}

impl Rect {
    const fn new(
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Whether a real hardware click landed inside this rectangle.
    ///
    /// SYS_CLICK_RECT takes screen coordinates, so the window
    /// position is added here.
    fn clicked(
        &self,
    ) -> bool {
        syscalls::sys_click_rect((
            ORIGIN_X.load(Ordering::Relaxed) as usize + self.x,
            ORIGIN_Y.load(Ordering::Relaxed) as usize + self.y,
            self.width,
            self.height,
        ))
    }
}

// ============================================================
// Drives
// ============================================================

/// A mounted volume the explorer can browse.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drive {
    /// The FAT volume the bootloader loaded into memory.
    Ram,

    /// The FAT volume on an attached USB mass storage drive.
    Usb,
}

impl Drive {
    /// Prefix that routes a filesystem syscall to this volume.
    const fn prefix(self) -> &'static [u8] {
        match self {
            Drive::Ram => b"",

            Drive::Usb => b"USB:/",
        }
    }

    /// Name shown in the drive list and in the path bar.
    const fn label(self) -> &'static str {
        match self {
            Drive::Ram => "RAM Disk",

            Drive::Usb => "USB Drive",
        }
    }
}

// ============================================================
// Directory entry
// ============================================================

#[derive(Clone, Copy)]
struct Entry {
    name: [u8; NAME_CAPACITY],
    name_length: usize,
    size: u64,
    is_directory: bool,

    /// Set on an entry of the drive list; `None` for a directory
    /// entry read from a volume.
    drive: Option<Drive>,
}

const EMPTY_ENTRY: Entry = Entry {
    name: [0u8; NAME_CAPACITY],
    name_length: 0,
    size: 0,
    is_directory: false,
    drive: None,
};

// ============================================================
// Application state
// ============================================================

struct Explorer {
    entries: [Entry; MAX_ENTRIES],

    entry_count: usize,

    /// Index of the first visible entry.
    scroll: usize,

    /// Index of the selected entry, or `usize::MAX`.
    selected: usize,

    /// Volume being browsed, or `None` while the drive list is
    /// shown.
    drive: Option<Drive>,

    /// Current directory relative to the volume root, with a
    /// trailing slash. Empty means the root itself.
    path: [u8; PATH_CAPACITY],

    path_length: usize,

    mounted: bool,

    list_buffer: [u8; LIST_BUFFER_SIZE],

    preview: [u8; PREVIEW_BUFFER_SIZE],

    preview_length: usize,

    preview_name: [u8; NAME_CAPACITY],

    preview_name_length: usize,
}

impl Explorer {
    const fn new() -> Self {
        Self {
            entries: [EMPTY_ENTRY; MAX_ENTRIES],

            entry_count: 0,

            scroll: 0,

            selected: usize::MAX,

            drive: None,

            path: [0u8; PATH_CAPACITY],

            path_length: 0,

            mounted: false,

            list_buffer: [0u8; LIST_BUFFER_SIZE],

            preview: [0u8; PREVIEW_BUFFER_SIZE],

            preview_length: 0,

            preview_name: [0u8; NAME_CAPACITY],

            preview_name_length: 0,
        }
    }

    // --------------------------------------------------------
    // Directory handling
    // --------------------------------------------------------

    /// Re-read the current directory, or rebuild the drive list
    /// while no volume is open.
    fn refresh(
        &mut self,
    ) {
        self.entry_count = 0;

        self.scroll = 0;

        self.selected = usize::MAX;

        self.preview_length = 0;

        self.preview_name_length = 0;

        if self.drive.is_none() {
            self.refresh_drives();

            return;
        }

        let listing =
            fs::list_dir(
                &self.path[..self.path_length],
                &mut self.list_buffer,
            );

        let Some(written) = listing else {
            self.mounted = false;

            return;
        };

        self.mounted = true;

        self.parse(
            written,
        );

        self.sort();
    }

    /// Build the list of volumes the user can open.
    fn refresh_drives(
        &mut self,
    ) {
        self.mounted = true;

        self.add_drive(
            Drive::Ram,
        );

        // Asking the filesystem for the USB root is also how the
        // application learns whether a USB volume was mounted: the
        // kernel reports an error when there is none.
        if fs::list_dir(
            b"USB:",
            &mut self.list_buffer,
        )
        .is_some()
        {
            self.add_drive(
                Drive::Usb,
            );
        }
    }

    /// Append one volume to the drive list.
    fn add_drive(
        &mut self,
        drive: Drive,
    ) {
        if self.entry_count >= MAX_ENTRIES {
            return;
        }

        let entry =
            &mut self.entries[self.entry_count];

        *entry =
            EMPTY_ENTRY;

        entry.name_length =
            copy(
                drive.label().as_bytes(),
                &mut entry.name,
            );

        entry.is_directory =
            true;

        entry.drive =
            Some(drive);

        self.entry_count +=
            1;
    }

    /// Parse "name<TAB>size<LF>" lines into entries.
    fn parse(
        &mut self,
        length: usize,
    ) {
        let length =
            length.min(
                LIST_BUFFER_SIZE,
            );

        let mut position =
            0usize;

        while position < length
            && self.entry_count < MAX_ENTRIES
        {
            let start =
                position;

            while position < length
                && self.list_buffer[position] != b'\n'
            {
                position += 1;
            }

            let end =
                position;

            if position < length {
                position += 1;
            }

            if end == start {
                continue;
            }

            // ----------------------------------------------------
            // Name and size are separated by a tab.
            // ----------------------------------------------------

            let mut tab =
                end;

            for index in start..end {
                if self.list_buffer[index] == b'\t' {
                    tab = index;

                    break;
                }
            }

            // Directory names end with a slash in the listing.
            let mut name_end =
                tab;

            let mut is_directory =
                false;

            while name_end > start
                && self.list_buffer[name_end - 1] == b'/'
            {
                name_end -= 1;

                is_directory = true;
            }

            if name_end == start {
                continue;
            }

            let name_length =
                (name_end - start)
                    .min(
                        NAME_CAPACITY,
                    );

            let mut size =
                0u64;

            let mut index =
                tab + 1;

            while index < end
                && self.list_buffer[index].is_ascii_digit()
            {
                size =
                    size.saturating_mul(
                        10,
                    )
                    .saturating_add(
                        (self.list_buffer[index] - b'0')
                            as u64,
                    );

                index += 1;
            }

            let entry =
                &mut self.entries[self.entry_count];

            for index in 0..NAME_CAPACITY {
                entry.name[index] = 0;
            }

            for index in 0..name_length {
                entry.name[index] =
                    self.list_buffer[start + index];
            }

            entry.name_length =
                name_length;

            entry.size =
                size;

            entry.is_directory =
                is_directory;

            self.entry_count += 1;
        }
    }

    /// Directories first, then case-insensitive by name.
    fn sort(
        &mut self,
    ) {
        for index in 1..self.entry_count {
            let mut current =
                index;

            while current > 0
                && Self::before(
                    &self.entries[current],
                    &self.entries[current - 1],
                )
            {
                self.entries
                    .swap(
                        current,
                        current - 1,
                    );

                current -= 1;
            }
        }
    }

    fn before(
        first: &Entry,
        second: &Entry,
    ) -> bool {
        if first.is_directory != second.is_directory {
            return first.is_directory;
        }

        let shared =
            first.name_length.min(
                second.name_length,
            );

        for index in 0..shared {
            let a =
                first.name[index]
                    .to_ascii_uppercase();

            let b =
                second.name[index]
                    .to_ascii_uppercase();

            if a != b {
                return a < b;
            }
        }

        first.name_length < second.name_length
    }

    /// Open an entry: directories are entered, files previewed.
    fn open(
        &mut self,
        index: usize,
    ) {
        if index >= self.entry_count {
            return;
        }

        // ----------------------------------------------------
        // The drive list: open the volume the user picked.
        // ----------------------------------------------------

        if self.drive.is_none() {
            let Some(drive) =
                self.entries[index].drive
            else {
                return;
            };

            self.drive =
                Some(drive);

            let prefix =
                drive.prefix();

            self.path[..prefix.len()]
                .copy_from_slice(
                    prefix,
                );

            self.path_length =
                prefix.len();

            self.refresh();

            return;
        }

        if !self.entries[index].is_directory {
            self.selected =
                index;

            self.load_preview(
                index,
            );

            return;
        }

        // ----------------------------------------------------
        // Enter the directory.
        // ----------------------------------------------------

        let name_length =
            self.entries[index].name_length;

        if self.path_length + name_length + 1
            > PATH_CAPACITY
        {
            return;
        }

        let mut name =
            [0u8; NAME_CAPACITY];

        for offset in 0..name_length {
            name[offset] =
                self.entries[index].name[offset];
        }

        for offset in 0..name_length {
            self.path[self.path_length + offset] =
                name[offset];
        }

        self.path_length +=
            name_length;

        self.path[self.path_length] =
            b'/';

        self.path_length += 1;

        self.refresh();
    }

    /// Return to the parent directory, or to the drive list when
    /// the volume root is already showing.
    fn go_up(
        &mut self,
    ) {
        let Some(drive) =
            self.drive
        else {
            return;
        };

        let base =
            drive.prefix().len();

        if self.path_length <= base {
            self.drive =
                None;

            self.path_length =
                0;

            self.refresh();

            return;
        }

        let mut length =
            self.path_length;

        if self.path[length - 1] == b'/' {
            length -= 1;
        }

        while length > base
            && self.path[length - 1] != b'/'
        {
            length -= 1;
        }

        self.path_length =
            length.max(base);

        self.refresh();
    }

    /// Read the selected file into the preview buffer.
    fn load_preview(
        &mut self,
        index: usize,
    ) {
        self.preview_length = 0;

        self.preview_name_length = 0;

        if index >= self.entry_count {
            return;
        }

        let mut path =
            [0u8; PATH_CAPACITY];

        let base_length =
            self.path_length;

        if base_length + self.entries[index].name_length
            > PATH_CAPACITY
        {
            return;
        }

        for offset in 0..base_length {
            path[offset] =
                self.path[offset];
        }

        for offset in 0..self.entries[index].name_length {
            path[base_length + offset] =
                self.entries[index].name[offset];
        }

        let path_length =
            base_length
                + self.entries[index].name_length;

        if let Some(written) =
            fs::read(
                &path[..path_length],
                &mut self.preview,
            )
        {
            self.preview_length =
                written;
        }

        self.preview_name =
            self.entries[index].name;

        self.preview_name_length =
            self.entries[index].name_length;
    }

    // --------------------------------------------------------
    // Input
    // --------------------------------------------------------

    /// Check every clickable area. Returns whether the window
    /// needs to be redrawn.
    fn handle_clicks(
        &mut self,
    ) -> bool {
        if UP_RECT.clicked() {
            self.go_up();

            return true;
        }

        if self.entry_count > ROWS {
            if PREV_RECT.clicked() {
                self.scroll =
                    self.scroll.saturating_sub(ROWS);

                return true;
            }

            if NEXT_RECT.clicked() {
                if self.scroll + ROWS < self.entry_count {
                    self.scroll +=
                        ROWS;
                }

                return true;
            }
        }

        let visible =
            self.entry_count
                .saturating_sub(
                    self.scroll,
                )
                .min(
                    ROWS,
                );

        for row in 0..visible {
            let rect =
                Rect::new(
                    LIST_X,
                    LIST_Y + row * ROW_HEIGHT,
                    LIST_WIDTH,
                    ROW_HEIGHT,
                );

            if rect.clicked() {
                self.open(
                    self.scroll + row,
                );

                return true;
            }
        }

        false
    }

    // --------------------------------------------------------
    // Drawing
    // --------------------------------------------------------

    fn draw(
        &mut self,
        window: &mut Window,
    ) {
        window.fill(
            BACKGROUND,
        );

        // ----------------------------------------------------
        // Header
        // ----------------------------------------------------

        window.draw_string(
            18,
            TITLE_Y,
            "File Explorer",
            2,
        );

        window.draw_string(
            18,
            PATH_Y,
            &self.path_label(),
            1,
        );

        draw_button(
            window,
            UP_RECT,
            "Up",
            self.drive.is_some(),
        );

        window.fill_rect(
            16,
            SEPARATOR_Y,
            WIDTH - 32,
            1,
            BORDER,
        );

        // ----------------------------------------------------
        // Column headers
        // ----------------------------------------------------

        window.draw_string(
            LIST_X,
            SEPARATOR_Y + 6,
            "Name",
            1,
        );

        window.draw_string(
            LIST_X + LIST_WIDTH - 48,
            SEPARATOR_Y + 6,
            "Size",
            1,
        );

        // ----------------------------------------------------
        // Entries
        // ----------------------------------------------------

        let visible =
            self.entry_count
                .saturating_sub(
                    self.scroll,
                )
                .min(
                    ROWS,
                );

        for row in 0..ROWS {
            let y =
                LIST_Y + row * ROW_HEIGHT;

            if row >= visible {
                continue;
            }

            let index =
                self.scroll + row;

            if index == self.selected {
                window.fill_rect(
                    LIST_X - 4,
                    y - 2,
                    LIST_WIDTH + 8,
                    ROW_HEIGHT,
                    SELECTED,
                );
            }

            let entry =
                &self.entries[index];

            // Directory names carry a trailing slash,
            // like "ls" prints them.
            let mut label =
                [0u8; NAME_CAPACITY + 1];

            for offset in 0..entry.name_length {
                label[offset] =
                    entry.name[offset];
            }

            let mut length =
                entry.name_length;

            if entry.is_directory && entry.drive.is_none() {
                label[length] = b'/';

                length += 1;
            }

            // The size column starts 64 pixels from the right edge.
            let length =
                length.min(
                    (LIST_WIDTH - 76) / 9,
                );

            window.draw_string(
                LIST_X,
                y,
                text(
                    &label[..length],
                ),
                1,
            );

            if !entry.is_directory {
                let mut size =
                    [0u8; 20];

                let digits =
                    format_u64(
                        entry.size,
                        &mut size,
                    );

                window.draw_string(
                    LIST_X + LIST_WIDTH - digits * 9,
                    y,
                    text(
                        &size[..digits],
                    ),
                    1,
                );
            }
        }

        // ----------------------------------------------------
        // Scrolling
        // ----------------------------------------------------

        if self.entry_count > ROWS {
            draw_button(
                window,
                PREV_RECT,
                "Prev",
                self.scroll > 0,
            );

            draw_button(
                window,
                NEXT_RECT,
                "Next",
                self.scroll + ROWS < self.entry_count,
            );
        }

        // ----------------------------------------------------
        // Footer
        // ----------------------------------------------------

        let mut footer =
            [0u8; 64];

        let length =
            if self.drive.is_none() {
                self.drive_label(
                    &mut footer,
                )
            } else if !self.mounted && self.path_length == 0 {
                copy(
                    b"No FAT volume mounted.",
                    &mut footer,
                )
            } else if !self.mounted {
                copy(
                    b"Cannot open this directory.",
                    &mut footer,
                )
            } else {
                self.entry_label(
                    &mut footer,
                )
            };

        window.draw_string(
            LIST_X,
            FOOTER_Y,
            text(
                &footer[..length],
            ),
            1,
        );

        // ----------------------------------------------------
        // Preview pane
        // ----------------------------------------------------

        window.fill_rect(
            PREVIEW_X,
            PREVIEW_Y,
            PREVIEW_WIDTH,
            PREVIEW_HEIGHT,
            PANEL,
        );

        window.draw_rect(
            PREVIEW_X,
            PREVIEW_Y,
            PREVIEW_WIDTH,
            PREVIEW_HEIGHT,
            BORDER,
        );

        self.draw_preview(
            window,
        );

        window.present();
    }

    fn path_label(
        &self,
    ) -> Label {
        let mut bytes =
            [0u8; PATH_CAPACITY + 1];

        let Some(drive) =
            self.drive
        else {
            return Label {
                bytes,
                length:
                    copy(
                        b"Drives",
                        &mut bytes,
                    ),
            };
        };

        let mut length =
            copy(
                drive.label().as_bytes(),
                &mut bytes,
            );

        length +=
            copy(
                b":/",
                &mut bytes[length..],
            );

        let base =
            drive.prefix().len();

        for offset in base..self.path_length {
            // Keep the path on one line of a 700 pixel window.
            if length == 60 {
                break;
            }

            bytes[length] =
                self.path[offset];

            length += 1;
        }

        Label {
            bytes,
            length,
        }
    }

    /// Footer part of the drive list: "2 drives".
    fn drive_label(
        &mut self,
        output: &mut [u8; 64],
    ) -> usize {
        let mut length =
            format_u64(
                self.entry_count as u64,
                output,
            );

        length +=
            copy(
                if self.entry_count == 1 {
                    b" drive"
                } else {
                    b" drives"
                },
                &mut output[length..],
            );

        length
    }

    fn entry_label(
        &mut self,
        output: &mut [u8; 64],
    ) -> usize {
        let mut length =
            copy(
                b"",
                output,
            );

        length +=
            format_u64(
                self.entry_count as u64,
                &mut output[length..],
            );

        length +=
            copy(
                if self.entry_count == 1 {
                    b" entry"
                } else {
                    b" entries"
                },
                &mut output[length..],
            );

        if self.entry_count > ROWS {
            length +=
                copy(
                    b", showing ",
                    &mut output[length..],
                );

            length +=
                format_u64(
                    (self.scroll + 1) as u64,
                    &mut output[length..],
                );

            length +=
                copy(
                    b"-",
                    &mut output[length..],
                );

            let last =
                (self.scroll + ROWS)
                    .min(
                        self.entry_count,
                    );

            length +=
                format_u64(
                    last as u64,
                    &mut output[length..],
                );
        }

        length
    }

    fn draw_preview(
        &mut self,
        window: &mut Window,
    ) {
        let inside_x =
            PREVIEW_X + 8;

        let inside_y =
            PREVIEW_Y + 8;

        if self.selected == usize::MAX {
            window.draw_string(
                inside_x,
                inside_y,
                if self.drive.is_none() {
                    "Select a drive to browse."
                } else {
                    "Select a file to preview."
                },
                1,
            );

            return;
        }

        let name_length =
            self.preview_name_length
                .min(
                    PREVIEW_COLUMNS,
                );

        window.draw_string(
            inside_x,
            inside_y,
            text(
                &self.preview_name[..name_length],
            ),
            1,
        );

        if self.entries[self.selected].is_directory {
            return;
        }

        if self.preview_length == 0 {
            window.draw_string(
                inside_x,
                inside_y + 18,
                "(empty file)",
                1,
            );

            return;
        }

        // ----------------------------------------------------
        // Text preview, wrapped at the pane width.
        // ----------------------------------------------------

        let mut line =
            [0u8; PREVIEW_COLUMNS];

        let mut used =
            0usize;

        let mut row =
            0usize;

        let mut y =
            inside_y + 20;

        let mut index =
            0usize;

        while index < self.preview_length
            && row < PREVIEW_ROWS
        {
            let byte =
                self.preview[index];

            index += 1;

            match byte {
                b'\n' => {
                    window.draw_string(
                        inside_x,
                        y,
                        text(
                            &line[..used],
                        ),
                        1,
                    );

                    used = 0;

                    row += 1;

                    y += 16;
                }

                b'\r' => {}

                b'\t' => {
                    line[used] = b' ';

                    used += 1;
                }

                0x20..=0x7E => {
                    line[used] = byte;

                    used += 1;
                }

                _ => {
                    line[used] = b'.';

                    used += 1;
                }
            }

            if used == PREVIEW_COLUMNS {
                window.draw_string(
                    inside_x,
                    y,
                    text(
                        &line[..used],
                    ),
                    1,
                );

                used = 0;

                row += 1;

                y += 16;
            }
        }

        if used > 0 && row < PREVIEW_ROWS {
            window.draw_string(
                inside_x,
                y,
                text(
                    &line[..used],
                ),
                1,
            );
        }
    }
}

// ============================================================
// Rendering helpers
// ============================================================

/// A path buffer that can be borrowed while the window is drawn.
struct Label {
    bytes: [u8; PATH_CAPACITY + 1],
    length: usize,
}

impl core::ops::Deref for Label {
    type Target = str;

    fn deref(
        &self,
    ) -> &str {
        text(
            &self.bytes[..self.length],
        )
    }
}

fn text(
    bytes: &[u8],
) -> &str {
    core::str::from_utf8(
        bytes,
    )
    .unwrap_or("?")
}

fn copy(
    source: &[u8],
    destination: &mut [u8],
) -> usize {
    let count =
        source.len().min(
            destination.len(),
        );

    destination[..count]
        .copy_from_slice(
            &source[..count],
        );

    count
}

fn format_u64(
    mut value: u64,
    output: &mut [u8],
) -> usize {
    if value == 0 {
        if !output.is_empty() {
            output[0] =
                b'0';

            return 1;
        }

        return 0;
    }

    let mut digits =
        [0u8; 20];

    let mut count =
        0usize;

    while value > 0
        && count < digits.len()
    {
        digits[count] =
            b'0' + (value % 10) as u8;

        value /= 10;

        count += 1;
    }

    let length =
        count.min(
            output.len(),
        );

    for index in 0..length {
        output[index] =
            digits[count - 1 - index];
    }

    length
}

fn draw_button(
    window: &mut Window,
    rect: Rect,
    label: &str,
    enabled: bool,
) {
    window.fill_rect(
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        if enabled {
            BUTTON_FACE
        } else {
            BUTTON_SHADE
        },
    );

    window.fill_rect(
        rect.x,
        rect.y,
        rect.width,
        1,
        if enabled {
            Color::WHITE
        } else {
            BUTTON_SHADE
        },
    );

    window.fill_rect(
        rect.x,
        rect.y + rect.height - 1,
        rect.width,
        1,
        BUTTON_SHADE,
    );

    // The font is eight pixels wide at scale 1.
    let text_width =
        label.len() * 8;

    let text_x =
        rect.x
            + rect.width.saturating_sub(text_width) / 2;

    window.draw_string(
        text_x,
        rect.y + 5,
        label,
        1,
    );
}

// ============================================================
// Entry point
// ============================================================

struct State(
    UnsafeCell<Explorer>,
);

unsafe impl Sync for State {}

static STATE: State =
    State(UnsafeCell::new(Explorer::new()));

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut window =
        Window::create(
            Position::new(
                WINDOW_X,
                WINDOW_Y,
            ),
            Dimensions::new(
                WIDTH,
                HEIGHT,
            ),
        );

    if window.id() == 0 {
        syscalls::stderr(
            "Failed to create RheniumOS file explorer window!\n",
        );

        syscalls::exit(1);
    }

    syscalls::stdout(
        "RheniumOS: File Explorer started\n",
    );

    window.set_title(
        "File Explorer",
    );

    let explorer =
        unsafe { &mut *STATE.0.get() };

    explorer.refresh();

    explorer.draw(
        &mut window,
    );

    loop {
        refresh_origin(
            &window,
        );

        if explorer.handle_clicks() {
            explorer.draw(
                &mut window,
            );
        }

        syscalls::yield_now();
    }
}

// ============================================================
// Panic handler
// ============================================================

#[panic_handler]
fn panic(
    _info: &PanicInfo,
) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
