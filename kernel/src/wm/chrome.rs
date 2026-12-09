#![no_std]

// ============================================================
// Windows 98 style desktop chrome
// ============================================================
//
// The compositor dresses the desktop with this module:
//
//     wallpaper   the classic flat teal desktop
//     window      a raised gray frame with a beveled 3D border
//                 and a navy title bar, with minimize, maximize
//                 and close buttons on the right
//     taskbar      along the bottom edge: a Start button, one
//                 button per open window and a sunken clock
//
// Everything here draws into a `Surface`, so the same primitives
// work on the screen and on window pixel buffers.
//
// ============================================================

use alloc::vec::Vec;

use crate::graphics::{
    text_width,
    Color,
};
use crate::wm::surface::Surface;
use crate::wm::window::Window;

// ============================================================
// Classic palette
// ============================================================

/// Desktop teal.
const DESKTOP_COLOR: u32 = 0x008080;

/// Standard 3D face gray.
const FACE: u32 = 0xC0C0C0;

const FACE_LIGHT: u32 = 0xDFDFDF;

const WHITE: u32 = 0xFFFFFF;

const SHADOW: u32 = 0x808080;

const DARK: u32 = 0x000000;

const TITLE_ACTIVE_START: u32 = 0x000080;

const TITLE_ACTIVE_END: u32 = 0x1084D0;

const TITLE_INACTIVE: u32 = 0x808080;

const TEXT_BLACK: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};

const TEXT_WHITE: Color = Color {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};

const TEXT_INACTIVE: Color = Color {
    r: 0xC0,
    g: 0xC0,
    b: 0xC0,
    a: 255,
};

/// Start button flag colors, top-left to bottom-right.
const FLAG_RED: u32 = 0xE0302A;

const FLAG_GREEN: u32 = 0x2E9E3C;

const FLAG_BLUE: u32 = 0x2A5BD7;

const FLAG_YELLOW: u32 = 0xF2C10B;

// ============================================================
// Taskbar geometry
// ============================================================

pub const TASKBAR_HEIGHT: i64 = 32;

const TASKBAR_MARGIN: i64 = 3;

const TASKBAR_BUTTON_HEIGHT: usize = 24;

const START_BUTTON_WIDTH: usize = 62;

const TASK_BUTTON_MAX_WIDTH: usize = 150;

const TASK_BUTTON_MIN_WIDTH: usize = 52;

const TASK_BUTTON_GAP: usize = 3;

const TRAY_WIDTH: usize = 76;

/// "Files" button: opens or reveals the File Explorer.
const FILES_BUTTON_WIDTH: usize = 58;

/// Gap between the task buttons and the Files button.
const FILES_BUTTON_GAP: i64 = 6;

/// Width of the Start menu panel.
const START_MENU_WIDTH: usize = 190;

/// Width of the vertical system banner down the left of the menu.
const START_MENU_SIDEBAR_WIDTH: i64 = 24;

/// Padding above the first entry and below the last.
const START_MENU_PADDING: i64 = 5;

/// Height of one program entry in the Start menu.
const START_MENU_ITEM_HEIGHT: i64 = 34;

/// Side of a program icon in the Start menu.
const START_MENU_ICON_SIZE: i64 = 26;

/// Top and bottom of the vertical banner gradient.
const SIDEBAR_TOP: u32 = 0x000080;

const SIDEBAR_BOTTOM: u32 = 0x0F84D0;

/// Folder icon colors.
const FOLDER_TAB: u32 = 0xE0A800;

const FOLDER: u32 = 0xFFD75E;

const FOLDER_LIGHT: u32 = 0xFFE9A3;

const FOLDER_DARK: u32 = 0x8A6D00;

/// Programs listed in the Start menu, top to bottom.
pub const START_MENU_ITEMS: [&str; 9] = [
    "Terminal",
    "File Explorer",
    "Notepad",
    "Tetris",
    "Pictures",
    "Control Panel",
    "System Info",
    "USB Debug",
    "Boot Log",
];

// ============================================================
// Window frame geometry
// ============================================================

/// Height of the window frame drawn above the content, which is
/// the top border plus the title bar.
pub const TITLE_BAR_HEIGHT: i64 = 24;

/// Thickness of the beveled window border.
const FRAME_BORDER: i64 = 3;

/// Height of the colored title bar inside the frame border.
const TITLE_BAR_INNER_HEIGHT: i64 = TITLE_BAR_HEIGHT - FRAME_BORDER;

const CONTROL_WIDTH: i64 = 16;

const CONTROL_HEIGHT: i64 = 14;

const CONTROL_GAP: i64 = 2;

/// Window controls, in title bar order from the right edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrafficLight {
    Close,
    Minimize,
    Zoom,
}

// ============================================================
// Taskbar layout
// ============================================================

#[derive(Clone, Copy)]
pub struct TaskbarLayout {
    pub x: i64,
    pub y: i64,
    pub width: usize,
    pub height: usize,

    start_x: i64,
    start_y: i64,
    start_width: usize,
    start_height: usize,

    task_x: i64,
    task_y: i64,
    task_right: i64,

    files_x: i64,
    files_y: i64,
    files_width: usize,
    files_height: usize,
}

impl TaskbarLayout {
    fn task_button_width(
        &self,
        count: usize,
    ) -> usize {
        if count == 0 {
            return 0;
        }

        let available =
            (self.task_right - self.task_x).max(0) as usize;

        let gaps =
            TASK_BUTTON_GAP * count.saturating_sub(1);

        let fit =
            available
                .saturating_sub(gaps)
                / count;

        fit.min(TASK_BUTTON_MAX_WIDTH)
            .max(TASK_BUTTON_MIN_WIDTH)
    }

