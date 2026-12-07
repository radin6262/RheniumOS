use crate::syscalls;

// ============================================================
// Dimensions
// ============================================================

#[derive(Clone, Copy)]
pub struct Dimensions {
    pub width: usize,
    pub height: usize,
}

impl Dimensions {
    pub const fn new(
        width: usize,
        height: usize,
    ) -> Self {
        Self {
            width,
            height,
        }
    }
}

// ============================================================
// Position
// ============================================================

#[derive(Clone, Copy)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

impl Position {
    pub const fn new(
        x: i32,
        y: i32,
    ) -> Self {
        Self {
            x,
            y,
        }
    }
}

// ============================================================
// Color
// ============================================================

#[derive(Clone, Copy)]
pub struct Color(
    pub u32,
);

impl Color {
    pub const BLACK: Self =
        Self(0xFF000000);

    pub const WHITE: Self =
        Self(0xFFFFFFFF);

    pub const RED: Self =
        Self(0xFFFF0000);

    pub const GREEN: Self =
        Self(0xFF00FF00);

    pub const BLUE: Self =
        Self(0xFF0000FF);

    pub const YELLOW: Self =
        Self(0xFFFFFF00);

    pub const CYAN: Self =
        Self(0xFF00FFFF);

    pub const MAGENTA: Self =
        Self(0xFFFF00FF);

    pub const GRAY: Self =
        Self(0xFF808080);

    pub const DARK_GRAY: Self =
        Self(0xFF202020);

    pub const LIGHT_GRAY: Self =
        Self(0xFFD0D0D0);

    pub const ORANGE: Self =
        Self(0xFFFF8800);

    pub const PURPLE: Self =
        Self(0xFF8000FF);

    pub const PINK: Self =
        Self(0xFFFF69B4);

    pub const BROWN: Self =
        Self(0xFF8B4513);

    pub const TRANSPARENT: Self =
        Self(0x00000000);

    pub const fn rgb(
        red: u8,
        green: u8,
        blue: u8,
    ) -> Self {
        Self(
            0xFF000000
                | ((red as u32) << 16)
                | ((green as u32) << 8)
                | blue as u32,
        )
    }

    pub const fn rgba(
        red: u8,
        green: u8,
        blue: u8,
        alpha: u8,
    ) -> Self {
        Self(
            ((alpha as u32) << 24)
                | ((red as u32) << 16)
                | ((green as u32) << 8)
                | blue as u32,
        )
    }

    pub const fn value(
        self,
    ) -> u32 {
        self.0
    }
}

// ============================================================
// Window
// ============================================================
//
// A window owns a shared pixel buffer: the kernel allocates it and
// maps the very same physical pages into this application's
// address space.
//
// Every drawing call, text included, writes that memory directly.
// The font rasterizer lives in this SDK and reads its faces from
// the boot RAM disk, so no text syscall is involved.
//
// ============================================================

pub struct Window {
    id: u64,
    position: Position,
    dimensions: Dimensions,

    /// Shared pixel buffer, `width * height` pixels in
    /// 0xAARRGGBB layout.
    ///
    /// Empty when the kernel could not map a buffer for this
    /// window.
    buffer: &'static mut [u32],
}

impl Window {
    // --------------------------------------------------------
    // Creation
    // --------------------------------------------------------

    pub fn create(
        position: Position,
        dimensions: Dimensions,
    ) -> Self {
        let id =
            syscalls::create_window(
                position.x,
                position.y,
                dimensions.width,
                dimensions.height,
            );

        let buffer =
            Self::map_shared_buffer(
                id,
                dimensions,
            );

        if id != 0
            && buffer.is_empty()
        {
            syscalls::stdout(
                "RheniumSDK: window has no shared pixel buffer!\n",
            );
        }

        Self {
            id,
            position,
            dimensions,
            buffer,
        }
    }

    // --------------------------------------------------------
    // Shared buffer mapping
    // --------------------------------------------------------

    fn map_shared_buffer(
        id: u64,
        dimensions: Dimensions,
    ) -> &'static mut [u32] {
        if id == 0 {
            return &mut [];
        }

        let address =
            syscalls::window_buffer(
                id,
            );

        if address == 0 {
            return &mut [];
        }

        let pixel_count =
            dimensions
                .width
                .saturating_mul(
                    dimensions.height,
                );

        if pixel_count == 0 {
            return &mut [];
        }

