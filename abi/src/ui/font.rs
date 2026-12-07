// ============================================================
// Userspace font rasterizer
// ============================================================
//
// Text inside application windows is rasterized here, in Ring 3,
// and blended straight into the window's shared pixel buffer.
//
// The font faces themselves live on the boot RAM disk:
//
//     FONTS/<NAME>.TTF   the TrueType files
//     FONT.CFG           the name of the selected file
//
// When FONT.CFG is missing (or names a font that cannot be read)
// the built-in default below is used.
//
// Everything is allocation free: the font bytes, the outlined
// glyphs and the glyph cache are static buffers.
//
// ============================================================

use core::cell::UnsafeCell;

use ttf_parser::{
    Face,
    GlyphId,
    OutlineBuilder,
};

use crate::syscalls;

// ============================================================
// Volume paths
// ============================================================

/// File that stores the selected font path.
pub const CONFIG_PATH: &[u8] = b"FONT.CFG";

/// Directory that holds the font files.
pub const FONT_DIR: &str = "FONTS";

/// Path used when no selection has been saved yet.
pub const DEFAULT_PATH: &[u8] = b"FONTS/CASCADIA.TTF";

// ============================================================
// Capacities
// ============================================================

const FONT_CAPACITY: usize = 512 * 1024;

const PATH_CAPACITY: usize = 96;

/// Latin-1 has 128 slots, exactly like the glyph cache.
const CACHE_SLOTS: usize = 128;

/// Largest glyph kept in the cache, in pixels.
const CACHE_MAX: usize = 32;

const CACHE_CELLS: usize = CACHE_MAX * CACHE_MAX;

/// Glyphs larger than the cache are rasterized into this scratch
/// buffer for one draw and then dropped.
const SCRATCH_MAX: usize = 64;

const SCRATCH_CELLS: usize = SCRATCH_MAX * SCRATCH_MAX;

/// Sections are stored flattened, so a curve becomes a handful of
/// line segments. 1024 covers every glyph in the bundled face.
const MAX_SEGMENTS: usize = 1024;

// ============================================================
// Storage cell
// ============================================================
//
// The whole SDK is single threaded, so a plain cell is enough to
// keep the mutable font state out of `static mut`.

struct Cell<T>(UnsafeCell<T>);

unsafe impl<T> Sync for Cell<T> {}

impl<T> Cell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    fn get(&self) -> *mut T {
        self.0.get()
    }
}

// ============================================================
// Glyph metrics
// ============================================================

/// Placement of one rasterized glyph.
///
/// `width` / `height` are the bitmap dimensions, `offset_x` /
/// `offset_y` move the bitmap from the pen position to the top-left
/// corner, and `advance_width` is how far the pen moves after it.
#[derive(Clone, Copy)]
pub struct GlyphMetrics {
    pub width: usize,
    pub height: usize,

    pub offset_x: i32,
    pub offset_y: i32,

    pub advance_width: f32,
}

impl GlyphMetrics {
    const EMPTY: Self = Self {
        width: 0,
        height: 0,
        offset_x: 0,
        offset_y: 0,
        advance_width: 0.0,
    };
}

// ============================================================
// Cached glyph
// ============================================================

#[derive(Clone, Copy)]
struct CachedGlyph {
    used: bool,

    pixel_size: f32,

    metrics: GlyphMetrics,

    bitmap: [u8; CACHE_CELLS],
}

impl CachedGlyph {
    const EMPTY: Self = Self {
        used: false,
        pixel_size: 0.0,
        metrics: GlyphMetrics::EMPTY,
        bitmap: [0; CACHE_CELLS],
    };
}

// ============================================================
// Outline
// ============================================================

#[derive(Clone, Copy)]
struct Segment {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Segment {
    const EMPTY: Self = Self {
        x0: 0.0,
        y0: 0.0,
        x1: 0.0,
        y1: 0.0,
    };
}

struct Outline {
    segments: [Segment; MAX_SEGMENTS],

    count: usize,

    current_x: f32,
    current_y: f32,
    start_x: f32,
    start_y: f32,
}

impl Outline {
    const fn new() -> Self {
        Self {
            segments: [Segment::EMPTY; MAX_SEGMENTS],
            count: 0,
            current_x: 0.0,
            current_y: 0.0,
            start_x: 0.0,
            start_y: 0.0,
        }
    }