    /// Screen rectangle of one task button, in taskbar order.
    pub fn task_rect(
        &self,
        index: usize,
        count: usize,
    ) -> (i64, i64, usize, usize) {
        let width = self.task_button_width(count);

        let step =
            width + TASK_BUTTON_GAP;

        (
            self.task_x + index as i64 * step as i64,
            self.task_y,
            width,
            TASKBAR_BUTTON_HEIGHT,
        )
    }

    /// Which task button lies under a screen point, if any.
    pub fn task_at(
        &self,
        x: i64,
        y: i64,
        count: usize,
    ) -> Option<usize> {
        for index in 0..count {
            let (button_x, button_y, width, height) =
                self.task_rect(index, count);

            if x >= button_x
                && x < button_x + width as i64
                && y >= button_y
                && y < button_y + height as i64
            {
                return Some(index);
            }
        }

        None
    }

    pub fn start_contains(
        &self,
        x: i64,
        y: i64,
    ) -> bool {
        x >= self.start_x
            && x < self.start_x + self.start_width as i64
            && y >= self.start_y
            && y < self.start_y + self.start_height as i64
    }

    pub fn files_contains(
        &self,
        x: i64,
        y: i64,
    ) -> bool {
        x >= self.files_x
            && x < self.files_x + self.files_width as i64
            && y >= self.files_y
            && y < self.files_y + self.files_height as i64
    }

    /// Screen rectangle of the Files button.
    pub fn files_rect(
        &self,
    ) -> (i64, i64, usize, usize) {
        (
            self.files_x,
            self.files_y,
            self.files_width,
            self.files_height,
        )
    }

    pub fn tray_rect(
        &self,
    ) -> (i64, i64, usize, usize) {
        (
            self.x + self.width as i64 - TRAY_WIDTH as i64 - 2,
            self.y + TASKBAR_MARGIN,
            TRAY_WIDTH,
            TASKBAR_BUTTON_HEIGHT,
        )
    }

    /// Rectangle of the Start menu panel, which sits above the Start
    /// button and grows upward like the Windows 2000 menu.
    pub fn start_menu_rect(
        &self,
    ) -> (i64, i64, usize, usize) {
        let height =
            START_MENU_PADDING * 2
                + START_MENU_ITEM_HEIGHT
                    * START_MENU_ITEMS.len() as i64;

        (
            self.start_x,
            self.y - height - 1,
            START_MENU_WIDTH,
            height as usize,
        )
    }

    /// Whether a screen point lies on the open Start menu.
    pub fn start_menu_contains(
        &self,
        x: i64,
        y: i64,
    ) -> bool {
        let (menu_x, menu_y, width, height) =
            self.start_menu_rect();

        x >= menu_x
            && x < menu_x + width as i64
            && y >= menu_y
            && y < menu_y + height as i64
    }

    /// Which Start menu entry lies under a screen point.
    pub fn start_menu_item_at(
        &self,
        x: i64,
        y: i64,
    ) -> Option<usize> {
        if !self.start_menu_contains(x, y) {
            return None;
        }

        let (_, menu_y, _, _) =
            self.start_menu_rect();

        let first_y =
            menu_y + START_MENU_PADDING;

        if y < first_y {
            return None;
        }

        let index =
            ((y - first_y) / START_MENU_ITEM_HEIGHT)
                as usize;

        if index < START_MENU_ITEMS.len() {
            Some(index)
        } else {
            None
        }
    }
}

// ============================================================
// Chrome
// ============================================================

pub struct Chrome {
    wallpaper: Vec<u32>,

    screen_width: usize,

    screen_height: usize,
}

impl Chrome {
    // ========================================================
    // Construction
    // ========================================================

    pub fn new(
        screen_width: usize,
        screen_height: usize,
    ) -> Self {
        let chrome =
            Self {
                wallpaper: build_wallpaper(
                    screen_width,
                    screen_height,
                ),

                screen_width,

                screen_height,
            };

        let layout =
            chrome.taskbar_layout();

        crate::serial::write_str(
            "WM: chrome ready taskbar=",
        );

        crate::serial::write_usize(
            TASKBAR_HEIGHT as usize,
        );

        crate::serial::write_str(" screen=");

        crate::serial::write_usize(
            screen_width,
        );

        crate::serial::write_str("x");

        crate::serial::write_usize(
            screen_height,
        );

        crate::serial::write_str(" at (");

        crate::serial::write_usize(
            layout.x as usize,
        );

        crate::serial::write_str(",");

        crate::serial::write_usize(
            layout.y as usize,
        );

        crate::serial::write_str(")\n");

        chrome
    }

    /// The desktop wallpaper, already rendered at screen size.
    pub fn wallpaper(
        &self,
    ) -> &[u32] {
        &self.wallpaper
    }

    // ========================================================
    // Taskbar
    // ========================================================

    pub fn taskbar_layout(
        &self,
    ) -> TaskbarLayout {
        let y =
            self.screen_height as i64
                - TASKBAR_HEIGHT;

        let start_x =
            TASKBAR_MARGIN;

        let task_x =
            start_x
                + START_BUTTON_WIDTH as i64
                + 4;

        let files_x =
            self.screen_width as i64
                - TRAY_WIDTH as i64
                - FILES_BUTTON_GAP
                - FILES_BUTTON_WIDTH as i64;

        let task_right =
            files_x - FILES_BUTTON_GAP;

        TaskbarLayout {
            x: 0,

            y,

            width: self.screen_width,

            height: TASKBAR_HEIGHT as usize,

            start_x,

            start_y: y + TASKBAR_MARGIN,

            start_width: START_BUTTON_WIDTH,

            start_height: TASKBAR_BUTTON_HEIGHT,

            task_x,

            task_y: y + TASKBAR_MARGIN,

            task_right,

            files_x,

            files_y: y + TASKBAR_MARGIN,

            files_width: FILES_BUTTON_WIDTH,

            files_height: TASKBAR_BUTTON_HEIGHT,
        }
    }

