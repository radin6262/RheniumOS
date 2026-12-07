// ============================================================
// RheniumOS Tetris
// ============================================================
//
// A Ring 3 falling-block game on a 10x20 board.
//
//     A / left arrow     move left
//     D / right arrow    move right
//     S / down arrow     soft drop
//     W / up arrow       rotate
//     Space              hard drop
//     R                  restart after a game over
//
// The board, the current piece, the next piece, the score, the line
// count and the level are all redrawn into the shared window buffer
// whenever something changes, so an idle piece costs no frames.
//
// Time comes from SYS_UPTIME (milliseconds since boot); the kernel
// input queue delivers one character per SYS_READ, with the arrow
// keys mapped to the DC1..DC4 control codes.
//
// ============================================================

#![no_std]
#![no_main]

use core::arch::asm;
use core::cell::UnsafeCell;
use core::panic::PanicInfo;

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
// Window and board geometry
// ============================================================

const WINDOW_X: i32 = 440;

const WINDOW_Y: i32 = 140;

const COLS: usize = 10;

const ROWS: usize = 20;

const CELL: usize = 22;

const BOARD_X: usize = 12;

const BOARD_Y: usize = 12;

const BOARD_WIDTH: usize = COLS * CELL;

const BOARD_HEIGHT: usize = ROWS * CELL;

const SIDEBAR_X: usize = BOARD_X + BOARD_WIDTH + 14;

const WIDTH: usize = SIDEBAR_X + 106;

const HEIGHT: usize = BOARD_Y * 2 + BOARD_HEIGHT;

const PREVIEW_CELL: usize = 16;

// ============================================================
// Colors
// ============================================================

const BACKGROUND: Color = Color::rgb(0x12, 0x12, 0x1C);

const BOARD_FACE: Color = Color::rgb(0x1A, 0x1A, 0x26);

const GRID: Color = Color::rgb(0x26, 0x26, 0x36);

const PANEL: Color = Color::rgb(0x1E, 0x1E, 0x2C);

const OVERLAY: Color = Color::rgb(0x2A, 0x12, 0x1C);

/// Piece colors, indexed like [`SHAPES`]: I O T S Z J L.
const PIECE_COLORS: [Color; 7] = [
    Color::rgb(0x28, 0xC8, 0xE0),
    Color::rgb(0xF0, 0xC0, 0x28),
    Color::rgb(0xA8, 0x54, 0xD8),
    Color::rgb(0x48, 0xC8, 0x58),
    Color::rgb(0xE0, 0x48, 0x48),
    Color::rgb(0x38, 0x64, 0xE0),
    Color::rgb(0xF0, 0x8C, 0x28),
];

// ============================================================
// Shapes
// ============================================================
//
// One 4x4 bitmask per rotation, row major from the top left. Bit
// `row * 4 + col` is set where the piece has a block.

const SHAPES: [[u16; 4]; 7] = [
    // I
    [0x0F00, 0x2222, 0x00F0, 0x4444],
    // O
    [0x0660, 0x0660, 0x0660, 0x0660],
    // T
    [0x4E00, 0x4640, 0x0E40, 0x4C40],
    // S
    [0x6C00, 0x4620, 0x06C0, 0x8C40],
    // Z
    [0xC600, 0x2640, 0x0C60, 0x4C80],
    // J
    [0x8E00, 0x6440, 0x0E20, 0x44C0],
    // L
    [0x2E00, 0x4440, 0x0E80, 0xC440],
];

/// Base gravity in milliseconds before the level speed-up.
const BASE_GRAVITY_MS: u64 = 700;

/// Fastest gravity, reached after enough levels.
const MIN_GRAVITY_MS: u64 = 120;

// ============================================================
// Game
// ============================================================

struct Game {
    board: [[u8; COLS]; ROWS],

    kind: usize,

    rotation: usize,

    x: i32,

    y: i32,

    next: usize,

    score: u32,

    lines: u32,

    level: u32,

    over: bool,

    /// Best score kept in the boot volume, and whether the game over
    /// of this run was already written back.
    high: u32,

    saved: bool,

    rng: u32,
}

