//! PNG image decoding.
//!
//! The decoder is streaming: the header is parsed first, then every
//! completed scanline is handed to a callback as `0xAARRGGBB` pixels.
//! A viewer can therefore scale rows straight into a window's shared
//! pixel buffer without a second copy of the whole image.
//!
//! Supported: non-interlaced PNGs with 8-bit grayscale, RGB,
//! grayscale+alpha and RGBA samples, and indexed palette images with
//! 1, 2, 4 or 8 bits per pixel (including tRNS transparency). The zlib
//! stream is inflated with a small DEFLATE decoder (stored, fixed and
//! dynamic Huffman blocks), so no external crate is needed.
//!
//! Typical use:
//!
//!     let row = &mut *ROW.get();
//!     let scratch = &mut *SCRATCH.get();
//!
//!     image::decode_png(bytes, scratch, row, |y, pixels| {
//!         // draw row `y`
//!     })?;

// ============================================================
// Public interface
// ============================================================

/// Dimensions of a decoded image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PngInfo {
    pub width: usize,
    pub height: usize,
}

/// Why a PNG could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngError {
    /// The bytes are not a PNG file at all.
    NotPng,

    /// A valid PNG that uses a feature this decoder does not support,
    /// such as 16-bit samples or interlacing.
    Unsupported,

    /// The image or the scratch buffer is too large.
    TooLarge,

    /// The file is a PNG but its data is corrupt.
    Damaged,
}

/// DEFLATE back-reference window.
const WINDOW_BYTES: usize = 32 * 1024;

/// Scratch bytes needed to decode an image up to `max_width` wide.
///
/// The buffer holds the 32 KiB LZ77 window plus one filtered and one
/// unfiltered scanline of the widest supported colour type.
pub const fn scratch_bytes(max_width: usize) -> usize {
    WINDOW_BYTES + 2 + 8 * max_width
}

/// Read the dimensions from a PNG header.
pub fn png_size(png: &[u8]) -> Result<PngInfo, PngError> {
    Ok(header(png)?.info)
}

/// Decode a PNG, calling `on_row` once per scanline.
///
/// `pixels` must hold at least `width` entries; it is reused for every
/// row. `scratch` must hold at least [`scratch_bytes`] bytes for the
/// image width.
pub fn decode_png<F>(
    png: &[u8],
    scratch: &mut [u8],
    pixels: &mut [u32],
    mut on_row: F,
) -> Result<PngInfo, PngError>
where
    F: FnMut(usize, &[u32]),
{
    let header = header(png)?;

    let width = header.info.width;

    let height = header.info.height;

    let row_bytes = row_bytes(width, header.colour, header.depth).ok_or(PngError::Unsupported)?;

    let bpp = filter_unit(header.colour)?;

    let needed = scratch_bytes(width);

    if scratch.len() < needed || pixels.len() < width {
        return Err(PngError::TooLarge);
    }

    let (window, rest) = scratch.split_at_mut(WINDOW_BYTES);

    let (filtered, rest) = rest.split_at_mut(1 + row_bytes);

    let (previous, _) = rest.split_at_mut(1 + row_bytes);

    filtered.fill(0);

    previous.fill(0);

    let mut source = Idat::new(png, header.idat_start);

    // zlib header: compression method and flags. Both bytes are not
    // used by the decoder, but they are part of the byte stream.
    source.next().ok_or(PngError::Damaged)?;

    source.next().ok_or(PngError::Damaged)?;

    let mut sink = Sink {
        row: filtered,
        previous,
        pixels,
        width,
        colour: header.colour,
        depth: header.depth,
        bpp,
        palette: &header.palette,
        row_bytes,
        filled: 0,
        y: 0,
        height,
        on_row: &mut on_row,
    };

    let mut bits = Bits::new(source);

    let mut position = 0usize;

    loop {
        let last = bits.take(1).ok_or(PngError::Damaged)? != 0;

        let block_type = bits.take(2).ok_or(PngError::Damaged)?;

        let complete = match block_type {
            0 => stored_block(&mut bits, &mut sink, window, &mut position),

            1 => {
                let tables = fixed_tables();

                huffman_block(&mut bits, &mut sink, window, &mut position, &tables)
            }

            2 => dynamic_block(&mut bits, &mut sink, window, &mut position)?,

            _ => return Err(PngError::Damaged),
        };

        if !complete {
            return Err(PngError::Damaged);
        }

        if last {
            break;
        }
    }

    if sink.y != height {
        return Err(PngError::Damaged);
    }

    Ok(header.info)
}

// ============================================================
// Header and chunks
// ============================================================

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