        // The kernel mapped exactly these pixels as writable,
        // user accessible memory. The range is fixed for the
        // lifetime of the window.
        unsafe {
            core::slice::from_raw_parts_mut(
                address as *mut u32,
                pixel_count,
            )
        }
    }

    // --------------------------------------------------------
    // Information
    // --------------------------------------------------------

    pub fn id(
        &self,
    ) -> u64 {
        self.id
    }

    pub fn position(
        &self,
    ) -> Position {
        self.position
    }

    pub fn dimensions(
        &self,
    ) -> Dimensions {
        self.dimensions
    }

    pub fn width(
        &self,
    ) -> usize {
        self.dimensions.width
    }

    pub fn height(
        &self,
    ) -> usize {
        self.dimensions.height
    }

    // --------------------------------------------------------
    // Title
    // --------------------------------------------------------

    /// Set the title shown in the window's title bar and in the
    /// desktop menu bar.
    ///
    /// Returns `1` when the title was stored, `0` when the window
    /// is unknown or the title is longer than the kernel allows.
    pub fn set_title(
        &mut self,
        title: &str,
    ) -> u64 {
        syscalls::set_window_title(
            self.id,
            title,
        )
    }

    // --------------------------------------------------------
    // Shared buffer access
    // --------------------------------------------------------

    /// The window's shared pixel buffer, `width * height` pixels in
    /// 0xAARRGGBB layout.
    ///
    /// Empty when the kernel could not map a buffer for this
    /// window. In that case the drawing helpers below do nothing.
    pub fn buffer(
        &self,
    ) -> &[u32] {
        self.buffer
    }

    /// Mutable access to the window's shared pixel buffer.
    ///
    /// Writing pixels here draws straight into the window; no
    /// syscall is involved. Call `present()` afterwards to make the
    /// result appear on screen.
    pub fn buffer_mut(
        &mut self,
    ) -> &mut [u32] {
        self.buffer
    }

    /// Whether this window has a shared pixel buffer.
    pub fn has_buffer(
        &self,
    ) -> bool {
        !self.buffer.is_empty()
    }

    // --------------------------------------------------------
    // Drawing
    // --------------------------------------------------------

    /// Fill the complete window with `color`.
    pub fn fill(
        &mut self,
        color: Color,
    ) -> u64 {
        let width =
            self.dimensions.width;

        let height =
            self.dimensions.height;

        self.fill_rect(
            0,
            0,
            width,
            height,
            color,
        )
    }

    /// Fill a rectangle by writing into the shared pixel buffer.
    ///
    /// The rectangle is clipped to the window. Returns `1` when the
    /// write happened and `0` when the window has no buffer or the
    /// rectangle is empty.
    pub fn fill_rect(
        &mut self,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        color: Color,
    ) -> u64 {
        let window_width =
            self.dimensions.width;

        let window_height =
            self.dimensions.height;

        if self.buffer.len()
            != window_width
                .saturating_mul(
                    window_height,
                )
        {
            return 0;
        }

        if width == 0
            || height == 0
        {
            return 0;
        }

        if x >= window_width
            || y >= window_height
        {
            return 0;
        }

        let end_x =
            x.saturating_add(width)
                .min(window_width);

        let end_y =
            y.saturating_add(height)
                .min(window_height);

        let value =
            color.value();

        for row in y..end_y {
            let row_start =
                row * window_width;

            self.buffer[
                row_start + x
                    ..row_start + end_x
            ]
                .fill(value);
        }

        1
    }

    /// Draw a one pixel rectangle outline by writing into the shared
    /// pixel buffer.
    pub fn draw_rect(
        &mut self,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        color: Color,
    ) -> u64 {
        if width == 0
            || height == 0
        {
            return 0;
        }

        let mut drawn =
            0;

        // Top
        drawn |=
            self.fill_rect(
                x,
                y,
                width,
                1,
                color,
            );

        // Bottom
        drawn |=
            self.fill_rect(
                x,
                y.saturating_add(
                    height - 1,
                ),
                width,
                1,
                color,
            );

        // Left
        drawn |=
            self.fill_rect(
                x,
                y,
                1,
                height,
                color,
            );

        // Right
        drawn |=
            self.fill_rect(
                x.saturating_add(
                    width - 1,
                ),
                y,
                1,
                height,
                color,
            );

        drawn
    }

    /// Draw white text into the shared buffer.
    ///
    /// The glyphs are rasterized by the userspace font module, using
    /// the face selected on the RAM disk. Returns `1` when the text
    /// was drawn and `0` when the window has no shared buffer.
    pub fn draw_string(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        scale: usize,
    ) -> u64 {
        let expected =
            self.dimensions
                .width
                .saturating_mul(
                    self.dimensions.height,
                );

        if self.buffer.len()
            != expected
            || expected == 0
        {
            return 0;
        }

        crate::ui::font::draw_text(
            self.buffer,
            self.dimensions.width,
            self.dimensions.height,
            x,
            y,
            text,
            0xFFFF_FFFF,
            scale,
        );

        1
    }

    /// Width in pixels of `text` at the given scale, using the
    /// selected font.
    pub fn text_width(
        &self,
        text: &str,
        scale: usize,
    ) -> usize {
        crate::ui::font::text_width(
            text,
            scale,
        )
    }

    // --------------------------------------------------------
    // Present
    // --------------------------------------------------------

    pub fn present(
        &self,
    ) -> u64 {
        syscalls::flush_screen()
    }
}

// ============================================================
// Convenience creation function
// ============================================================

pub fn create(
    dimensions: Dimensions,
) -> Window {
    Window::create(
        Position::new(
            0,
            0,
        ),
        dimensions,
    )
}