impl Game {
    const fn new() -> Self {
        Self {
            board: [[0u8; COLS]; ROWS],

            kind: 0,

            rotation: 0,

            x: 3,

            y: 0,

            next: 0,

            score: 0,

            lines: 0,

            level: 1,

            over: false,

            high: 0,

            saved: false,

            rng: 0x1234_5678,
        }
    }

    fn reset(
        &mut self,
        seed: u32,
    ) {
        self.board = [[0u8; COLS]; ROWS];

        self.score = 0;

        self.lines = 0;

        self.level = 1;

        self.over = false;

        self.saved = false;

        self.rng = seed | 1;

        self.kind = self.random_piece();

        self.next = self.random_piece();

        self.spawn();
    }

    /// Small linear congruential generator: the game only needs
    /// pieces that do not repeat predictably.
    fn random_piece(
        &mut self,
    ) -> usize {
        self.rng = self
            .rng
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);

        ((self.rng >> 16) % 7) as usize
    }

    fn spawn(
        &mut self,
    ) {
        self.rotation = 0;

        self.x = 3;

        self.y = 0;

        if self.collides(
            self.kind,
            0,
            self.x,
            self.y,
        ) {
            self.over = true;
        }
    }

    fn collides(
        &self,
        kind: usize,
        rotation: usize,
        x: i32,
        y: i32,
    ) -> bool {
        let mask =
            SHAPES[kind][rotation];

        for row in 0..4usize {
            for col in 0..4usize {
                if mask & (1 << (row * 4 + col)) == 0 {
                    continue;
                }

                let board_x =
                    x + col as i32;

                let board_y =
                    y + row as i32;

                if board_x < 0
                    || board_x >= COLS as i32
                {
                    return true;
                }

                if board_y >= ROWS as i32 {
                    return true;
                }

                if board_y >= 0
                    && self.board[board_y as usize]
                        [board_x as usize]
                        != 0
                {
                    return true;
                }
            }
        }

        false
    }

    fn try_shift(
        &mut self,
        dx: i32,
    ) -> bool {
        if self.over {
            return false;
        }

        if self.collides(
            self.kind,
            self.rotation,
            self.x + dx,
            self.y,
        ) {
            return false;
        }

        self.x += dx;

        true
    }

    fn try_rotate(
        &mut self,
    ) -> bool {
        if self.over {
            return false;
        }

        let rotation =
            (self.rotation + 1) % 4;

        // Simple wall kicks: try in place, then one and two cells
        // either way.
        for kick in [0, -1, 1, -2, 2] {
            if !self.collides(
                self.kind,
                rotation,
                self.x + kick,
                self.y,
            ) {
                self.rotation = rotation;

                self.x += kick;

                return true;
            }
        }

        false
    }

    fn soft_drop(
        &mut self,
    ) -> bool {
        if self.over {
            return false;
        }

        if self.collides(
            self.kind,
            self.rotation,
            self.x,
            self.y + 1,
        ) {
            self.lock_piece();

            return true;
        }

        self.y += 1;

        true
    }

    fn hard_drop(
        &mut self,
    ) -> bool {
        if self.over {
            return false;
        }

        while !self.collides(
            self.kind,
            self.rotation,
            self.x,
            self.y + 1,
        ) {
            self.y += 1;

            self.score += 2;
        }

        self.lock_piece();

        true
    }

    /// Gravity step: fall one row, or lock the piece on the stack.
    fn step(
        &mut self,
    ) {
        if self.over {
            return;
        }

        if self.collides(
            self.kind,
            self.rotation,
            self.x,
            self.y + 1,
        ) {
            self.lock_piece();
        } else {
            self.y += 1;
        }
    }

    fn lock_piece(
        &mut self,
    ) {
        let mask =
            SHAPES[self.kind][self.rotation];

        for row in 0..4usize {
            for col in 0..4usize {
                if mask & (1 << (row * 4 + col)) == 0 {
                    continue;
                }

                let board_x =
                    self.x + col as i32;

                let board_y =
                    self.y + row as i32;

                if board_x < 0
                    || board_x >= COLS as i32
                    || board_y < 0
                    || board_y >= ROWS as i32
                {
                    continue;
                }

                self.board[board_y as usize]
                    [board_x as usize] =
                    (self.kind + 1) as u8;
            }
        }

        self.clear_lines();

        self.kind = self.next;

        self.next = self.random_piece();

        self.spawn();
    }

    fn clear_lines(
        &mut self,
    ) {
        let mut row =
            ROWS as i32 - 1;

        let mut cleared = 0u32;

        while row >= 0 {
            let full =
                self.board[row as usize]
                    .iter()
                    .all(|cell| *cell != 0);

            if full {
                for source in (0..row as usize).rev() {
                    self.board[source + 1] =
                        self.board[source];
                }

                self.board[0] = [0u8; COLS];

                cleared += 1;
            } else {
                row -= 1;
            }
        }

        if cleared == 0 {
            return;
        }

        self.lines += cleared;

        self.score += match cleared {
            1 => 100,
            2 => 300,
            3 => 500,
            _ => 800,
        } * self.level;

        self.level =
            1 + self.lines / 10;
    }

    fn gravity_ms(
        &self,
    ) -> u64 {
        let step =
            (self.level.saturating_sub(1) as u64)
                .saturating_mul(60);

        BASE_GRAVITY_MS
            .saturating_sub(step)
            .max(MIN_GRAVITY_MS)
    }

    /// Apply one keystroke. Returns whether the screen needs a redraw.
    fn handle_key(
        &mut self,
        key: u8,
        now: u64,
    ) -> bool {
        match key {
            // A / left arrow
            b'a' | b'A' | 0x11 => self.try_shift(-1),

            // D / right arrow
            b'd' | b'D' | 0x12 => self.try_shift(1),

            // S / down arrow
            b's' | b'S' | 0x13 => {
                self.score += 1;

                self.soft_drop()
            }

            // W / up arrow
            b'w' | b'W' | 0x14 => self.try_rotate(),

            // Hard drop
            b' ' => self.hard_drop(),

            // Restart once the stack reached the top.
            b'r' | b'R' => {
                if self.over {
                    self.reset(
                        now as u32 ^ 0x9E37_79B9,
                    );

                    true
                } else {
                    false
                }
            }

            _ => false,
        }
    }
}