    fn reset(&mut self) {
        self.count = 0;
        self.current_x = 0.0;
        self.current_y = 0.0;
        self.start_x = 0.0;
        self.start_y = 0.0;
    }

    fn push(&mut self, segment: Segment) {
        if self.count < MAX_SEGMENTS {
            self.segments[self.count] = segment;

            self.count += 1;
        }
    }

    fn push_line(&mut self, x: f32, y: f32) {
        self.push(Segment {
            x0: self.current_x,
            y0: self.current_y,
            x1: x,
            y1: y,
        });

        self.current_x = x;
        self.current_y = y;
    }

    fn close_path(&mut self) {
        if self.current_x != self.start_x
            || self.current_y != self.start_y
        {
            self.push(Segment {
                x0: self.current_x,
                y0: self.current_y,
                x1: self.start_x,
                y1: self.start_y,
            });
        }

        self.current_x = self.start_x;
        self.current_y = self.start_y;
    }

    fn flatten_quad(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    ) {
        const STEPS: usize = 8;

        let mut previous_x = x0;
        let mut previous_y = y0;

        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let inverse = 1.0 - t;

            let x = inverse * inverse * x0
                + 2.0 * inverse * t * x1
                + t * t * x2;

            let y = inverse * inverse * y0
                + 2.0 * inverse * t * y1
                + t * t * y2;

            self.push(Segment {
                x0: previous_x,
                y0: previous_y,
                x1: x,
                y1: y,
            });

            previous_x = x;
            previous_y = y;
        }

        self.current_x = x2;
        self.current_y = y2;
    }

    fn flatten_cubic(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        x3: f32,
        y3: f32,
    ) {
        const STEPS: usize = 12;

        let mut previous_x = x0;
        let mut previous_y = y0;

        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let inverse = 1.0 - t;

            let x = inverse * inverse * inverse * x0
                + 3.0 * inverse * inverse * t * x1
                + 3.0 * inverse * t * t * x2
                + t * t * t * x3;

            let y = inverse * inverse * inverse * y0
                + 3.0 * inverse * inverse * t * y1
                + 3.0 * inverse * t * t * y2
                + t * t * t * y3;

            self.push(Segment {
                x0: previous_x,
                y0: previous_y,
                x1: x,
                y1: y,
            });

            previous_x = x;
            previous_y = y;
        }

        self.current_x = x3;
        self.current_y = y3;
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.current_x != self.start_x
            || self.current_y != self.start_y
        {
            self.push(Segment {
                x0: self.current_x,
                y0: self.current_y,
                x1: self.start_x,
                y1: self.start_y,
            });
        }

        self.current_x = x;
        self.current_y = y;

        self.start_x = x;
        self.start_y = y;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push_line(x, y);
    }

    fn quad_to(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    ) {
        self.flatten_quad(
            self.current_x,
            self.current_y,
            x1,
            y1,
            x2,
            y2,
        );
    }

    fn curve_to(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        x3: f32,
        y3: f32,
    ) {
        self.flatten_cubic(
            self.current_x,
            self.current_y,
            x1,
            y1,
            x2,
            y2,
            x3,
            y3,
        );
    }

    fn close(&mut self) {
        self.close_path();
    }
}

// ============================================================
// Static storage
// ============================================================

struct FontState {
    face: Face<'static>,

    path: [u8; PATH_CAPACITY],
    path_length: usize,
}

/// Font file bytes read from the RAM disk.
static FONT_BYTES: Cell<[u8; FONT_CAPACITY]> =
    Cell::new([0; FONT_CAPACITY]);

/// The parsed, active face plus the path it came from.
static STATE: Cell<Option<FontState>> = Cell::new(None);

/// Path of the selected font, as last read or saved.
static SELECTED: Cell<([u8; PATH_CAPACITY], usize)> =
    Cell::new(([0; PATH_CAPACITY], 0));

/// Set once the volume has been consulted, so a missing font does
/// not cause a syscall on every drawn frame.
static TRIED: Cell<bool> = Cell::new(false);

/// One slot per Latin-1 code point.
static CACHE: Cell<[CachedGlyph; CACHE_SLOTS]> =
    Cell::new([CachedGlyph::EMPTY; CACHE_SLOTS]);