    /// Draw the taskbar, its Start button, one task button per open
    /// window and the clock.
    pub fn draw_taskbar(
        &mut self,
        surface: &mut Surface,
        mouse_x: i64,
        mouse_y: i64,
        windows: &[TaskButtonState<'_>],
        focused_title: &str,
    ) {
        let layout =
            self.taskbar_layout();

        let width =
            surface.width();

        // ----------------------------------------------------
        // Bar face, with the raised rim of the classic taskbar.
        // ----------------------------------------------------

        surface.rect(
            0,
            layout.y,
            width,
            layout.height,
            FACE,
            0xFF,
        );

        surface.row(
            0,
            layout.y,
            width,
            FACE_LIGHT,
            0xFF,
        );

        surface.row(
            0,
            layout.y + 1,
            width,
            FACE_LIGHT,
            0xFF,
        );

        surface.row(
            0,
            layout.y + 2,
            width,
            FACE,
            0xFF,
        );

        // ----------------------------------------------------
        // Start button.
        // ----------------------------------------------------

        let start_hovered =
            layout.start_contains(
                mouse_x,
                mouse_y,
            );

        draw_button(
            surface,
            layout.start_x,
            layout.start_y,
            layout.start_width,
            layout.start_height,
            !start_hovered,
        );

        draw_flag(
            surface,
            layout.start_x + 5,
            layout.start_y + 8,
        );

        surface.text(
            (layout.start_x + 18) as usize,
            (layout.start_y + 3) as usize,
            "Start",
            TEXT_BLACK,
            1,
        );

        // ----------------------------------------------------
        // One button per open window.
        // ----------------------------------------------------

        let count =
            windows.len();

        for (index, state)
        in windows.iter().enumerate()
        {
            let (
                button_x,
                button_y,
                button_width,
                button_height,
            ) =
                layout.task_rect(
                    index,
                    count,
                );

            let focused =
                !state.minimized
                    && state
                        .title
                        .eq_ignore_ascii_case(
                            focused_title,
                        );

            let hovered =
                mouse_x >= button_x
                    && mouse_x
                        < button_x
                            + button_width as i64
                    && mouse_y >= button_y
                    && mouse_y
                        < button_y
                            + button_height as i64;

            draw_button(
                surface,
                button_x,
                button_y,
                button_width,
                button_height,
                !(focused || hovered),
            );

            let label =
                fit_text(
                    state.title,
                    button_width
                        .saturating_sub(10),
                );

            surface.text(
                (button_x + 5) as usize,
                (button_y + 3) as usize,
                label,
                TEXT_BLACK,
                1,
            );
        }

        // ----------------------------------------------------
        // Files button.
        // ----------------------------------------------------

        let files_hovered =
            layout.files_contains(
                mouse_x,
                mouse_y,
            );

        draw_button(
            surface,
            layout.files_x,
            layout.files_y,
            layout.files_width,
            layout.files_height,
            !files_hovered,
        );

        surface.text(
            (layout.files_x + 9) as usize,
            (layout.files_y + 3) as usize,
            "Files",
            TEXT_BLACK,
            1,
        );

        // ----------------------------------------------------
        // Sunken clock well.
        // ----------------------------------------------------

        let (
            tray_x,
            tray_y,
            tray_width,
            tray_height,
        ) =
            layout.tray_rect();

        surface.rect(
            tray_x,
            tray_y,
            tray_width,
            tray_height,
            FACE,
            0xFF,
        );

        draw_bevel(
            surface,
            tray_x,
            tray_y,
            tray_width,
            tray_height,
            false,
        );

        let clock_bytes =
            clock_text();

        let clock =
            core::str::from_utf8(
                &clock_bytes,
            )
            .unwrap_or("00:00");

        let clock_width =
            text_width(
                clock,
                1,
            );

        surface.text(
            (tray_x
                + (tray_width
                    .saturating_sub(
                        clock_width,
                    )) as i64
                    / 2) as usize,
            (tray_y + 3) as usize,
            clock,
            TEXT_BLACK,
            1,
        );
    }

    // ========================================================
    // Start menu
    // ========================================================

    /// Draw the open Start menu above the taskbar.
    ///
    /// Windows 98 layout: a vertical gradient banner with the rotated
    /// system name down the left edge, and one icon plus label per
    /// program, with the flat navy highlight under the pointer.
    pub fn draw_start_menu(
        &mut self,
        surface: &mut Surface,
        mouse_x: i64,
        mouse_y: i64,
    ) {
        let layout =
            self.taskbar_layout();

        let (x, y, width, height) =
            layout.start_menu_rect();

        // ----------------------------------------------------
        // Panel
        // ----------------------------------------------------

        surface.rect(
            x,
            y,
            width,
            height,
            FACE,
            0xFF,
        );

        draw_bevel(
            surface,
            x,
            y,
            width,
            height,
            true,
        );

        // ----------------------------------------------------
        // Vertical banner
        // ----------------------------------------------------

        let sidebar_x =
            x + 2;

        let sidebar_y =
            y + 2;

        let sidebar_height =
            height.saturating_sub(4) as i64;

        for row in 0..sidebar_height {
            let t =
                (row * 255
                    / sidebar_height.max(1)) as u32;

            surface.row(
                sidebar_x,
                sidebar_y + row,
                START_MENU_SIDEBAR_WIDTH as usize,
                mix(
                    SIDEBAR_TOP,
                    SIDEBAR_BOTTOM,
                    t,
                ),
                0xFF,
            );
        }

        // The name reads bottom to top, like the Windows 98 banner.
        draw_sidebar_text(
            surface,
            sidebar_x + START_MENU_SIDEBAR_WIDTH - 6,
            sidebar_y + sidebar_height - 10,
            "RheniumOS",
        );

        // ----------------------------------------------------
        // Program entries
        // ----------------------------------------------------

        let mut item_y =
            y + START_MENU_PADDING;

        let item_left =
            x + START_MENU_SIDEBAR_WIDTH;

        let item_width =
            width
                - START_MENU_SIDEBAR_WIDTH as usize;

        for (index, label) in
            START_MENU_ITEMS.iter().enumerate()
        {
            let hovered =
                mouse_x >= item_left
                    && mouse_x < x + width as i64
                    && mouse_y >= item_y
                    && mouse_y
                        < item_y
                            + START_MENU_ITEM_HEIGHT;

            if hovered {
                surface.rect(
                    item_left,
                    item_y,
                    item_width,
                    START_MENU_ITEM_HEIGHT as usize,
                    TITLE_ACTIVE_START,
                    0xFF,
                );
            }

            let icon_x =
                item_left + 6;

            let icon_y =
                item_y
                    + (START_MENU_ITEM_HEIGHT
                        - START_MENU_ICON_SIZE)
                        / 2;

            draw_menu_icon(
                surface,
                index,
                icon_x,
                icon_y,
            );

            surface.text(
                (icon_x + START_MENU_ICON_SIZE + 8) as usize,
                (item_y + 8) as usize,
                label,
                if hovered {
                    TEXT_WHITE
                } else {
                    TEXT_BLACK
                },
                1,
            );

            item_y +=
                START_MENU_ITEM_HEIGHT;
        }
    }

    // ========================================================
    // Window frame
    // ========================================================

    /// Screen space taken by a window's frame, which is the content
    /// rect plus the title bar above it.
    pub fn frame_rect(
        window: &Window,
    ) -> (i64, i64, usize, usize) {
        (
            window.x as i64,
            window.y as i64 - TITLE_BAR_HEIGHT,
            window.width,
            window.height + TITLE_BAR_HEIGHT as usize,
        )
    }

    /// Classic rectangular windows do not inset their content.
    pub fn content_row_inset(
        _window: &Window,
        _screen_y: i64,
    ) -> i64 {
        0
    }

    /// Whether a screen pixel belongs to a window's frame.
    pub fn frame_contains(
        window: &Window,
        x: i64,
        y: i64,
    ) -> bool {
        let (
            frame_x,
            frame_y,
            frame_width,
            frame_height,
        ) =
            Self::frame_rect(
                window,
            );

        x >= frame_x
            && y >= frame_y
            && x < frame_x + frame_width as i64
            && y < frame_y + frame_height as i64
    }

    /// Whether a screen point is inside a window's title bar.
    pub fn title_bar_contains(
        window: &Window,
        x: i64,
        y: i64,
    ) -> bool {
        let (
            frame_x,
            frame_y,
            frame_width,
            _,
        ) =
            Self::frame_rect(
                window,
            );

        x >= frame_x + FRAME_BORDER
            && x < frame_x + frame_width as i64 - FRAME_BORDER
            && y >= frame_y + FRAME_BORDER
            && y < frame_y + TITLE_BAR_HEIGHT
    }

    fn control_rect(
        window: &Window,
        light: TrafficLight,
    ) -> (i64, i64, usize, usize) {
        let (
            frame_x,
            frame_y,
            frame_width,
            _,
        ) =
            Self::frame_rect(
                window,
            );

        let title_y =
            frame_y + FRAME_BORDER;

        let y =
            title_y
                + (TITLE_BAR_INNER_HEIGHT
                    - CONTROL_HEIGHT)
                    / 2;

        // Close sits nearest the right edge; minimize is leftmost.
        let close_x =
            frame_x
                + frame_width as i64
                - FRAME_BORDER
                - CONTROL_GAP
                - CONTROL_WIDTH;

        let offset =
            match light {
                TrafficLight::Close => 0,
                TrafficLight::Zoom => 1,
                TrafficLight::Minimize => 2,
            };

        (
            close_x
                - offset
                    * (CONTROL_WIDTH
                        + CONTROL_GAP),
            y,
            CONTROL_WIDTH as usize,
            CONTROL_HEIGHT as usize,
        )
    }

    /// Center of one window control, in screen coordinates.
    pub fn traffic_light_center(
        window: &Window,
        light: TrafficLight,
    ) -> (i64, i64) {
        let (x, y, width, height) =
            Self::control_rect(
                window,
                light,
            );

        (
            x + width as i64 / 2,
            y + height as i64 / 2,
        )
    }

    /// Which window control, if any, lies under a screen point.
    pub fn traffic_light_at(
        window: &Window,
        x: i64,
        y: i64,
    ) -> Option<TrafficLight> {
        for light in [
            TrafficLight::Close,
            TrafficLight::Minimize,
            TrafficLight::Zoom,
        ] {
            let (
                button_x,
                button_y,
                width,
                height,
            ) =
                Self::control_rect(
                    window,
                    light,
                );

            if x >= button_x
                && x < button_x + width as i64
                && y >= button_y
                && y < button_y + height as i64
            {
                return Some(light);
            }
        }

        None
    }

    /// Frame background, raised border and title bar backing.
    ///
    /// Drawn before the window's content so the compositor can
    /// paint the content on top of it.
    pub fn draw_window_backdrop(
        &self,
        surface: &mut Surface,
        window: &Window,
    ) {
        let (
            frame_x,
            frame_y,
            frame_width,
            frame_height,
        ) =
            Self::frame_rect(
                window,
            );

        surface.rect(
            frame_x,
            frame_y,
            frame_width,
            frame_height,
            FACE,
            0xFF,
        );

        draw_bevel(
            surface,
            frame_x,
            frame_y,
            frame_width,
            frame_height,
            true,
        );
    }

    /// Title bar, window buttons, title text and the beveled border
    /// around the content.
    ///
    /// Drawn after the window's content.
    pub fn draw_window_title_bar(
        &self,
        surface: &mut Surface,
        window: &Window,
        focused: bool,
        _hovered_light: Option<TrafficLight>,
        _show_controls: bool,
    ) {
        let (
            frame_x,
            frame_y,
            frame_width,
            _,
        ) =
            Self::frame_rect(
                window,
            );

        let title_x =
            frame_x + FRAME_BORDER;

        let title_y =
            frame_y + FRAME_BORDER;

        let title_width =
            frame_width
                .saturating_sub(
                    2 * FRAME_BORDER as usize,
                );

        // ----------------------------------------------------
        // Title bar.
        // ----------------------------------------------------

        if focused {
            for row in 0..TITLE_BAR_INNER_HEIGHT {
                let t =
                    (row * 255
                        / TITLE_BAR_INNER_HEIGHT
                            .max(1)) as u32;

                surface.row(
                    title_x,
                    title_y + row,
                    title_width,
                    mix(
                        TITLE_ACTIVE_START,
                        TITLE_ACTIVE_END,
                        t,
                    ),
                    0xFF,
                );
            }
        } else {
            surface.rect(
                title_x,
                title_y,
                title_width,
                TITLE_BAR_INNER_HEIGHT as usize,
                TITLE_INACTIVE,
                0xFF,
            );
        }

        // ----------------------------------------------------
        // Window buttons: minimize, maximize, close.
        // ----------------------------------------------------

        for light in [
            TrafficLight::Minimize,
            TrafficLight::Zoom,
            TrafficLight::Close,
        ] {
            let (
                button_x,
                button_y,
                width,
                height,
            ) =
                Self::control_rect(
                    window,
                    light,
                );

            draw_button(
                surface,
                button_x,
                button_y,
                width,
                height,
                true,
            );

            draw_control_glyph(
                surface,
                light,
                button_x,
                button_y,
                width,
                height,
            );
        }

        // ----------------------------------------------------
        // Title text.
        // ----------------------------------------------------

        let title =
            if window.title.is_empty() {
                "RheniumOS"
            } else {
                window.title()
            };

        surface.text(
            (title_x + 4).max(0) as usize,
            (title_y + 1).max(0) as usize,
            title,
            if focused {
                TEXT_WHITE
            } else {
                TEXT_INACTIVE
            },
            1,
        );

        // ----------------------------------------------------
        // Bevel around the content, drawn over the content edge.
        // ----------------------------------------------------

        if frame_width > 8
            && window.height > 6
        {
            let bottom =
                window.y as i64
                    + window.height as i64;

            // Gray strips first.
            surface.rect(
                frame_x,
                window.y as i64,
                FRAME_BORDER as usize,
                window.height,
                FACE,
                0xFF,
            );

            surface.rect(
                frame_x + frame_width as i64
                    - FRAME_BORDER,
                window.y as i64,
                FRAME_BORDER as usize,
                window.height,
                FACE,
                0xFF,
            );

            surface.rect(
                frame_x,
                bottom - FRAME_BORDER,
                frame_width,
                FRAME_BORDER as usize,
                FACE,
                0xFF,
            );

            // Outer highlight on the left, shadow on the right.
            surface.rect(
                frame_x,
                window.y as i64,
                1,
                window.height,
                WHITE,
                0xFF,
            );

            surface.rect(
                frame_x + 1,
                window.y as i64,
                1,
                window.height,
                FACE_LIGHT,
                0xFF,
            );

            surface.rect(
                frame_x + frame_width as i64 - 1,
                window.y as i64,
                1,
                window.height,
                DARK,
                0xFF,
            );

            surface.rect(
                frame_x + frame_width as i64 - 2,
                window.y as i64,
                1,
                window.height,
                SHADOW,
                0xFF,
            );

            // Bottom shadow finishes the raised border.
            surface.row(
                frame_x,
                bottom - 1,
                frame_width,
                DARK,
                0xFF,
            );

            surface.row(
                frame_x,
                bottom - 2,
                frame_width,
                SHADOW,
                0xFF,
            );
        }
    }
}

// ============================================================
// Window state shown in the taskbar
// ============================================================

pub struct TaskButtonState<'a> {
    pub title: &'a str,
    pub minimized: bool,
}