struct State(
    UnsafeCell<Game>,
);

unsafe impl Sync for State {}

static STATE: State =
    State(UnsafeCell::new(Game::new()));

// ============================================================
// Time
// ============================================================
//
// The SDK has no clock, so the raw syscall is called directly: it
// returns the kernel tick count, which the PIT runs at 1 kHz.

const SYS_UPTIME: u64 = 204;

fn uptime_ms() -> u64 {
    let result: u64;

    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_UPTIME,
            lateout("rax") result,
            options(nostack),
        );
    }

    result
}

// ============================================================
// Drawing
// ============================================================

fn draw(
    window: &mut Window,
    game: &Game,
) {
    window.fill(BACKGROUND);

    draw_board(
        window,
        game,
    );

    draw_sidebar(
        window,
        game,
    );

    if game.over {
        window.fill_rect(
            BOARD_X + 10,
            BOARD_Y + 160,
            BOARD_WIDTH - 20,
            84,
            OVERLAY,
        );

        window.draw_string(
            BOARD_X + 16,
            BOARD_Y + 172,
            "GAME OVER",
            2,
        );

        window.draw_string(
            BOARD_X + 20,
            BOARD_Y + 214,
            "R to restart",
            1,
        );
    }
}

fn draw_board(
    window: &mut Window,
    game: &Game,
) {
    window.fill_rect(
        BOARD_X,
        BOARD_Y,
        BOARD_WIDTH,
        BOARD_HEIGHT,
        BOARD_FACE,
    );

    for col in 1..COLS {
        window.fill_rect(
            BOARD_X + col * CELL,
            BOARD_Y,
            1,
            BOARD_HEIGHT,
            GRID,
        );
    }

    for row in 1..ROWS {
        window.fill_rect(
            BOARD_X,
            BOARD_Y + row * CELL,
            BOARD_WIDTH,
            1,
            GRID,
        );
    }

    // --------------------------------------------------------
    // Stack
    // --------------------------------------------------------

    for row in 0..ROWS {
        for col in 0..COLS {
            let value =
                game.board[row][col];

            if value == 0 {
                continue;
            }

            draw_cell(
                window,
                BOARD_X + col * CELL,
                BOARD_Y + row * CELL,
                CELL,
                PIECE_COLORS
                    [(value - 1) as usize],
            );
        }
    }

    // --------------------------------------------------------
    // Falling piece
    // --------------------------------------------------------

    if game.over {
        return;
    }

    let mask =
        SHAPES[game.kind][game.rotation];

    for row in 0..4usize {
        for col in 0..4usize {
            if mask & (1 << (row * 4 + col)) == 0 {
                continue;
            }

            let board_x =
                game.x + col as i32;

            let board_y =
                game.y + row as i32;

            if board_x < 0
                || board_x >= COLS as i32
                || board_y < 0
                || board_y >= ROWS as i32
            {
                continue;
            }

            draw_cell(
                window,
                BOARD_X + board_x as usize * CELL,
                BOARD_Y + board_y as usize * CELL,
                CELL,
                PIECE_COLORS[game.kind],
            );
        }
    }
}