/// Flattened outline of the glyph being rasterized.
static OUTLINE: Cell<Outline> = Cell::new(Outline::new());

/// Oversized glyphs are rasterized here instead of the cache.
static SCRATCH: Cell<[u8; SCRATCH_CELLS]> =
    Cell::new([0; SCRATCH_CELLS]);

// ============================================================
// Static accessors
// ============================================================

fn state() -> Option<&'static mut FontState> {
    unsafe { (*STATE.get()).as_mut() }
}

fn cache() -> &'static mut [CachedGlyph; CACHE_SLOTS] {
    unsafe { &mut *CACHE.get() }
}

fn outline() -> &'static mut Outline {
    unsafe { &mut *OUTLINE.get() }
}

fn scratch() -> &'static mut [u8; SCRATCH_CELLS] {
    unsafe { &mut *SCRATCH.get() }
}

// ============================================================
// Float helpers
// ============================================================

fn floor_f32(value: f32) -> i32 {
    let integer = value as i32;

    if value < integer as f32 {
        integer - 1
    } else {
        integer
    }
}

fn ceil_f32(value: f32) -> i32 {
    let integer = value as i32;

    if value > integer as f32 {
        integer + 1
    } else {
        integer
    }
}

// ============================================================
// Metrics
// ============================================================

fn metrics_for(
    face: &Face<'static>,
    character: char,
    pixel_size: f32,
) -> Option<GlyphMetrics> {
    let glyph: GlyphId = face.glyph_index(character)?;

    let advance_units =
        face.glyph_hor_advance(glyph).unwrap_or(0);

    let units_per_em = face.units_per_em() as f32;

    let scale = pixel_size / units_per_em;

    let bounding_box = face.glyph_bounding_box(glyph)?;

    let width = ceil_f32(
        (bounding_box.x_max - bounding_box.x_min) as f32
            * scale,
    )
    .max(0) as usize;

    let height = ceil_f32(
        (bounding_box.y_max - bounding_box.y_min) as f32
            * scale,
    )
    .max(0) as usize;

    Some(GlyphMetrics {
        width,
        height,

        offset_x: floor_f32(
            bounding_box.x_min as f32 * scale,
        ),

        offset_y: -ceil_f32(
            bounding_box.y_max as f32 * scale,
        ),

        advance_width: advance_units as f32 * scale,
    })
}

// ============================================================
// Rasterization
// ============================================================

fn fill_bitmap(
    face: &Face<'static>,
    character: char,
    pixel_size: f32,
    metrics: GlyphMetrics,
    bitmap: &mut [u8],
) -> bool {
    let Some(glyph) = face.glyph_index(character) else {
        return false;
    };

    let Some(bounding_box) = face.glyph_bounding_box(glyph) else {
        return false;
    };

    let count = metrics.width * metrics.height;

    if bitmap.len() < count {
        return false;
    }

    let units_per_em = face.units_per_em() as f32;

    let scale = pixel_size / units_per_em;

    let outline = outline();

    outline.reset();

    if face
        .outline_glyph(glyph, outline)
        .is_none()
    {
        return false;
    }

    let segments = &outline.segments[..outline.count];

    const SAMPLES: usize = 4;

    let sample_count = (SAMPLES * SAMPLES) as u16;

    // Crossings of the current sub-scanline, filled once per sub-row: the
    // same horizontal ray is then shared by every pixel and sample on it.
    const MAX_CROSSINGS: usize = 64;

    let mut crossing_x = [0.0f32; MAX_CROSSINGS];

    let mut crossing_direction = [0i8; MAX_CROSSINGS];

    // Samples are accumulated per pixel row so every one of the four
    // sub-scanlines contributes to the final coverage.
    let mut row_coverage = [0u16; SCRATCH_MAX];

    for py in 0..metrics.height {
        for coverage in row_coverage[..metrics.width].iter_mut() {
            *coverage = 0;
        }

        for sy in 0..SAMPLES {
            let font_y = bounding_box.y_max as f32
                - (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32)
                    / scale;

            let mut crossing_count = 0usize;

            for segment in segments {
                let y0 = segment.y0;
                let y1 = segment.y1;

                if y0 == y1 {
                    continue;
                }

                let crosses =
                    (y0 <= font_y && y1 > font_y)
                        || (y0 > font_y && y1 <= font_y);

                if !crosses {
                    continue;
                }

                if crossing_count == MAX_CROSSINGS {
                    break;
                }

                crossing_x[crossing_count] = segment.x0
                    + (font_y - y0) * (segment.x1 - segment.x0)
                        / (y1 - y0);

                crossing_direction[crossing_count] =
                    if y1 > y0 { 1 } else { -1 };

                crossing_count += 1;
            }

            if crossing_count == 0 {
                continue;
            }

            if metrics.width > SCRATCH_MAX {
                return false;
            }

            for px in 0..metrics.width {
                let mut inside = 0u16;

                for sx in 0..SAMPLES {
                    let font_x = bounding_box.x_min as f32
                        + (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32)
                            / scale;

                    let mut winding = 0i32;

                    for index in 0..crossing_count {
                        if crossing_x[index] > font_x {
                            winding += crossing_direction[index] as i32;
                        }
                    }

                    if winding != 0 {
                        inside += 1;
                    }
                }

                row_coverage[px] += inside;
            }
        }

        for px in 0..metrics.width {
            let inside = row_coverage[px];

            if inside != 0 {
                bitmap[py * metrics.width + px] =
                    (inside * 255 / sample_count) as u8;
            }
        }
    }

    true
}