// ============================================================
// Taskbar buttons
// ============================================================

fn draw_button(
    surface: &mut Surface,
    x: i64,
    y: i64,
    width: usize,
    height: usize,
    raised: bool,
) {
    surface.rect(
        x,
        y,
        width,
        height,
        FACE,
        0xFF,
    );

    draw_bevel(
        surface,
        x,
        y,
        width,
        height,
        raised,
    );
}

/// Classic two pixel 3D bevel: white/light on top and left,
/// black/shadow on the bottom and right, inverted when sunken.
fn draw_bevel(
    surface: &mut Surface,
    x: i64,
    y: i64,
    width: usize,
    height: usize,
    raised: bool,
) {
    if width < 2 || height < 2 {
        return;
    }

    let (
        outer_light,
        inner_light,
        outer_dark,
        inner_dark,
    ) =
        if raised {
            (
                WHITE,
                FACE_LIGHT,
                DARK,
                SHADOW,
            )
        } else {
            (
                SHADOW,
                DARK,
                WHITE,
                FACE_LIGHT,
            )
        };

    let width_i64 =
        width as i64;

    let height_i64 =
        height as i64;

    // Outer ring.
    surface.row(
        x,
        y,
        width,
        outer_light,
        0xFF,
    );

    surface.rect(
        x,
        y,
        1,
        height,
        outer_light,
        0xFF,
    );

    surface.row(
        x,
        y + height_i64 - 1,
        width,
        outer_dark,
        0xFF,
    );

    surface.rect(
        x + width_i64 - 1,
        y,
        1,
        height,
        outer_dark,
        0xFF,
    );

    if width < 4 || height < 4 {
        return;
    }

    // Inner ring.
    surface.row(
        x + 1,
        y + 1,
        width - 2,
        inner_light,
        0xFF,
    );

    surface.rect(
        x + 1,
        y + 1,
        1,
        height - 2,
        inner_light,
        0xFF,
    );

    surface.row(
        x + 1,
        y + height_i64 - 2,
        width - 2,
        inner_dark,
        0xFF,
    );

    surface.rect(
        x + width_i64 - 2,
        y + 1,
        1,
        height - 2,
        inner_dark,
        0xFF,
    );
}