fn draw_sidebar(
    window: &mut Window,
    game: &Game,
) {
    let x =
        SIDEBAR_X;

    window.fill_rect(
        x - 8,
        BOARD_Y,
        1,
        BOARD_HEIGHT,
        GRID,
    );

    // --------------------------------------------------------
    // Next piece
    // --------------------------------------------------------

    window.draw_string(
        x,
        BOARD_Y,
        "NEXT",
        1,
    );

    let box_y =
        BOARD_Y + 20;

    window.fill_rect(
        x,
        box_y,
        PREVIEW_CELL * 4,
        PREVIEW_CELL * 4,
        PANEL,
    );

    let mask =
        SHAPES[game.next][0];

    for row in 0..4usize {
        for col in 0..4usize {
            if mask & (1 << (row * 4 + col)) == 0 {
                continue;
            }

            draw_cell(
                window,
                x + col * PREVIEW_CELL,
                box_y + row * PREVIEW_CELL,
                PREVIEW_CELL,
                PIECE_COLORS[game.next],
            );
        }
    }

    // --------------------------------------------------------
    // Counters
    // --------------------------------------------------------

    let mut buffer = [0u8; 12];

    window.draw_string(
        x,
        box_y + PREVIEW_CELL * 4 + 16,
        "SCORE",
        1,
    );

    window.draw_string(
        x,
        box_y + PREVIEW_CELL * 4 + 36,
        number_text(game.score, &mut buffer),
        1,
    );

    window.draw_string(
        x,
        box_y + PREVIEW_CELL * 4 + 68,
        "LINES",
        1,
    );

    window.draw_string(
        x,
        box_y + PREVIEW_CELL * 4 + 88,
        number_text(game.lines, &mut buffer),
        1,
    );

            window.draw_string(
            x,
            box_y + PREVIEW_CELL * 4 + 120,
            "LEVEL",
            1,
        );

        window.draw_string(
            x,
            box_y + PREVIEW_CELL * 4 + 140,
            number_text(game.level, &mut buffer),
            1,
        );

        window.draw_string(
            x,
            box_y + PREVIEW_CELL * 4 + 172,
            "HIGH",
            1,
        );

        window.draw_string(
            x,
            box_y + PREVIEW_CELL * 4 + 192,
            number_text(game.high, &mut buffer),
            1,
        );

    // --------------------------------------------------------
    // Controls
    // --------------------------------------------------------

    let controls_y =
        BOARD_Y + BOARD_HEIGHT - 82;

    for (index, line) in [
        "A D  move",
        "W    rotate",
        "S    drop",
        "SPACE slam",
        "R    restart",
    ]
    .iter()
    .enumerate()
    {
        window.draw_string(
            x,
            controls_y + index * 16,
            line,
            1,
        );
    }
}

fn draw_cell(
    window: &mut Window,
    x: usize,
    y: usize,
    size: usize,
    color: Color,
) {
    window.fill_rect(
        x,
        y,
        size,
        size,
        color,
    );

    let light =
        shade(color, 46);

    let dark =
        shade(color, -58);

    window.fill_rect(
        x,
        y,
        size,
        3,
        light,
    );

    window.fill_rect(
        x,
        y,
        3,
        size,
        light,
    );

    window.fill_rect(
        x,
        y + size - 3,
        size,
        3,
        dark,
    );

    window.fill_rect(
        x + size - 3,
        y,
        3,
        size,
        dark,
    );
}