#[derive(Clone, Copy)]
struct Palette {
    rgb: [u8; 768],
    alpha: [u8; 256],
    len: usize,
}

impl Palette {
    const fn empty() -> Self {
        Self {
            rgb: [0; 768],
            alpha: [255; 256],
            len: 0,
        }
    }

    fn set(
        &mut self,
        index: usize,
        red: u8,
        green: u8,
        blue: u8,
    ) {
        if index < 256 {
            self.rgb[index * 3] = red;
            self.rgb[index * 3 + 1] = green;
            self.rgb[index * 3 + 2] = blue;
        }
    }

    fn pixel(
        &self,
        index: usize,
    ) -> u32 {
        if index >= self.len {
            return 0xFF000000;
        }

        ((self.alpha[index] as u32) << 24)
            | ((self.rgb[index * 3] as u32) << 16)
            | ((self.rgb[index * 3 + 1] as u32) << 8)
            | self.rgb[index * 3 + 2] as u32
    }
}

struct Header {
    info: PngInfo,
    depth: u8,
    colour: u8,
    idat_start: usize,
    palette: Palette,
}

/// Parse the IHDR chunk plus any PLTE/tRNS chunks ahead of the image
/// data.
fn header(png: &[u8]) -> Result<Header, PngError> {
    if png.len() < 8 + 12 + 13 || png[..8] != SIGNATURE {
        return Err(PngError::NotPng);
    }

    let first = chunk(png, 8).ok_or(PngError::NotPng)?;

    if first.kind != *b"IHDR" || first.data.len() != 13 {
        return Err(PngError::NotPng);
    }

    let data = first.data;

    let width = be32(&data[0..4]) as usize;

    let height = be32(&data[4..8]) as usize;

    let depth = data[8];

    let colour = data[9];

    let compression = data[10];

    let filter = data[11];

    let interlace = data[12];

    if width == 0 || height == 0 || compression != 0 || filter != 0 {
        return Err(PngError::Damaged);
    }

    // Interlacing is the one real PNG feature this decoder skips.
    if interlace != 0 {
        return Err(PngError::Unsupported);
    }

    let supported = match colour {
        // Grayscale, RGB, grayscale+alpha and RGBA: 8-bit samples.
        0 | 2 | 4 | 6 => depth == 8,

        // Indexed palette: 1, 2, 4 or 8 bits per pixel.
        3 => depth == 1 || depth == 2 || depth == 4 || depth == 8,

        _ => false,
    };

    if !supported {
        return Err(PngError::Unsupported);
    }

    // --------------------------------------------------------
    // Palette and transparency chunks ahead of the image data.
    // --------------------------------------------------------

    let mut palette = Palette::empty();

    let mut offset = first.end;

    let idat_start = loop {
        let chunk = chunk(png, offset).ok_or(PngError::Damaged)?;

        offset = chunk.end;

        match &chunk.kind {
            b"IDAT" => break offset - chunk.data.len() - 12,

            b"IEND" => return Err(PngError::Damaged),

            b"PLTE" => {
                let entries = (chunk.data.len() / 3).min(256);

                for index in 0..entries {
                    palette.set(
                        index,
                        chunk.data[index * 3],
                        chunk.data[index * 3 + 1],
                        chunk.data[index * 3 + 2],
                    );
                }

                palette.len = entries;
            }

            b"tRNS" => {
                for (index, &alpha) in chunk.data.iter().take(256).enumerate() {
                    palette.alpha[index] = alpha;
                }
            }

            _ => {}
        }
    };

    if colour == 3 && palette.len == 0 {
        return Err(PngError::Damaged);
    }

    Ok(Header {
        info: PngInfo {
            width,
            height,
        },
        depth,
        colour,
        idat_start,
        palette,
    })
}

/// Bytes in one filtered scanline (without its filter byte).
fn row_bytes(
    width: usize,
    colour: u8,
    depth: u8,
) -> Option<usize> {
    let bits = match colour {
        0 => width.checked_mul(depth as usize)?,

        2 => width.checked_mul(3 * 8)?,

        3 => width.checked_mul(depth as usize)?,

        4 => width.checked_mul(2 * 8)?,

        6 => width.checked_mul(4 * 8)?,

        _ => return None,
    };

    Some((bits + 7) / 8)
}

/// Filter unit: bytes per pixel for the scanline filters.
fn filter_unit(colour: u8) -> Result<usize, PngError> {
    match colour {
        0 => Ok(1),

        2 => Ok(3),

        3 => Ok(1),

        4 => Ok(2),

        6 => Ok(4),

        _ => Err(PngError::Unsupported),
    }
}

struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
    /// Offset just past the chunk's CRC.
    end: usize,
}

fn chunk(png: &[u8], offset: usize) -> Option<Chunk<'_>> {
    if offset + 8 > png.len() {
        return None;
    }

    let length = be32(&png[offset..offset + 4]) as usize;

    let kind: [u8; 4] = png[offset + 4..offset + 8].try_into().ok()?;

    let start = offset + 8;

    let end = start.checked_add(length)?;

    if end + 4 > png.len() {
        return None;
    }

    Some(Chunk {
        kind,
        data: &png[start..end],
        end: end + 4,
    })
}

/// Raw byte reader over the concatenated IDAT payloads.
struct Idat<'a> {
    png: &'a [u8],
    next: usize,
    data: &'a [u8],
    position: usize,
}

impl<'a> Idat<'a> {
    fn new(png: &'a [u8], start: usize) -> Self {
        Self {
            png,
            next: start,
            data: &[],
            position: 0,
        }
    }

    fn next(&mut self) -> Option<u8> {
        loop {
            if self.position < self.data.len() {
                let byte = self.data[self.position];

                self.position += 1;

                return Some(byte);
            }

            let current = chunk(self.png, self.next)?;

            self.next = current.end;

            if current.kind == *b"IDAT" {
                self.data = current.data;

                self.position = 0;
            } else if current.kind == *b"IEND" {
                return None;
            }
        }
    }
}

fn be32(bytes: &[u8]) -> u32 {
    ((bytes[0] as u32) << 24) | ((bytes[1] as u32) << 16) | ((bytes[2] as u32) << 8) | bytes[3] as u32
}

// ============================================================
// Scanline sink
// ============================================================

struct Sink<'a, F>
where
    F: FnMut(usize, &[u32]),
{
    row: &'a mut [u8],
    previous: &'a mut [u8],
    pixels: &'a mut [u32],
    width: usize,
    colour: u8,
    depth: u8,
    bpp: usize,
    palette: &'a Palette,
    row_bytes: usize,
    filled: usize,
    y: usize,
    height: usize,
    on_row: &'a mut F,
}

impl<F> Sink<'_, F>
where
    F: FnMut(usize, &[u32]),
{
    fn put(&mut self, byte: u8) -> bool {
        if self.y >= self.height {
            return false;
        }

        self.row[self.filled] = byte;

        self.filled += 1;

        if self.filled == self.row_bytes + 1 {
            self.finish_row();
        }

        self.y <= self.height
    }

    fn finish_row(&mut self) {
        let filter = self.row[0];

        unfilter(filter, self.row, self.previous, self.bpp);

        let pixels = &mut *self.pixels;

        let row = &self.row[1..];

        for x in 0..self.width {
            pixels[x] = match self.colour {
                0 => {
                    let gray = row[x] as u32;

                    0xFF000000 | (gray << 16) | (gray << 8) | gray
                }

                2 => {
                    let base = x * 3;

                    0xFF000000
                        | ((row[base] as u32) << 16)
                        | ((row[base + 1] as u32) << 8)
                        | row[base + 2] as u32
                }

                3 => {
                    let bit = x * self.depth as usize;

                    let byte = row[bit / 8];

                    let shift = 8 - self.depth as usize - (bit % 8);

                    // 8-bit entries need the full byte; wider shifts
                    // would overflow a u8.
                    let mask = ((1u16 << self.depth) - 1) as u8;

                    let index = ((byte >> shift) & mask) as usize;

                    self.palette.pixel(index)
                }

                4 => {
                    let base = x * 2;

                    let gray = row[base] as u32;

                    ((row[base + 1] as u32) << 24) | (gray << 16) | (gray << 8) | gray
                }

                _ => {
                    let base = x * 4;

                    ((row[base + 3] as u32) << 24)
                        | ((row[base] as u32) << 16)
                        | ((row[base + 1] as u32) << 8)
                        | row[base + 2] as u32
                }
            };
        }

        (self.on_row)(self.y, &pixels[..self.width]);

        // The row just finished becomes the previous row for the next
        // filter.
        core::mem::swap(&mut self.row, &mut self.previous);

        self.filled = 0;

        self.y += 1;
    }
}