fn draw_flag(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    let block =
        4usize;

    let colors = [
        FLAG_RED,
        FLAG_GREEN,
        FLAG_BLUE,
        FLAG_YELLOW,
    ];

    for (index, color) in
        colors.into_iter().enumerate()
    {
        let column =
            (index % 2) as i64;

        let row =
            (index / 2) as i64;

        surface.rect(
            x + column * block as i64,
            y + row * block as i64,
            block,
            block,
            color,
            0xFF,
        );
    }
}

fn draw_control_glyph(
    surface: &mut Surface,
    light: TrafficLight,
    button_x: i64,
    button_y: i64,
    width: usize,
    height: usize,
) {
    let center_x =
        button_x + width as i64 / 2;

    let center_y =
        button_y + height as i64 / 2;

    match light {
        // Minimize: a short bar near the button's baseline.
        TrafficLight::Minimize => {
            surface.rect(
                center_x - 3,
                center_y + 2,
                7,
                2,
                DARK,
                0xFF,
            );
        }

        // Maximize: an outlined box with a heavier title line.
        TrafficLight::Zoom => {
            let box_width =
                9usize;

            let box_height =
                8usize;

            let left =
                center_x - box_width as i64 / 2;

            let top =
                center_y - box_height as i64 / 2;

            surface.row(
                left,
                top,
                box_width,
                DARK,
                0xFF,
            );

            surface.rect(
                left,
                top,
                1,
                box_height,
                DARK,
                0xFF,
            );

            surface.rect(
                left + box_width as i64 - 1,
                top,
                1,
                box_height,
                DARK,
                0xFF,
            );

            surface.row(
                left,
                top + box_height as i64 - 1,
                box_width,
                DARK,
                0xFF,
            );

            surface.row(
                left + 1,
                top + 2,
                box_width - 2,
                DARK,
                0xFF,
            );
        }

        // Close: a compact cross.
        TrafficLight::Close => {
            for step in 0..6 {
                surface.rect(
                    center_x - 3 + step,
                    center_y - 3 + step,
                    2,
                    2,
                    DARK,
                    0xFF,
                );

                surface.rect(
                    center_x - 3 + step,
                    center_y + 3 - step,
                    2,
                    2,
                    DARK,
                    0xFF,
                );
            }
        }
    }
}