fn shade(
    color: Color,
    delta: i16,
) -> Color {
    let clamp = |value: i16| -> u8 {
        if value < 0 {
            0
        } else if value > 255 {
            255
        } else {
            value as u8
        }
    };

    let red =
        ((color.0 >> 16) & 0xFF) as i16;

    let green =
        ((color.0 >> 8) & 0xFF) as i16;

    let blue =
        (color.0 & 0xFF) as i16;

    Color::rgb(
        clamp(red + delta),
        clamp(green + delta),
        clamp(blue + delta),
    )
}

fn number_text<'a>(
    value: u32,
    buffer: &'a mut [u8; 12],
) -> &'a str {
    let mut digits = [0u8; 10];

    let mut count = 0usize;

    let mut remaining =
        value;

    loop {
        digits[count] =
            b'0' + (remaining % 10) as u8;

        remaining /= 10;

        count += 1;

        if remaining == 0 || count == digits.len() {
            break;
        }
    }

    let mut length = 0usize;

    while count > 0 {
        count -= 1;

        buffer[length] = digits[count];

        length += 1;
    }

    core::str::from_utf8(&buffer[..length])
        .unwrap_or("0")
}

// ============================================================
// High score
// ============================================================
//
// The score is kept in the boot volume, which lives in RAM, so it
// survives closing and reopening the game until the machine is
// switched off. `TETRIS.HI` holds the number as ASCII digits.

const HIGH_SCORE_PATH: &[u8] = b"TETRIS.HI";

fn load_high_score() -> u32 {
    let mut buffer = [0u8; 16];

    let Some(length) = syscalls::fs_read(HIGH_SCORE_PATH, &mut buffer) else {
        return 0;
    };

    let mut value = 0u32;

    for &byte in &buffer[..length] {
        if !byte.is_ascii_digit() {
            return value;
        }

        value = value
            .saturating_mul(10)
            .saturating_add((byte - b'0') as u32);
    }

    value
}

fn save_high_score(score: u32) {
    let mut buffer = [0u8; 12];

    let digits = number_text(score, &mut buffer);

    match syscalls::fs_write(HIGH_SCORE_PATH, digits.as_bytes()) {
        Some(written) => {
            syscalls::stdout("Tetris: saved high score ");
            syscalls::stdout(digits);
            syscalls::stdout(" (");
            write_number(written as u32);
            syscalls::stdout(" bytes)\n");
        }

        None => {
            syscalls::stderr("Tetris: could not save the high score\n");
        }
    }
}

/// Log a small number without pulling in formatting machinery.
fn write_number(value: u32) {
    let mut buffer = [0u8; 12];

    let digits = number_text(value, &mut buffer);

    syscalls::stdout(digits);
}

// ============================================================
// Entry point
// ============================================================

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
            "Failed to create RheniumOS tetris window!\n",
        );

        syscalls::exit(1);
    }

    syscalls::stdout(
        "RheniumOS: Tetris started\n",
    );

    window.set_title(
        "Tetris",
    );

    let game =
        unsafe { &mut *STATE.0.get() };

    game.high = load_high_score();

    if game.high > 0 {
        syscalls::stdout("Tetris: high score ");
        write_number(game.high);
        syscalls::stdout("\n");
    }

    game.reset(
        uptime_ms() as u32
            ^ (syscalls::getpid() as u32)
                .wrapping_mul(2_654_435_761),
    );

    draw(
        &mut window,
        game,
    );

    window.present();

    let mut last_fall =
        uptime_ms();

    let mut buffer = [0u8; 1];

    loop {
        let mut dirty = false;

        if syscalls::read(
            0,
            &mut buffer,
        ) == 1
        {
            let now =
                uptime_ms();

            if game.handle_key(buffer[0], now) {
                dirty = true;
            }
        }

        let now =
            uptime_ms();

        if !game.over
            && now.saturating_sub(last_fall)
                >= game.gravity_ms()
        {
            game.step();

            last_fall = now;

            dirty = true;
        }

        // ----------------------------------------------------
        // Game over: record a new best score once.
        // ----------------------------------------------------

        if game.over && !game.saved {
            game.saved = true;

            if game.score > game.high {
                game.high = game.score;

                save_high_score(game.high);

                dirty = true;
            }
        }

        if dirty {
            draw(
                &mut window,
                game,
            );

            window.present();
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