fn unfilter(filter: u8, row: &mut [u8], previous: &[u8], bpp: usize) {
    let bytes = row.len() - 1;

    match filter {
        0 => {}

        1 => {
            for i in bpp..bytes {
                row[i + 1] = row[i + 1].wrapping_add(row[i + 1 - bpp]);
            }
        }

        2 => {
            for i in 0..bytes {
                row[i + 1] = row[i + 1].wrapping_add(previous[i + 1]);
            }
        }

        3 => {
            for i in 0..bytes {
                let left = if i >= bpp {
                    row[i + 1 - bpp] as u16
                } else {
                    0
                };

                let up = previous[i + 1] as u16;

                row[i + 1] = row[i + 1].wrapping_add(((left + up) / 2) as u8);
            }
        }

        4 => {
            for i in 0..bytes {
                let a = if i >= bpp {
                    row[i + 1 - bpp] as i16
                } else {
                    0
                };

                let b = previous[i + 1] as i16;

                let c = if i >= bpp {
                    previous[i + 1 - bpp] as i16
                } else {
                    0
                };

                let p = a + b - c;

                let pa = (p - a).abs();

                let pb = (p - b).abs();

                let pc = (p - c).abs();

                let predictor = if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                };

                row[i + 1] = row[i + 1].wrapping_add(predictor as u8);
            }
        }

        _ => {}
    }
}

// ============================================================
// Bit reader
// ============================================================

struct Bits<'a> {
    source: Idat<'a>,
    buffer: u32,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(source: Idat<'a>) -> Self {
        Self {
            source,
            buffer: 0,
            count: 0,
        }
    }

    fn take(&mut self, bits: u32) -> Option<u32> {
        while self.count < bits {
            let byte = self.source.next()?;

            self.buffer |= (byte as u32) << self.count;

            self.count += 8;
        }

        let value = self.buffer & ((1u32 << bits) - 1);

        self.buffer >>= bits;

        self.count -= bits;

        Some(value)
    }

    /// Drop the remaining bits of the current byte.
    fn align(&mut self) {
        self.buffer = 0;

        self.count = 0;
    }
}

// ============================================================
// Huffman
// ============================================================

struct Huffman {
    counts: [u16; 16],
    symbols: [u16; 288],
}

impl Huffman {
    const fn empty() -> Self {
        Self {
            counts: [0; 16],
            symbols: [0; 288],
        }
    }

    fn build(&mut self, lengths: &[u8]) -> bool {
        self.counts = [0; 16];

        for &length in lengths {
            if length as usize >= self.counts.len() {
                return false;
            }

            self.counts[length as usize] += 1;
        }

        if self.counts[0] as usize == lengths.len() {
            return true;
        }

        let mut left: i32 = 1;

        for length in 1..16 {
            left <<= 1;

            left -= self.counts[length] as i32;

            if left < 0 {
                return false;
            }
        }

        let mut offsets = [0u16; 16];

        for length in 1..15 {
            offsets[length + 1] = offsets[length] + self.counts[length];
        }

        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                self.symbols[offsets[length as usize] as usize] = symbol as u16;

                offsets[length as usize] += 1;
            }
        }

        true
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Option<u16> {
        let mut code: i32 = 0;

        let mut first: i32 = 0;

        let mut index: i32 = 0;

        for length in 1..16 {
            code |= bits.take(1)? as i32;

            let count = self.counts[length] as i32;

            if code - first < count {
                return Some(self.symbols[(index + code - first) as usize]);
            }

            index += count;

            first += count;

            first <<= 1;

            code <<= 1;
        }

        None
    }
}

// ============================================================
// DEFLATE
// ============================================================

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];

const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];

const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn length_symbol(symbol: u16) -> Option<(usize, u8)> {
    let index = symbol.checked_sub(257)? as usize;

    if index >= LENGTH_BASE.len() {
        return None;
    }

    Some((LENGTH_BASE[index] as usize, LENGTH_EXTRA[index]))
}

fn distance_symbol(symbol: u16) -> Option<(usize, u8)> {
    let index = symbol as usize;

    if index >= DISTANCE_BASE.len() {
        return None;
    }

    Some((DISTANCE_BASE[index] as usize, DISTANCE_EXTRA[index]))
}

struct Tables {
    literal: Huffman,
    distance: Huffman,
}

fn fixed_tables() -> Tables {
    let mut lengths = [0u8; 288];

    for (index, length) in lengths.iter_mut().enumerate() {
        *length = match index {
            0..=143 => 8,

            144..=255 => 9,

            256..=279 => 7,

            _ => 8,
        };
    }

    let mut literal = Huffman::empty();

    let _ = literal.build(&lengths);

    let mut distance = Huffman::empty();

    let _ = distance.build(&[5u8; 30]);

    Tables {
        literal,
        distance,
    }
}