// ============================================================
// Start menu banner text
// ============================================================
//
// The system name in the banner is rotated a quarter turn: the
// glyph bitmaps come straight from the font rasterizer, so each
// covered pixel is placed one step further up the banner and its
// rows run out to the left of the vertical baseline.

fn draw_sidebar_text(
    surface: &mut Surface,
    baseline_x: i64,
    bottom_y: i64,
    text: &str,
) {
    let pixel_size =
        13.0f32;

    let mut cursor =
        bottom_y as f32;

    for character in text.chars() {
        let advance =
            crate::font::advance(
                character,
                pixel_size,
            )
            .max(1.0);

        if let Some((
            metrics,
            bitmap,
        )) = crate::font::rasterize(
            character,
            pixel_size,
        ) {
            for glyph_y in 0..metrics.height {
                let x =
                    baseline_x
                        + metrics.offset_y as i64
                        + glyph_y as i64;

                for glyph_x in 0..metrics.width {
                    let coverage =
                        bitmap[glyph_y * metrics.width + glyph_x];

                    if coverage == 0 {
                        continue;
                    }

                    let y =
                        cursor as i64
                            - metrics.offset_x as i64
                            - glyph_x as i64;

                    surface.put(x, y, WHITE, coverage);

                    // A second pass one pixel across fakes bold.
                    surface.put(x + 1, y, WHITE, coverage);
                }
            }
        }

        cursor -= advance;
    }
}

// ============================================================
// Start menu icons
// ============================================================
//
// Small 26x26 illustrations in the spirit of the Windows 98 set:
// a monitor with a prompt, a folder and a lined notepad page.

fn draw_menu_icon(
    surface: &mut Surface,
    index: usize,
    x: i64,
    y: i64,
) {
    match index {
        0 => draw_terminal_icon(surface, x, y),

        1 => draw_folder_icon(surface, x, y),

        2 => draw_notepad_icon(surface, x, y),

        3 => draw_tetris_icon(surface, x, y),

        4 => draw_pictures_icon(surface, x, y),

        5 => draw_control_panel_icon(surface, x, y),

        6 => draw_system_info_icon(surface, x, y),

        7 => draw_usb_icon(surface, x, y),

        _ => draw_boot_log_icon(surface, x, y),
    }
}