/// Coverage bitmap and its row stride for one character.
///
/// Small glyphs are cached per code point. Larger ones are
/// rasterized into the shared scratch buffer and only live until the
/// next call, which is enough for the single draw that needs them.
fn glyph_bitmap(
    character: char,
    pixel_size: f32,
) -> Option<(GlyphMetrics, &'static [u8])> {
    let code = character as u32;

    let state = state()?;

    let metrics = metrics_for(&state.face, character, pixel_size)?;

    if metrics.width == 0 || metrics.height == 0 {
        return Some((metrics, &[]));
    }

    if code < CACHE_SLOTS as u32
        && metrics.width <= CACHE_MAX
        && metrics.height <= CACHE_MAX
    {
        let cache = cache();

        let slot = &mut cache[code as usize];

        let stale = !slot.used
            || (slot.pixel_size - pixel_size).abs() > 0.01;

        if stale {
            let mut bitmap = [0u8; CACHE_CELLS];

            if !fill_bitmap(
                &state.face,
                character,
                pixel_size,
                metrics,
                &mut bitmap,
            ) {
                return None;
            }

            *slot = CachedGlyph {
                used: true,
                pixel_size,
                metrics,
                bitmap,
            };
        }

        let slot = &cache[code as usize];

        return Some((slot.metrics, &slot.bitmap[..]));
    }

    if metrics.width > SCRATCH_MAX || metrics.height > SCRATCH_MAX {
        return None;
    }

    let bitmap = scratch();

    if !fill_bitmap(
        &state.face,
        character,
        pixel_size,
        metrics,
        bitmap,
    ) {
        return None;
    }

    Some((metrics, &bitmap[..]))
}

// ============================================================
// Loading
// ============================================================

/// Trim a path read from the volume: whitespace and NULs at both
/// ends are dropped.
fn trim(bytes: &[u8]) -> &[u8] {
    let mut start = 0usize;
    let mut end = bytes.len();

    while start < end
        && (bytes[start].is_ascii_whitespace() || bytes[start] == 0)
    {
        start += 1;
    }

    while end > start
        && (bytes[end - 1].is_ascii_whitespace() || bytes[end - 1] == 0)
    {
        end -= 1;
    }

    &bytes[start..end]
}

/// Copy the stored selection into the static path slot.
fn store_selection(path: &[u8]) {
    let slot = unsafe { &mut *SELECTED.get() };

    let count = path.len().min(PATH_CAPACITY);

    slot.0[..count].copy_from_slice(&path[..count]);

    slot.1 = count;
}

/// The selected font path, without reading the volume.
pub fn selected_path() -> &'static [u8] {
    let slot = unsafe { &*SELECTED.get() };

    &slot.0[..slot.1]
}