fn stored_block(
    bits: &mut Bits<'_>,
    sink: &mut Sink<'_, impl FnMut(usize, &[u32])>,
    window: &mut [u8],
    position: &mut usize,
) -> bool {
    bits.align();

    let Some(length) = bits.take(16) else {
        return false;
    };

    let Some(inverse) = bits.take(16) else {
        return false;
    };

    if length != (!inverse & 0xFFFF) {
        return false;
    }

    for _ in 0..length {
        let Some(byte) = bits.source.next() else {
            return false;
        };

        window[*position % WINDOW_BYTES] = byte;

        *position += 1;

        if !sink.put(byte) {
            return false;
        }
    }

    true
}

fn huffman_block(
    bits: &mut Bits<'_>,
    sink: &mut Sink<'_, impl FnMut(usize, &[u32])>,
    window: &mut [u8],
    position: &mut usize,
    tables: &Tables,
) -> bool {
    loop {
        let Some(symbol) = tables.literal.decode(bits) else {
            return false;
        };

        if symbol < 256 {
            let byte = symbol as u8;

            // Literals join the LZ77 history so later matches can
            // refer back to them.
            window[*position % WINDOW_BYTES] = byte;

            *position += 1;

            if !sink.put(byte) {
                return false;
            }

            continue;
        }

        if symbol == 256 {
            return true;
        }

        let Some((length, length_extra)) = length_symbol(symbol) else {
            return false;
        };

        let Some(extra) = bits.take(length_extra as u32) else {
            return false;
        };

        let length = length + extra as usize;

        let Some(distance_code) = tables.distance.decode(bits) else {
            return false;
        };

        let Some((distance, distance_extra)) = distance_symbol(distance_code) else {
            return false;
        };

        let Some(extra) = bits.take(distance_extra as u32) else {
            return false;
        };

        let distance = distance + extra as usize;

        if distance > WINDOW_BYTES || distance > *position {
            return false;
        }

        for _ in 0..length {
            let byte = window[(*position + WINDOW_BYTES - distance) % WINDOW_BYTES];

            window[*position % WINDOW_BYTES] = byte;

            *position += 1;

            if !sink.put(byte) {
                return false;
            }
        }
    }
}

fn dynamic_block(
    bits: &mut Bits<'_>,
    sink: &mut Sink<'_, impl FnMut(usize, &[u32])>,
    window: &mut [u8],
    position: &mut usize,
) -> Result<bool, PngError> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    let literal_count = bits.take(5).ok_or(PngError::Damaged)? as usize + 257;

    let distance_count = bits.take(5).ok_or(PngError::Damaged)? as usize + 1;

    let code_count = bits.take(4).ok_or(PngError::Damaged)? as usize + 4;

    if literal_count > 286 || distance_count > 30 || code_count > 19 {
        return Err(PngError::Damaged);
    }

    let mut code_lengths = [0u8; 19];

    for &index in ORDER.iter().take(code_count) {
        code_lengths[index] = bits.take(3).ok_or(PngError::Damaged)? as u8;
    }

    let mut code_table = Huffman::empty();

    if !code_table.build(&code_lengths) {
        return Err(PngError::Damaged);
    }

    let mut lengths = [0u8; 286 + 30];

    let total = literal_count + distance_count;

    let mut index = 0usize;

    while index < total {
        let symbol = code_table.decode(bits).ok_or(PngError::Damaged)?;

        match symbol {
            0..=15 => {
                lengths[index] = symbol as u8;

                index += 1;
            }

            16 => {
                if index == 0 {
                    return Err(PngError::Damaged);
                }

                let repeat = 3 + bits.take(2).ok_or(PngError::Damaged)? as usize;

                let value = lengths[index - 1];

                for _ in 0..repeat {
                    if index >= total {
                        return Err(PngError::Damaged);
                    }

                    lengths[index] = value;

                    index += 1;
                }
            }

            17 => {
                let repeat = 3 + bits.take(3).ok_or(PngError::Damaged)? as usize;

                index += repeat;

                if index > total {
                    return Err(PngError::Damaged);
                }
            }

            18 => {
                let repeat = 11 + bits.take(7).ok_or(PngError::Damaged)? as usize;

                index += repeat;

                if index > total {
                    return Err(PngError::Damaged);
                }
            }

            _ => return Err(PngError::Damaged),
        }
    }

    let mut literal = Huffman::empty();

    if !literal.build(&lengths[..literal_count]) {
        return Err(PngError::Damaged);
    }

    let mut distance = Huffman::empty();

    if !distance.build(&lengths[literal_count..total]) {
        return Err(PngError::Damaged);
    }

    Ok(huffman_block(
        bits,
        sink,
        window,
        position,
        &Tables {
            literal,
            distance,
        },
    ))
}