/// A USB plug, standing in for the USB Debug application.
fn draw_usb_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Cable.
    surface.rect(
        x + 9,
        y + 8,
        8,
        4,
        0x505060,
        0xFF,
    );

    // Plug body.
    surface.rect(
        x + 3,
        y + 6,
        8,
        8,
        0xD8D8E4,
        0xFF,
    );

    draw_bevel(
        surface,
        x + 3,
        y + 6,
        8,
        8,
        true,
    );

    // Two contacts.
    surface.rect(
        x + 5,
        y + 8,
        2,
        4,
        0x202020,
        0xFF,
    );

    surface.rect(
        x + 9,
        y + 8,
        2,
        4,
        0x202020,
        0xFF,
    );

    // Connector tail.
    surface.rect(
        x + 14,
        y + 9,
        8,
        2,
        0x9090A0,
        0xFF,
    );

    surface.rect(
        x + 20,
        y + 6,
        4,
        8,
        0x505060,
        0xFF,
    );

    // Status lights.
    surface.rect(
        x + 5,
        y + 17,
        3,
        3,
        0x30C040,
        0xFF,
    );

    surface.rect(
        x + 10,
        y + 17,
        3,
        3,
        0xE0B020,
        0xFF,
    );

    surface.rect(
        x + 15,
        y + 17,
        3,
        3,
        0xE04848,
        0xFF,
    );
}

/// A lined page with a scroll bar, standing in for the Boot Log.
fn draw_boot_log_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Page.
    surface.rect(
        x + 3,
        y + 2,
        17,
        22,
        0xF0F0F4,
        0xFF,
    );

    draw_bevel(
        surface,
        x + 3,
        y + 2,
        17,
        22,
        true,
    );

    // Text lines.
    for row in 0..6 {
        surface.rect(
            x + 6,
            y + 5 + row * 3,
            10,
            1,
            0x505060,
            0xFF,
        );
    }

    // Scroll bar.
    surface.rect(
        x + 22,
        y + 2,
        3,
        22,
        0xD8D8E4,
        0xFF,
    );

    surface.rect(
        x + 22,
        y + 4,
        3,
        9,
        0x2A5BD7,
        0xFF,
    );
}

/// A monitor showing an information mark, standing in for the
/// System Info application.
fn draw_system_info_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Monitor body.
    surface.rect(
        x + 1,
        y + 2,
        24,
        18,
        0xD8D8E4,
        0xFF,
    );

    draw_bevel(
        surface,
        x + 1,
        y + 2,
        24,
        18,
        true,
    );

    // Screen.
    surface.rect(
        x + 4,
        y + 5,
        18,
        11,
        0x1C3A78,
        0xFF,
    );

    // Information mark: dot over a stem.
    surface.rect(
        x + 12,
        y + 7,
        2,
        2,
        0xFFFFFF,
        0xFF,
    );

    surface.rect(
        x + 12,
        y + 10,
        2,
        4,
        0xFFFFFF,
        0xFF,
    );

    // Stand.
    surface.rect(
        x + 9,
        y + 20,
        8,
        2,
        0x9090A0,
        0xFF,
    );

    surface.rect(
        x + 6,
        y + 22,
        14,
        2,
        0xD8D8E4,
        0xFF,
    );
}

/// A small display panel with a title strip, colour swatches and a
/// slider, standing in for the Control Panel.
fn draw_control_panel_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Face plate.
    surface.rect(
        x + 2,
        y + 3,
        22,
        20,
        0xD8D8E4,
        0xFF,
    );

    draw_bevel(
        surface,
        x + 2,
        y + 3,
        22,
        20,
        true,
    );

    // Title strip.
    surface.rect(
        x + 5,
        y + 6,
        16,
        4,
        0x2E4A8C,
        0xFF,
    );

    // Colour swatches.
    surface.rect(
        x + 5,
        y + 12,
        4,
        4,
        0xC03030,
        0xFF,
    );

    surface.rect(
        x + 11,
        y + 12,
        4,
        4,
        0x30A050,
        0xFF,
    );

    surface.rect(
        x + 17,
        y + 12,
        4,
        4,
        0x3A6AD0,
        0xFF,
    );

    // Slider track and knob.
    surface.rect(
        x + 5,
        y + 19,
        16,
        2,
        0x9090A0,
        0xFF,
    );

    surface.rect(
        x + 13,
        y + 18,
        3,
        4,
        0x303038,
        0xFF,
    );
}

fn draw_pictures_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Page.
    surface.rect(
        x + 3,
        y + 1,
        20,
        24,
        WHITE,
        0xFF,
    );

    draw_bevel(
        surface,
        x + 3,
        y + 1,
        20,
        24,
        true,
    );

    // Sky.
    surface.rect(
        x + 5,
        y + 3,
        16,
        20,
        0x59A7E0,
        0xFF,
    );

    // Sun.
    surface.rect(
        x + 7,
        y + 5,
        4,
        4,
        0xF7D34C,
        0xFF,
    );

    // Hills: two stepped triangles.
    for step in 0..7 {
        surface.row(
            x + 5 + step,
            y + 15 - step,
            (16 - 2 * step) as usize,
            0x2E9E3C,
            0xFF,
        );
    }

    surface.rect(
        x + 5,
        y + 16,
        16,
        7,
        0x2E9E3C,
        0xFF,
    );

    // Path.
    surface.rect(
        x + 11,
        y + 19,
        4,
        4,
        0xD8C08A,
        0xFF,
    );
}

fn draw_terminal_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Monitor bezel.
    surface.rect(
        x,
        y + 2,
        26,
        20,
        FACE_LIGHT,
        0xFF,
    );

    draw_bevel(
        surface,
        x,
        y + 2,
        26,
        20,
        true,
    );

    // Screen.
    surface.rect(
        x + 3,
        y + 5,
        20,
        14,
        0x101010,
        0xFF,
    );

    // Prompt ">".
    surface.rect(
        x + 6,
        y + 7,
        2,
        2,
        0xE8E8E8,
        0xFF,
    );

    surface.rect(
        x + 7,
        y + 8,
        2,
        2,
        0xE8E8E8,
        0xFF,
    );

    surface.rect(
        x + 6,
        y + 9,
        2,
        2,
        0xE8E8E8,
        0xFF,
    );

    // Cursor.
    surface.rect(
        x + 11,
        y + 11,
        6,
        2,
        0xE8E8E8,
        0xFF,
    );

    // Stand.
    surface.rect(
        x + 8,
        y + 22,
        10,
        3,
        SHADOW,
        0xFF,
    );

    surface.rect(
        x + 5,
        y + 24,
        16,
        2,
        FACE,
        0xFF,
    );
}