fn read_selection() -> ([u8; PATH_CAPACITY], usize) {
    let stored = unsafe { &*SELECTED.get() };

    if stored.1 > 0 {
        return *stored;
    }

    let mut buffer = [0u8; PATH_CAPACITY];

    if let Some(length) =
        syscalls::fs_read(CONFIG_PATH, &mut buffer)
    {
        let path = trim(&buffer[..length.min(PATH_CAPACITY)]);

        if !path.is_empty() {
            let mut result = [0u8; PATH_CAPACITY];

            let count = path.len().min(PATH_CAPACITY);

            result[..count].copy_from_slice(&path[..count]);

            store_selection(&result[..count]);

            return (result, count);
        }
    }

    let count = DEFAULT_PATH.len().min(PATH_CAPACITY);

    let mut result = [0u8; PATH_CAPACITY];

    result[..count].copy_from_slice(&DEFAULT_PATH[..count]);

    store_selection(&result[..count]);

    (result, count)
}

/// Load `path` as the active font.
///
/// The previous face is dropped first, because it borrows the very
/// buffer the new file is read into.
pub fn load(path: &[u8]) -> bool {
    unsafe {
        *TRIED.get() = true;
    }

    // Drop the old face before the buffer is overwritten.
    unsafe {
        *STATE.get() = None;
    }

    let bytes = unsafe { &mut *FONT_BYTES.get() };

    let Some(length) =
        syscalls::fs_read(path, bytes)
    else {
        syscalls::stderr("font: cannot read font file\n");

        return false;
    };

    if length == 0 {
        syscalls::stderr("font: font file is empty\n");

        return false;
    }

    let slice: &'static [u8] = unsafe {
        core::slice::from_raw_parts(
            bytes.as_ptr(),
            length,
        )
    };

    let Ok(face) = Face::parse(slice, 0) else {
        syscalls::stderr("font: invalid TrueType face\n");

        return false;
    };

    let mut stored = [0u8; PATH_CAPACITY];

    let count = path.len().min(PATH_CAPACITY);

    stored[..count].copy_from_slice(&path[..count]);

    let state = FontState {
        face,
        path: stored,
        path_length: count,
    };

    unsafe {
        *STATE.get() = Some(state);
    }

    // Glyph shapes belong to the old face.
    *cache() = [CachedGlyph::EMPTY; CACHE_SLOTS];

    store_selection(&path[..count]);

    true
}

/// Load the selected font, storing the default when nothing is
/// selected yet.
pub fn init() {
    if unsafe { *TRIED.get() } {
        return;
    }

    unsafe {
        *TRIED.get() = true;
    }

    let (path, length) = read_selection();

    load(&path[..length]);
}

/// Select `path` as the system font.
///
/// The choice is written to `FONT.CFG` on the RAM disk so every
/// application started afterwards picks it up. When the new face
/// cannot be loaded the previous one is restored and `false` is
/// returned.
pub fn select(path: &[u8]) -> bool {
    let previous = selected_path();

    let mut saved = [0u8; PATH_CAPACITY];

    let previous_length =
        previous.len().min(PATH_CAPACITY);

    saved[..previous_length]
        .copy_from_slice(&previous[..previous_length]);

    let mut line = [0u8; PATH_CAPACITY + 1];

    let count = path.len().min(PATH_CAPACITY);

    line[..count].copy_from_slice(&path[..count]);

    line[count] = b'\n';

    let written =
        syscalls::fs_write(CONFIG_PATH, &line[..count + 1])
            .is_some();

    if !load(path) {
        // Put the old font back so the desktop keeps its text.
        if previous_length > 0 {
            load(&saved[..previous_length]);
        }

        return false;
    }

    written
}

/// Path of the active font, empty when no face is loaded.
pub fn active_path() -> &'static [u8] {
    match state() {
        Some(state) => {
            let length = state.path_length;

            &state.path[..length]
        }

        None => &[],
    }
}

// ============================================================
// Metrics
// ============================================================

pub fn ascent(pixel_size: f32) -> f32 {
    init();

    let Some(state) = state() else {
        return 0.0;
    };

    state.face.ascender() as f32 * pixel_size
        / state.face.units_per_em() as f32
}

pub fn line_height(pixel_size: f32) -> usize {
    init();

    let Some(state) = state() else {
        return 0;
    };

    let height = state.face.height() as f32 * pixel_size
        / state.face.units_per_em() as f32;

    ceil_f32(height).max(1) as usize
}