fn draw_folder_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Tab.
    surface.rect(
        x + 1,
        y + 3,
        11,
        5,
        FOLDER_TAB,
        0xFF,
    );

    // Body.
    surface.rect(
        x + 1,
        y + 7,
        24,
        17,
        FOLDER,
        0xFF,
    );

    // Top edge catches the light.
    surface.row(
        x + 1,
        y + 7,
        24,
        FOLDER_LIGHT,
        0xFF,
    );

    // Shadow down the right and along the bottom.
    surface.rect(
        x + 24,
        y + 8,
        1,
        16,
        FOLDER_DARK,
        0xFF,
    );

    surface.row(
        x + 1,
        y + 23,
        24,
        FOLDER_DARK,
        0xFF,
    );
}

fn draw_notepad_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Page.
    surface.rect(
        x + 4,
        y + 1,
        18,
        24,
        WHITE,
        0xFF,
    );

    // Edge shadow.
    surface.row(
        x + 4,
        y + 1,
        18,
        SHADOW,
        0xFF,
    );

    surface.rect(
        x + 21,
        y + 1,
        1,
        24,
        SHADOW,
        0xFF,
    );

    // Ruled lines.
    for line in 0..4 {
        surface.row(
            x + 7,
            y + 7 + line * 4,
            12,
            0x2A5BD7,
            0xFF,
        );
    }
}

fn draw_tetris_icon(
    surface: &mut Surface,
    x: i64,
    y: i64,
) {
    // Sunken playing field.
    surface.rect(
        x + 1,
        y + 2,
        24,
        22,
        0x10,
        0xFF,
    );

    draw_bevel(
        surface,
        x + 1,
        y + 2,
        24,
        22,
        false,
    );

    // Two tetrominoes resting on the floor of the field.
    let block =
        4i64;

    let origin_x =
        x + 4;

    let origin_y =
        y + 6;

    let cyan =
        0x28C8E0u32;

    let yellow =
        0xF0C028u32;

    for (col, row) in [
        (0, 0),
        (0, 1),
        (1, 1),
        (2, 1),
        (2, 2),
        (3, 2),
    ] {
        let color =
            if col >= 2 {
                yellow
            } else {
                cyan
            };

        surface.rect(
            origin_x + col * block,
            origin_y + row * block,
            block as usize,
            block as usize,
            color,
            0xFF,
        );
    }
}

// ============================================================
// Helpers
// ============================================================

/// Truncate a label to fit a pixel width, keeping char boundaries.
fn fit_text(
    text: &str,
    max_width: usize,
) -> &str {
    if text_width(
        text,
        1,
    ) <= max_width
    {
        return text;
    }

    let mut end =
        0usize;

    for (index, character)
    in text.char_indices()
    {
        let next =
            index + character.len_utf8();

        if text_width(
            &text[..next],
            1,
        ) > max_width
        {
            break;
        }

        end = next;
    }

    &text[..end]
}

/// Clock for the tray: hours and minutes since boot.
fn clock_text() -> [u8; 5] {
    let seconds =
        crate::timer::ticks()
            / crate::timer::TICK_HZ;

    let total_minutes =
        seconds / 60;

    let hours =
        (total_minutes / 60) % 24;

    let minutes =
        total_minutes % 60;

    const DIGITS: &[u8; 10] =
        b"0123456789";

    let mut buffer =
        *b"00:00";

    buffer[0] =
        DIGITS[(hours / 10) as usize];

    buffer[1] =
        DIGITS[(hours % 10) as usize];

    buffer[3] =
        DIGITS[(minutes / 10) as usize];

    buffer[4] =
        DIGITS[(minutes % 10) as usize];

    buffer
}

/// Linear interpolation between two packed colors, `t` from 0 to 255.
fn mix(
    start: u32,
    end: u32,
    t: u32,
) -> u32 {
    let t =
        t.min(255);

    let lerp =
        |start: u32, end: u32| -> u32 {
            (start as i64
                + (end as i64 - start as i64)
                    * t as i64
                    / 255)
                .clamp(0, 255) as u32
        };

    (lerp(
        (start >> 16) & 0xFF,
        (end >> 16) & 0xFF,
    ) << 16)
        | (lerp(
            (start >> 8) & 0xFF,
            (end >> 8) & 0xFF,
        ) << 8)
        | lerp(
            start & 0xFF,
            end & 0xFF,
        )
}

// ============================================================
// Wallpaper
// ============================================================
//
// The classic flat teal desktop, with a faint dither so large
// areas do not band on 8-bit-per-channel displays.

fn build_wallpaper(
    width: usize,
    height: usize,
) -> Vec<u32> {
    let count =
        width.saturating_mul(height);

    let mut wallpaper =
        Vec::with_capacity(count);

    for y in 0..height {
        for x in 0..width {
            let noise =
                (((x as u32)
                    .wrapping_mul(0x9E37_79B1)
                    ^ (y as u32)
                        .wrapping_mul(0x85EB_CA6B))
                    >> 29
                    & 1) as u32;

            wallpaper.push(
                (DESKTOP_COLOR & 0x00F0_F0F0)
                    | noise,
            );
        }
    }

    wallpaper
}