/// Pen advance of one character.
pub fn advance(character: char, pixel_size: f32) -> f32 {
    init();

    let Some(state) = state() else {
        return 0.0;
    };

    let Some(glyph) =
        state.face.glyph_index(character)
    else {
        return 0.0;
    };

    let advance = state
        .face
        .glyph_hor_advance(glyph)
        .unwrap_or(0);

    advance as f32 * pixel_size
        / state.face.units_per_em() as f32
}

/// Width of `text` at the given integer scale.
pub fn text_width(text: &str, scale: usize) -> usize {
    if scale == 0 {
        return 0;
    }

    let pixel_size = (16 * scale) as f32;

    let mut width = 0.0f32;

    for character in text.chars() {
        match character {
            '\n' | '\r' => break,

            '\t' => {
                width += advance(' ', pixel_size) * 4.0;
            }

            _ => {
                width += advance(character, pixel_size);
            }
        }
    }

    width as usize
}

// ============================================================
// Blending
// ============================================================

fn blend(
    background: u32,
    color: u32,
    alpha: u8,
) -> u32 {
    if alpha == 0 {
        return background;
    }

    let source = alpha as u32;

    if source >= 255 {
        return 0xFF00_0000 | (color & 0x00FF_FFFF);
    }

    let inverse = 255 - source;

    let background_red = (background >> 16) & 0xFF;
    let background_green = (background >> 8) & 0xFF;
    let background_blue = background & 0xFF;

    let source_red = (color >> 16) & 0xFF;
    let source_green = (color >> 8) & 0xFF;
    let source_blue = color & 0xFF;

    let red =
        (source_red * source + background_red * inverse) / 255;

    let green =
        (source_green * source + background_green * inverse) / 255;

    let blue =
        (source_blue * source + background_blue * inverse) / 255;

    0xFF00_0000 | (red << 16) | (green << 8) | blue
}

// ============================================================
// Drawing
// ============================================================

/// Draw `text` into a 0xAARRGGBB pixel buffer.
///
/// Line breaks break on `\n`; everything is clipped to the buffer.
/// `y` is the top of the line box, as with the kernel's text
/// helpers, so application layouts keep their coordinates.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    text: &str,
    color: u32,
    scale: usize,
) {
    if text.is_empty()
        || scale == 0
        || width == 0
        || height == 0
        || pixels.len() < width.saturating_mul(height)
    {
        return;
    }

    init();

    let pixel_size = (16 * scale) as f32;

    let ascent = ascent(pixel_size) as i32;

    let line_height = line_height(pixel_size).max(1) as i32;

    let mut cursor_x = x as i32;

    let mut cursor_y = y as i32;

    for character in text.chars() {
        match character {
            '\n' => {
                cursor_x = x as i32;

                cursor_y = cursor_y.saturating_add(line_height);

                if cursor_y >= height as i32 {
                    break;
                }

                continue;
            }

            '\r' => {
                cursor_x = x as i32;

                continue;
            }

            '\t' => {
                cursor_x = cursor_x.saturating_add(
                    (advance(' ', pixel_size) * 4.0) as i32,
                );

                continue;
            }

            _ => {}
        }

        let Some((metrics, bitmap)) =
            glyph_bitmap(character, pixel_size)
        else {
            cursor_x = cursor_x.saturating_add(
                advance(character, pixel_size)
                    .max(pixel_size / 2.0) as i32,
            );

            continue;
        };

        let baseline = cursor_y.saturating_add(ascent);

        for glyph_y in 0..metrics.height {
            let destination_y = baseline
                .saturating_add(metrics.offset_y)
                .saturating_add(glyph_y as i32);

            if destination_y < 0
                || destination_y >= height as i32
            {
                continue;
            }

            for glyph_x in 0..metrics.width {
                let coverage =
                    bitmap[glyph_y * metrics.width + glyph_x];

                if coverage == 0 {
                    continue;
                }

                let destination_x = cursor_x
                    .saturating_add(metrics.offset_x)
                    .saturating_add(glyph_x as i32);

                if destination_x < 0
                    || destination_x >= width as i32
                {
                    continue;
                }

                let index = destination_y as usize * width
                    + destination_x as usize;

                pixels[index] =
                    blend(pixels[index], color, coverage);
            }
        }

        cursor_x = cursor_x.saturating_add(
            metrics.advance_width.max(0.0) as i32,
        );

        if cursor_x >= width as i32 {
            break;
        }
    }
}
