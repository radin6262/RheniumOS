#!/usr/bin/env node
//
// RheniumOS desktop test.
//
// Boots the freshly built UEFI image headlessly in QEMU and checks the
// desktop end to end:
//
//   1. the kernel reports a page-table verified shared mapping for the
//      window the application created
//   2. the application never calls the legacy per-rectangle syscalls,
//      yet its window content is on screen
//   3. the Windows 98 style chrome is composited: a teal desktop, a
//      taskbar along the bottom edge with a Start button and one task
//      button per window, and a beveled window frame with a navy title
//      bar carrying minimize, maximize and close buttons
//   4. typing a key reaches the application and is drawn through the
//      same shared buffer
//   5. the window buttons minimize, restore and close the window, and
//      Start relaunches the terminal
//
// All screen checks use QEMU screendumps, so they verify what the user
// actually sees rather than only that a syscall returned.
//
// Usage:
//
//     node tests/shm-test.mjs [--keep] [--timeout=SECONDS]
//
// Build order matters: the kernel embeds the userspace ELF, so run
// `apps.ps1` before `cargo build`.
//

import { spawn } from 'node:child_process';
import { setTimeout as sleep } from 'node:timers/promises';
import net from 'node:net';
import fs from 'node:fs';
import path from 'node:path';

import { parsePpm, writePng } from './screendump.mjs';

const REPO = path.resolve(import.meta.dirname, '..');

const QEMU = 'C:\\Program Files\\qemu\\qemu-system-x86_64.exe';
const BIOS = 'C:\\Program Files\\qemu\\OVMF.fd';

const OUT_DIR = path.join(REPO, 'target', 'shm-test');
const SERIAL_LOG = path.join(OUT_DIR, 'serial.log');

const QMP_PORT = 45454;

const KEEP = process.argv.includes('--keep');

const timeoutArgument = process.argv.find((value) => value.startsWith('--timeout='));

const BOOT_TIMEOUT_MS = timeoutArgument
    ? Number(timeoutArgument.split('=')[1]) * 1000
    : 90_000;

// The unoptimized kernel rasterizes its font in software and builds the
// wallpaper pixel by pixel, so the first frame can take a while.
const FRAME_TIMEOUT_MS = 60_000;

// ============================================================
// Terminal window geometry
// ============================================================
//
// user/terminal/src/main.rs creates its window at:
//
//     position = (290, 175)
//     size     = (700, 450)
//
// with a 24 pixel title bar drawn above it by the compositor's chrome.

const WINDOW_X = 290;
const WINDOW_Y = 175;
const WINDOW_WIDTH = 700;
const WINDOW_HEIGHT = 450;

const TITLE_BAR_HEIGHT = 24;

const COLOR_BLACK = [0, 0, 0];

// Windows 98 palette used by the desktop chrome.
const WIN98_FACE = [0xc0, 0xc0, 0xc0];
const WIN98_NAVY = [0x00, 0x00, 0x80];
const WIN98_TEAL = [0x00, 0x80, 0x80];
const WIN98_WHITE = [0xff, 0xff, 0xff];

// Start button flag colors.
const WIN98_FLAG = [
    [0xe0, 0x30, 0x2a],
    [0x2e, 0x9e, 0x3c],
    [0x2a, 0x5b, 0xd7],
    [0xf2, 0xc1, 0x0b],
];

// The kernel's font rasterizer antialiases glyphs, so terminal text is a
// range from dark gray to white rather than pure white. Anything
// noticeably brighter than the black window background counts as text.
const TEXT_BRIGHTNESS = 150;

// Notepad window geometry, matching user/notepad/src/main.rs.
const NOTEPAD_X = 320;
const NOTEPAD_Y = 170;
const NOTEPAD_WIDTH = 640;
const NOTEPAD_HEIGHT = 430;

// Start menu geometry, matching kernel/src/wm/chrome.rs: the panel sits
// above the taskbar, left aligned with the Start button, with the
// vertical system banner down its left side and one row per program.
const START_MENU_WIDTH = 190;
const START_MENU_SIDEBAR_WIDTH = 24;
const START_MENU_PADDING = 5;
const START_MENU_ITEM_HEIGHT = 34;
const START_MENU_HEIGHT = START_MENU_PADDING * 2 + START_MENU_ITEM_HEIGHT * 9;


// Where the first typed character is drawn by the terminal:
//
//     local x = CHAR_WIDTH + PROMPT_GAP + TEXT_X = 32
//     local y = TEXT_Y + 3 * LINE_HEIGHT + PROMPT_GAP_Y = 76
//
// The ">" prompt occupies local x 20..29, so this box covers the typed
// character only.
const TYPED_CHARACTER_BOX = {
    x: WINDOW_X + 31,
    y: WINDOW_Y + 75,
    width: 22,
    height: 20,
};

const PROMPT_LINE = {
    x: WINDOW_X + 3,
    y: WINDOW_Y + 60,
    width: WINDOW_WIDTH - 6,
    height: 40,
};

const results = [];

function check(name, ok, detail) {
    results.push({ name, ok, detail });

    console.log(`  [${ok ? 'PASS' : 'FAIL'}] ${name}${detail ? ` -- ${detail}` : ''}`);
}

function findImage() {
    const buildDir = path.join(REPO, 'target', 'debug', 'build');

    if (!fs.existsSync(buildDir)) {
        throw new Error(`no build directory at ${buildDir}; run cargo build first`);
    }

    const candidates = [];

    // Cargo 1.101 uses `build/<pkg>/<hash>/out`; older versions use
    // `build/<pkg>-<hash>/out`. Walk the tree so both layouts work.
    const collect = (dir, depth) => {
        for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
            const full = path.join(dir, entry.name);

            if (entry.isDirectory()) {
                if (depth < 4) {
                    collect(full, depth + 1);
                }
            } else if (entry.name === 'rhenium-uefi.img') {
                candidates.push(full);
            }
        }
    };

    collect(buildDir, 0);

    if (candidates.length === 0) {
        throw new Error('no rhenium-uefi.img found; run cargo build first');
    }

    candidates.sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);

    return candidates[0];
}

// ============================================================
// QMP client
// ============================================================

class Qmp {
    constructor(socket) {
        this.socket = socket;
        this.buffer = '';
        this.pending = new Map();
        this.nextId = 1;

        socket.on('data', (chunk) => this.onData(chunk));
    }

    onData(chunk) {
        this.buffer += chunk.toString('utf8');

        let newline;

        while ((newline = this.buffer.indexOf('\n')) >= 0) {
            const line = this.buffer.slice(0, newline).trim();

            this.buffer = this.buffer.slice(newline + 1);

            if (line.length === 0) {
                continue;
            }

            let message;

            try {
                message = JSON.parse(line);
            } catch {
                continue;
            }

            if (message.id && this.pending.has(message.id)) {
                const { resolve, reject } = this.pending.get(message.id);

                this.pending.delete(message.id);

                if (message.error) {
                    reject(new Error(JSON.stringify(message.error)));
                } else {
                    resolve(message.return);
                }
            }
        }
    }

    command(execute, args) {
        const id = this.nextId++;

        const request = { execute, id };

        if (args) {
            request.arguments = args;
        }

        return new Promise((resolve, reject) => {
            this.pending.set(id, { resolve, reject });

            this.socket.write(`${JSON.stringify(request)}\n`);

            setTimeout(() => {
                if (this.pending.has(id)) {
                    this.pending.delete(id);

                    reject(new Error(`QMP ${execute} timed out`));
                }
            }, 20_000);
        });
    }

    static async connect(port) {
        const deadline = Date.now() + 30_000;

        let socket;

        for (;;) {
            try {
                socket = await new Promise((resolve, reject) => {
                    const candidate = net.connect({ host: '127.0.0.1', port }, () =>
                        resolve(candidate),
                    );

                    candidate.once('error', reject);
                });

                break;
            } catch (error) {
                if (Date.now() > deadline) {
                    throw new Error(`could not open QMP socket: ${error.message}`);
                }

                await sleep(150);
            }
        }

        // The greeting arrives unprompted.
        await sleep(200);

        const qmp = new Qmp(socket);

        await qmp.command('qmp_capabilities');

        return qmp;
    }

    close() {
        this.socket.destroy();
    }
}

// ============================================================
// Serial log
// ============================================================

function readSerial() {
    if (!fs.existsSync(SERIAL_LOG)) {
        return '';
    }

    return fs.readFileSync(SERIAL_LOG, 'utf8');
}

async function waitForSerial(marker, timeoutMs) {
    const deadline = Date.now() + timeoutMs;

    for (;;) {
        const log = readSerial();

        if (log.includes(marker)) {
            return log;
        }

        if (Date.now() > deadline) {
            return null;
        }

        await sleep(100);
    }
}

/// The kernel reports its chrome geometry once at startup:
///
///     WM: chrome ready taskbar=0x20 screen=0x500x0x320 at (0x0,0x2E0)
///
/// `write_usize` prints hexadecimal, so every number is base 16.
function parseChromeGeometry(log) {
    const match = (log ?? '').match(
        /WM: chrome ready taskbar=(0x[0-9a-f]+) screen=(0x[0-9a-f]+)x(0x[0-9a-f]+)/i,
    );

    if (!match) {
        return null;
    }

    return {
        taskbarHeight: Number(match[1]),
        screenWidth: Number(match[2]),
        screenHeight: Number(match[3]),
    };
}

// ============================================================
// Screendumps
// ============================================================

async function capture(qmp, name) {
    const file = path.join(OUT_DIR, name);

    await qmp.command('screendump', { filename: file });

    return parsePpm(file);
}

/// Capture frames until `predicate` holds.
///
/// Returns the matching frame, or the last captured frame with
/// `matched: false` on timeout: the caller reports that as a failed check
/// instead of aborting the run.
async function pollFrame(qmp, name, predicate, timeoutMs) {
    const deadline = Date.now() + timeoutMs;

    let image = await capture(qmp, name);

    while (!predicate(image)) {
        if (Date.now() > deadline) {
            return { image, matched: false };
        }

        await sleep(400);

        image = await capture(qmp, name);
    }

    return { image, matched: true };
}

// ============================================================
// Pixel helpers
// ============================================================

function sameColor(a, b) {
    return a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
}

function closeTo(pixel, color, tolerance) {
    return (
        Math.abs(pixel[0] - color[0]) <= tolerance &&
        Math.abs(pixel[1] - color[1]) <= tolerance &&
        Math.abs(pixel[2] - color[2]) <= tolerance
    );
}

function brightness(pixel) {
    return (pixel[0] + pixel[1] + pixel[2]) / 3;
}

function isText(pixel) {
    return brightness(pixel) * 3 >= TEXT_BRIGHTNESS;
}

const WINDOW_INSIDE = {
    x: WINDOW_X + 3,
    y: WINDOW_Y + 3,
    width: WINDOW_WIDTH - 6,
    height: WINDOW_HEIGHT - 6,
};

function countPixels(image, rect, predicate) {
    let count = 0;

    const x0 = Math.max(0, rect.x);
    const y0 = Math.max(0, rect.y);

    const x1 = Math.min(image.width, rect.x + rect.width);
    const y1 = Math.min(image.height, rect.y + rect.height);

    for (let y = y0; y < y1; y += 1) {
        for (let x = x0; x < x1; x += 1) {
            if (predicate(image.pixel(x, y), x, y)) {
                count += 1;
            }
        }
    }

    return count;
}

function countChanged(before, after, rect) {
    let count = 0;

    for (let y = rect.y; y < rect.y + rect.height; y += 1) {
        for (let x = rect.x; x < rect.x + rect.width; x += 1) {
            if (!sameColor(before.pixel(x, y), after.pixel(x, y))) {
                count += 1;
            }
        }
    }

    return count;
}

// ============================================================
// Main
// ============================================================

async function main() {
    const image = findImage();

    fs.rmSync(OUT_DIR, { recursive: true, force: true });
    fs.mkdirSync(OUT_DIR, { recursive: true });
    fs.writeFileSync(SERIAL_LOG, '');

    console.log('RheniumOS desktop test');
    console.log(`  image:  ${image}`);
    console.log(`  serial: ${SERIAL_LOG}`);
    console.log('');

    const qemu = spawn(
        QEMU,
        [
            '-machine', 'q35',
            '-m', '512M',
            '-bios', BIOS,
            '-drive', `format=raw,file=${image}`,
            '-display', 'none',
            '-serial', `file:${SERIAL_LOG}`,
            '-qmp', `tcp:127.0.0.1:${QMP_PORT},server,nowait`,
            '-no-reboot',
        ],
        { stdio: ['ignore', 'pipe', 'pipe'] },
    );

    let qemuOutput = '';

    qemu.stdout.on('data', (chunk) => {
        qemuOutput += chunk.toString('utf8');
    });

    qemu.stderr.on('data', (chunk) => {
        qemuOutput += chunk.toString('utf8');
    });

    let qmp = null;

    try {
        // ----------------------------------------------------
        // Boot
        // ----------------------------------------------------

        const bootLog = await waitForSerial('ELF LAUNCH: entering ring3', BOOT_TIMEOUT_MS);

        check(
            'kernel reaches the userspace terminal',
            bootLog !== null,
            bootLog === null ? 'serial log has no ring 3 entry' : 'ELF launched into Ring 3',
        );

        if (bootLog === null) {
            throw new Error('boot did not reach userspace');
        }

        // ----------------------------------------------------
        // Shared buffer mapping
        // ----------------------------------------------------

        let log = await waitForSerial('SHARED MEM: window 0x', 30_000);

        // The marker can be observed while the rest of the line is
        // still being written; wait for the line terminator before
        // matching it.
        if (log !== null) {
            await waitForSerial(' BACKED', 5_000);

            log = readSerial();
        }

        check(
            'kernel maps a shared buffer for the window',
            log !== null,
            log === null ? 'no mapping reported' : 'window mapping reported',
        );

        const mappingLine = log?.match(
            /SHARED MEM: window 0x[0-9a-f]+ VA=0x[0-9a-f]+ PA=0x[0-9a-f]+ bytes=0x[0-9a-f]+ BACKED/i,
        )?.[0];

        check(
            'shared mapping verified by a page-table walk',
            Boolean(mappingLine),
            mappingLine ?? 'mapping was not verified',
        );

        const mappingFailures = (log ?? '')
            .split('\n')
            .filter(
                (line) =>
                    line.includes('SHARED MEM') &&
                    (line.includes('FAILED') || line.includes('failed')),
            );

        check(
            'kernel reports no shared mapping failure',
            mappingFailures.length === 0,
            mappingFailures.length === 0 ? 'clean' : mappingFailures.join(' | '),
        );

        // ----------------------------------------------------
        // Chrome geometry
        // ----------------------------------------------------

        const chrome = parseChromeGeometry(log);

        check(
            'compositor reports its chrome geometry',
            chrome !== null && chrome.taskbarHeight > 0,
            chrome === null
                ? 'no chrome geometry in the serial log'
                : `taskbar ${chrome.taskbarHeight}px on a ${chrome.screenWidth}x${chrome.screenHeight} screen`,
        );

        // ----------------------------------------------------
        // First frame
        // ----------------------------------------------------

        qmp = await Qmp.connect(QMP_PORT);

        // ----------------------------------------------------
        // Boot screen: the RheniumOS atom splash is presented before the
        // desktop and stays up while the window manager, PS/2 and
        // USB come online.
        // ----------------------------------------------------

        const atomFrame = await pollFrame(
            qmp,
            'boot.ppm',
            (frame) =>
                countPixels(
                    frame,
                    { x: 0, y: 0, width: frame.width, height: frame.height },
                    (pixel) => closeTo(pixel, [0x3b, 0x8f, 0xd4], 24),
                ) > 4_000,
            20_000,
        );

        check(
            'boot screen shows the RheniumOS atom mark',
            atomFrame.matched,
            atomFrame.matched
                ? 'atom pixels are on the boot splash'
                : 'no atom splash appeared before the desktop',
        );

        if (atomFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-boot.png'), atomFrame.image);
        }

        const barPixels = atomFrame.matched
            ? countPixels(
                atomFrame.image,
                { x: 0, y: 0, width: atomFrame.image.width, height: atomFrame.image.height },
                (pixel) => closeTo(pixel, [0x4e, 0xa6, 0xe0], 8),
            )
            : 0;

        check(
            'boot screen shows the startup progress bar',
            barPixels > 200,
            barPixels > 200
                ? `${barPixels} filled progress-bar pixels on the boot splash`
                : 'no progress bar fill appeared on the boot splash',
        );

        // Wait for a fully composited frame: window content, desktop
        // wallpaper and taskbar together. A screendump taken while the
        // compositor is copying can catch a half-painted desktop.
        const windowDrawn = (frame) =>
            sameColor(frame.pixel(WINDOW_X + 10, WINDOW_Y + 10), COLOR_BLACK) &&
            sameColor(frame.pixel(WINDOW_X + 100, WINDOW_Y + 40), COLOR_BLACK) &&
            sameColor(frame.pixel(5, 5), WIN98_TEAL) &&
            closeTo(frame.pixel(frame.width - 10, frame.height - 5), WIN98_FACE, 4);

        const firstFrame = await pollFrame(qmp, 'before.ppm', windowDrawn, FRAME_TIMEOUT_MS);

        const before = firstFrame.image;

        check(
            'compositor presents the application window',
            firstFrame.matched,
            firstFrame.matched
                ? `window visible on ${before.width}x${before.height} screen`
                : 'no frame with the window appeared',
        );

        const screenFits =
            before.width >= WINDOW_X + WINDOW_WIDTH &&
            before.height >= WINDOW_Y + WINDOW_HEIGHT &&
            chrome !== null;

        check(
            'screendump covers the desktop chrome',
            screenFits,
            `${before.width}x${before.height}`,
        );

        if (!screenFits) {
            return;
        }

        writePng(path.join(OUT_DIR, 'screen.png'), before);

        // ----------------------------------------------------
        // The application must not draw through the legacy
        // per-rectangle syscalls any more.
        // ----------------------------------------------------

        const legacyFill = readSerial().includes('SYS_FILL_RECT syscall used by userspace');
        const legacyDrawRect = readSerial().includes('SYS_DRAW_RECT syscall used by userspace');

        check(
            'application draws rectangles without SYS_FILL_RECT/SYS_DRAW_RECT',
            !legacyFill && !legacyDrawRect,
            legacyFill || legacyDrawRect
                ? 'legacy rectangle syscall was used'
                : 'no legacy rectangle syscall in the serial log',
        );

        // ----------------------------------------------------
        // The screen must show what the application wrote into
        // the shared buffer.
        // ----------------------------------------------------

        const cursorX = Math.floor(before.width / 2);
        const cursorY = Math.floor(before.height / 2);

        const onCursor = (x, y) =>
            x >= cursorX - 2 && x <= cursorX + 16 && y >= cursorY - 2 && y <= cursorY + 20;

        const insidePixels = countPixels(before, WINDOW_INSIDE, () => true);

        const notBackground = countPixels(
            before,
            WINDOW_INSIDE,
            (pixel, x, y) => !onCursor(x, y) && !sameColor(pixel, COLOR_BLACK),
        );

        check(
            'window background reached the screen from the shared buffer',
            notBackground / insidePixels < 0.05,
            `${notBackground} of ${insidePixels} pixels are not the terminal background`,
        );

        const textPixels = countPixels(
            before,
            WINDOW_INSIDE,
            (pixel, x, y) => !onCursor(x, y) && isText(pixel),
        );

        check(
            'terminal text is present inside the window',
            textPixels > 0,
            `${textPixels} text pixels`,
        );

        // ----------------------------------------------------
        // Windows 98 style chrome
        // ----------------------------------------------------

        const taskbar = {
            x: 0,
            y: before.height - chrome.taskbarHeight,
            width: before.width,
            height: chrome.taskbarHeight,
        };

        const taskbarPixels = countPixels(before, taskbar, () => true);

        const taskbarFace = countPixels(
            before,
            taskbar,
            (pixel) => closeTo(pixel, WIN98_FACE, 12),
        );

        check(
            'taskbar spans the bottom edge',
            taskbarFace / taskbarPixels > 0.6,
            `${taskbarFace} of ${taskbarPixels} taskbar pixels are face gray`,
        );

        const startButton = {
            x: 3,
            y: taskbar.y + 3,
            width: 62,
            height: 24,
        };

        const flagPixels = countPixels(
            before,
            startButton,
            (pixel) => WIN98_FLAG.some((color) => closeTo(pixel, color, 12)),
        );

        check(
            'Start button is drawn with its flag',
            flagPixels >= 48,
            `${flagPixels} flag pixels in the Start button`,
        );

        const taskButton = {
            x: 3 + 62 + 4,
            y: taskbar.y + 3,
            width: 150,
            height: 24,
        };

        const taskButtonDark = countPixels(
            before,
            taskButton,
            (pixel) => brightness(pixel) < 80,
        );

        check(
            'taskbar shows a task button for the terminal',
            taskButtonDark > 20,
            `${taskButtonDark} dark pixels in the task button`,
        );

        const titlePixel = before.pixel(WINDOW_X + 100, WINDOW_Y - 10);

        check(
            'window title bar sits above the content',
            sameColor(titlePixel, COLOR_BLACK) === false &&
                titlePixel[2] >= WIN98_NAVY[2] &&
                titlePixel[2] > titlePixel[1],
            `title bar rgb(${titlePixel.join(',')})`,
        );

        const frameRight = WINDOW_X + WINDOW_WIDTH;

        const controlY = WINDOW_Y - 11;

        const closeButton = { x: frameRight - 13, y: controlY };
        const zoomButton = { x: closeButton.x - 18, y: controlY };
        const minimizeButton = { x: closeButton.x - 36, y: controlY };

        const controlArea = {
            x: minimizeButton.x - 10,
            y: controlY - 10,
            width: 72,
            height: 20,
        };

        const controlGlyphs = countPixels(
            before,
            controlArea,
            (pixel) => brightness(pixel) < 70,
        );

        const controlFace = countPixels(
            before,
            controlArea,
            (pixel) => closeTo(pixel, WIN98_FACE, 16) || closeTo(pixel, WIN98_WHITE, 16),
        );

        check(
            'minimize, maximize and close buttons are drawn in the title bar',
            controlGlyphs > 20 && controlFace > 300,
            `${controlGlyphs} glyph pixels and ${controlFace} button pixels on the right of the title bar`,
        );

        // Beveled frame: the very corner is frame border, a few
        // pixels inside is window content.
        const cornerPixel = before.pixel(WINDOW_X + 1, WINDOW_Y + WINDOW_HEIGHT - 2);

        const cornerInside = before.pixel(WINDOW_X + 8, WINDOW_Y + WINDOW_HEIGHT - 8);

        check(
            'window frame is a raised 3D border',
            !sameColor(cornerPixel, COLOR_BLACK) && sameColor(cornerInside, COLOR_BLACK),
            `corner rgb(${cornerPixel.join(',')}), inside rgb(${cornerInside.join(',')})`,
        );

        const desktopPixel = before.pixel(20, 20);

        check(
            'desktop wallpaper is classic teal',
            closeTo(desktopPixel, WIN98_TEAL, 4),
            `desktop rgb(${desktopPixel.join(',')})`,
        );

        // ----------------------------------------------------
        // Typing must reach the application and be drawn
        // through the same shared buffer.
        // ----------------------------------------------------

        const emptyBox = countPixels(before, TYPED_CHARACTER_BOX, (pixel) => isText(pixel));

        check(
            'prompt line is empty before typing',
            emptyBox === 0,
            `${emptyBox} text pixels where the typed character goes`,
        );

        const sendKey = async (down) => {
            await qmp.command('input-send-event', {
                events: [
                    {
                        type: 'key',
                        data: {
                            down,
                            key: { type: 'qcode', data: 'a' },
                        },
                    },
                ],
            });
        };

        await sendKey(true);
        await sleep(60);
        await sendKey(false);

        const typedFrame = await pollFrame(
            qmp,
            'after.ppm',
            (frame) => countPixels(frame, TYPED_CHARACTER_BOX, (pixel) => isText(pixel)) > 0,
            20_000,
        );

        const typed = typedFrame.image;

        const typedPixels = countPixels(typed, TYPED_CHARACTER_BOX, (pixel) => isText(pixel));

        check(
            'typed key reaches the application and is drawn',
            typedPixels > 0,
            typedPixels > 0
                ? `${typedPixels} text pixels in the typed character box`
                : 'nothing appeared where the typed character goes',
        );

        const changed = countChanged(before, typed, PROMPT_LINE);

        check(
            'keystroke repaints the prompt line through the shared buffer',
            changed > 0,
            `${changed} pixels changed on the prompt line`,
        );

        // ----------------------------------------------------
        // The boot volume is mounted and reachable from
        // userspace: type "ls" and watch the kernel answer the
        // filesystem syscall.
        // ----------------------------------------------------

        const kernelLog = readSerial();

        const mounted = kernelLog?.match(/FS: mounted (FAT\d+) volume[^\n]*/i)?.[0];

        check(
            'kernel mounts the FAT files volume',
            Boolean(mounted),
            mounted ?? 'no FAT mount in the serial log',
        );

        const listed = kernelLog?.match(/FS: file HelloWorld\.[Tt][Xx][Tt] size=[^\n]*/)?.[0];

        check(
            'files volume exposes the extra files',
            Boolean(listed),
            listed ?? 'HelloWorld.txt missing from the boot log',
        );

        const typeCharacter = async (qcode) => {
            await qmp.command('input-send-event', {
                events: [
                    {
                        type: 'key',
                        data: { down: true, key: { type: 'qcode', data: qcode } },
                    },
                ],
            });

            await sleep(40);

            await qmp.command('input-send-event', {
                events: [
                    {
                        type: 'key',
                        data: { down: false, key: { type: 'qcode', data: qcode } },
                    },
                ],
            });

            await sleep(40);
        };

        // Remove the character typed above, then run ls.
        await typeCharacter('backspace');
        await typeCharacter('l');
        await typeCharacter('s');
        await typeCharacter('ret');

        const fsListLog = await waitForSerial('SYS_FS_LIST: bytes=', 20_000);

        check(
            'terminal ls reaches the FAT volume through a syscall',
            fsListLog !== null,
            fsListLog !== null
                ? 'kernel served SYS_FS_LIST'
                : 'no SYS_FS_LIST in the serial log',
        );

        for (const qcode of ['c', 'a', 't', 'spc', 'h', 'e', 'l', 'l', 'o', 'dot', 't', 'x', 't', 'ret']) {
            await typeCharacter(qcode);
        }

        const fsReadLog = await waitForSerial('SYS_FS_READ: ', 20_000);

        check(
            'terminal cat reads a file through a syscall',
            fsReadLog !== null,
            fsReadLog !== null
                ? `kernel served SYS_FS_READ\n${fsReadLog.trim()}`
                : 'no SYS_FS_READ in the serial log',
        );

        // ----------------------------------------------------
        // Window controls: minimize with the first title bar
        // button, restore from the taskbar, then close.
        // ----------------------------------------------------

        let pointerX = Math.floor(before.width / 2);
        let pointerY = Math.floor(before.height / 2);

        const moveTo = async (x, y) => {
            let remainingX = Math.round(x - pointerX);
            let remainingY = Math.round(y - pointerY);

            while (remainingX !== 0 || remainingY !== 0) {
                const stepX = Math.max(-95, Math.min(95, remainingX));
                const stepY = Math.max(-95, Math.min(95, remainingY));

                await qmp.command('input-send-event', {
                    events: [
                        { type: 'rel', data: { axis: 'x', value: stepX } },
                        { type: 'rel', data: { axis: 'y', value: stepY } },
                    ],
                });

                await sleep(25);

                remainingX -= stepX;
                remainingY -= stepY;

                pointerX += stepX;
                pointerY += stepY;
            }
        };

        const pressLeft = async () => {
            await sleep(120);

            await qmp.command('input-send-event', {
                events: [{ type: 'btn', data: { down: true, button: 'left' } }],
            });

            await sleep(80);
        };

        const releaseLeft = async () => {
            await qmp.command('input-send-event', {
                events: [{ type: 'btn', data: { down: false, button: 'left' } }],
            });

            await sleep(80);
        };

        const clickLeft = async () => {
            // Let hover redraws settle: PS/2 packets are dropped while the
            // controller's single-byte buffer is full, so pressing while the
            // compositor is busy can lose the press.
            await sleep(120);

            await qmp.command('input-send-event', {
                events: [{ type: 'btn', data: { down: true, button: 'left' } }],
            });

            await sleep(80);

            await qmp.command('input-send-event', {
                events: [{ type: 'btn', data: { down: false, button: 'left' } }],
            });
        };

        const windowHidden = (frame) =>
            countPixels(frame, WINDOW_INSIDE, (pixel) => sameColor(pixel, COLOR_BLACK)) < 1000;

        const taskButtonCenter = {
            x: 3 + 62 + 4 + 75,
            y: taskbar.y + 15,
        };

        const startButtonCenter = {
            x: 3 + 31,
            y: taskbar.y + 15,
        };

        const startMenuX = 3;
        const startMenuY = taskbar.y - START_MENU_HEIGHT - 1;

        const startMenuItemCenter = (index) => ({
            x: startMenuX + Math.floor(START_MENU_WIDTH / 2),
            y:
                startMenuY +
                START_MENU_PADDING +
                START_MENU_ITEM_HEIGHT * index +
                Math.floor(START_MENU_ITEM_HEIGHT / 2),
        });

        // A click can be lost while the compositor redraws, and the Start
        // button toggles: a lost press followed by a blind second click
        // closes the menu the test expects to be open. Check the banner
        // after every press and press again until the menu is really up.
        const startMenuIsOpen = async () => {
            const frame = await capture(qmp, 'start-menu-probe.ppm');

            return (
                countPixels(
                    frame,
                    {
                        x: startMenuX + 2,
                        y: startMenuY + 40,
                        width: START_MENU_SIDEBAR_WIDTH,
                        height: START_MENU_HEIGHT - 44,
                    },
                    (pixel) => pixel[2] > 150 && pixel[0] < 40 && pixel[1] < 160,
                ) > 800
            );
        };

        const openStartMenu = async () => {
            for (let attempt = 0; attempt < 4; attempt += 1) {
                await moveTo(startButtonCenter.x, startButtonCenter.y);
                await clickLeft();
                await sleep(700);

                if (await startMenuIsOpen()) {
                    return;
                }
            }
        };

        // Windows 98 always shows the button glyphs.
        await moveTo(minimizeButton.x, minimizeButton.y);

        const closeGlyphBox = {
            x: closeButton.x - 5,
            y: closeButton.y - 5,
            width: 10,
            height: 10,
        };

        const isCloseGlyph = (pixel) => brightness(pixel) < 70;

        const controlsFrame = await pollFrame(
            qmp,
            'controls.ppm',
            (frame) => countPixels(frame, closeGlyphBox, isCloseGlyph) > 3,
            15_000,
        );

        check(
            'window buttons show their glyphs in the title bar',
            controlsFrame.matched,
            controlsFrame.matched
                ? 'minimize, maximize and close symbols are drawn'
                : 'no window button glyphs appeared in the title bar',
        );

        if (controlsFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-controls.png'), controlsFrame.image);
        }

        // A PS/2 press can be dropped while the controller is busy, so
        // retry the click before calling the button broken.
        let minimizedFrame = { matched: false };

        for (let attempt = 0; attempt < 3 && !minimizedFrame.matched; attempt += 1) {
            await moveTo(minimizeButton.x, minimizeButton.y);
            await clickLeft();

            minimizedFrame = await pollFrame(qmp, 'minimized.ppm', windowHidden, 6_000);
        }

        check(
            'minimize button hides the window',
            minimizedFrame.matched,
            minimizedFrame.matched
                ? 'window removed from the desktop, buffer kept'
                : 'window is still visible after the minimize click',
        );

        if (minimizedFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-minimized.png'), minimizedFrame.image);
        }

        // Restore from the window's taskbar button.
        await moveTo(taskButtonCenter.x, taskButtonCenter.y);
        await clickLeft();

        const restoredFrame = await pollFrame(qmp, 'restored.ppm', windowDrawn, 15_000);

        check(
            'taskbar button restores the minimized window',
            restoredFrame.matched,
            restoredFrame.matched
                ? 'Terminal window is visible again'
                : 'clicking the task button did not bring the window back',
        );

        // Close.
        let closedFrame = { matched: false };

        for (let attempt = 0; attempt < 3 && !closedFrame.matched; attempt += 1) {
            await moveTo(closeButton.x, closeButton.y);
            await clickLeft();

            closedFrame = await pollFrame(qmp, 'closed.ppm', windowHidden, 6_000);
        }

        check(
            'close button closes the window',
            closedFrame.matched,
            closedFrame.matched
                ? 'window removed from the desktop'
                : 'window is still visible after the close click',
        );

        if (closedFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-closed.png'), closedFrame.image);
        }

        // ----------------------------------------------------
        // Closing must quit the process and return its memory,
        // not just hide the window.
        // ----------------------------------------------------

        const quitLog = readSerial();

        check(
            'closing quits the owning process',
            /process: PID=0x[0-9a-f]+ (terminated|exited)/i.test(quitLog),
            quitLog.match(/process: PID=0x[0-9a-f]+[^\n]*/i)?.[0] ?? 'no process exit in the serial log',
        );

        const releasedWindow = quitLog.match(
            /WM: release window 0x[0-9a-f]+ buffer-bytes=0x([0-9a-f]+)/i,
        );

        check(
            'closing returns the window buffer to the allocator',
            releasedWindow !== null && Number(`0x${releasedWindow[1]}`) >= 4096,
            releasedWindow === null
                ? 'no window buffer release in the serial log'
                : `released ${Number(`0x${releasedWindow[1]}`)} bytes`,
        );

        const releasedSpace = quitLog.match(
            /MEM: released address space pages=0x([0-9a-f]+)/i,
        );

        check(
            'closing releases the process address space',
            releasedSpace !== null && Number(`0x${releasedSpace[1]}`) > 0,
            releasedSpace === null
                ? 'no address-space release in the serial log'
                : `${Number(`0x${releasedSpace[1]}`)} pages returned`,
        );

        // ----------------------------------------------------
        // The Start menu must open above the taskbar and list the
        // applications, and its Terminal entry starts a fresh
        // process on the idle desktop.
        // ----------------------------------------------------

        await openStartMenu();

        const menuFrame = await pollFrame(
            qmp,
            'start-menu.ppm',
            (frame) =>
                countPixels(
                    frame,
                    {
                        x: startMenuX + 2,
                        y: startMenuY + 40,
                        width: START_MENU_SIDEBAR_WIDTH,
                        height: START_MENU_HEIGHT - 44,
                    },
                    (pixel) => pixel[2] > 150 && pixel[0] < 40 && pixel[1] < 160,
                ) > 800,
            15_000,
        );

        check(
            'Start button opens a Start menu above the taskbar',
            menuFrame.matched,
            menuFrame.matched
                ? 'the menu panel and its blue banner are on screen'
                : 'no Start menu panel appeared after clicking Start',
        );

        const menuLabels = menuFrame.matched
            ? countPixels(
                  menuFrame.image,
                  {
                      x: startMenuX + START_MENU_SIDEBAR_WIDTH + 6,
                      y: startMenuY + START_MENU_PADDING,
                      width: START_MENU_WIDTH - START_MENU_SIDEBAR_WIDTH - 12,
                      height: START_MENU_ITEM_HEIGHT * 2,
                  },
                  (pixel) => brightness(pixel) < 55,
              )
            : 0;

        check(
            'Start menu lists the applications',
            menuFrame.matched && menuLabels > 60,
            `${menuLabels} label pixels in the menu entries`,
        );

        if (menuFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-start-menu.png'), menuFrame.image);
        }

        await moveTo(startMenuItemCenter(0).x, startMenuItemCenter(0).y);
        await sleep(200);
        await clickLeft();

        const relaunchedFrame = await pollFrame(qmp, 'relaunched.ppm', windowDrawn, 25_000);

        check(
            'Start menu Terminal entry launches Terminal from the idle desktop',
            relaunchedFrame.matched &&
                /(DESKTOP: launching terminal|LAUNCH: starting Terminal)/.test(readSerial()),
            relaunchedFrame.matched
                ? 'a new Terminal window is visible after the quit'
                : 'no window appeared after clicking the menu entry',
        );

        if (relaunchedFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-relaunched.png'), relaunchedFrame.image);
        }

        // The fresh window must get its pixels back from the block the
        // closed window returned, which proves the RAM was reclaimed
        // rather than merely hidden.
        const mappings = [
            ...readSerial().matchAll(
                /SHARED MEM: window 0x[0-9a-f]+ VA=0x[0-9a-f]+ PA=(0x[0-9a-f]+)/gi,
            ),
        ].map((match) => match[1]);

        check(
            'the released window buffer is reused by the new process',
            mappings.length >= 2 && mappings.at(-1) === mappings[0],
            mappings.length >= 2
                ? `first PA ${mappings[0]}, relaunched PA ${mappings.at(-1)}`
                : 'the relaunched window never mapped a buffer',
        );

        const pageTables = [
            ...readSerial().matchAll(/CR3=(0x[0-9a-f]+) RIP=/gi),
        ].map((match) => match[1]);

        check(
            'the released page tables are reused by the new process',
            pageTables.length >= 2 && pageTables.at(-1) === pageTables[0],
            pageTables.length >= 2
                ? `first CR3 ${pageTables[0]}, relaunched CR3 ${pageTables.at(-1)}`
                : 'the relaunched process never entered Ring 3',
        );

        // ----------------------------------------------------
        // Two applications at once: the Start menu opens the File
        // Explorer while the Terminal keeps running.
        // ----------------------------------------------------

        const isExplorerBackground = (pixel) => closeTo(pixel, [0x1e, 0x1e, 0x26], 6);

        // A click can be lost while the compositor is redrawing, so the
        // whole menu sequence is retried before the check fails.
        let explorerFrame = { matched: false };

        for (let attempt = 0; attempt < 3 && !explorerFrame.matched; attempt += 1) {
            await openStartMenu();
            await moveTo(startMenuItemCenter(1).x, startMenuItemCenter(1).y);
            await sleep(300);
            await clickLeft();

            explorerFrame = await pollFrame(
                qmp,
                'explorer.ppm',
                (frame) => countPixels(frame, WINDOW_INSIDE, isExplorerBackground) > 100_000,
                10_000,
            );
        }

        check(
            'Start menu opens the File Explorer while Terminal runs',
            explorerFrame.matched && readSerial().includes('LAUNCH: starting Explorer'),
            explorerFrame.matched
                ? 'the File Explorer window is on screen with Terminal still open'
                : 'no File Explorer window appeared while Terminal was running',
        );

        const explorerSerial = readSerial().split('LAUNCH: starting Explorer').at(-1) ?? '';

        const explorerMappedWindow = /SHARED MEM: window 0x[0-9a-f]+/.test(explorerSerial);

        check(
            'the new application maps its own window while the first stays open',
            explorerFrame.matched && explorerMappedWindow,
            explorerMappedWindow
                ? 'a second process created a window of its own'
                : 'no window mapping from the second process',
        );

        // Minimizing the File Explorer must reveal the Terminal window
        // underneath: both processes own a live window at the same time.
        await moveTo(minimizeButton.x, minimizeButton.y);
        await clickLeft();

        const behindFrame = await pollFrame(
            qmp,
            'two-apps-back.ppm',
            (frame) =>
                countPixels(frame, WINDOW_INSIDE, (pixel) => sameColor(pixel, COLOR_BLACK)) > 100_000,
            15_000,
        );

        check(
            'minimizing the File Explorer reveals the running Terminal',
            behindFrame.matched,
            behindFrame.matched
                ? 'both applications hold a window at the same time'
                : 'the Terminal window did not reappear behind the File Explorer',
        );

        if (behindFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-two-apps.png'), behindFrame.image);
        }

        // Restore it from its own task button: with two windows the
        // buttons are 150 pixels wide, Terminal first, Explorer second.
        const explorerTaskButtonCenter = {
            x: 3 + 62 + 4 + 150 + 3 + 75,
            y: taskbar.y + 15,
        };

        await moveTo(explorerTaskButtonCenter.x, explorerTaskButtonCenter.y);
        await clickLeft();

        const explorerBackFrame = await pollFrame(
            qmp,
            'two-apps-front.ppm',
            (frame) => countPixels(frame, WINDOW_INSIDE, isExplorerBackground) > 100_000,
            15_000,
        );

        check(
            'the taskbar restores the File Explorer above the Terminal',
            explorerBackFrame.matched,
            explorerBackFrame.matched
                ? 'two task buttons drive two live windows'
                : 'clicking the second task button did not raise the File Explorer',
        );

        const explorerLog = readSerial();

        check(
            'File Explorer probes the mounted volumes when it opens',
            /SYS_FS_LIST_DIR: /i.test(explorerLog),
            explorerLog.match(/SYS_FS_LIST_DIR:[^\n]*/i)?.[0] ??
                'no SYS_FS_LIST_DIR in the serial log',
        );

        if (explorerFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-explorer.png'), explorerFrame.image);
        }

        // The window opens on the drive list. Open the RAM Disk entry, which
        // lists the boot volume root.
        let rootLog = null;

        for (let attempt = 0; attempt < 3 && rootLog === null; attempt += 1) {
            await moveTo(WINDOW_X + 120, WINDOW_Y + 106 + 10);
            await clickLeft();

            rootLog = await waitForSerial('SYS_FS_LIST_DIR: / bytes=', 4_000);
        }

        check(
            'clicking the RAM Disk drive lists the boot volume',
            rootLog !== null,
            rootLog?.match(/SYS_FS_LIST_DIR: \/ bytes=[^\n]*/i)?.[0] ??
                'no root listing after opening the drive',
        );

        // Open the first row (DOCS/ sorts before the files), then come back
        // with Up: the preview click below then also proves navigation.
        let directoryLog = null;

        for (let attempt = 0; attempt < 3 && directoryLog === null; attempt += 1) {
            await moveTo(WINDOW_X + 120, WINDOW_Y + 106 + 10);
            await clickLeft();

            directoryLog = await waitForSerial('SYS_FS_LIST_DIR: DOCS/', 4_000);
        }

        check(
            'clicking a directory lists its contents',
            directoryLog !== null,
            directoryLog?.match(/SYS_FS_LIST_DIR: DOCS\/[^\n]*/i)?.[0] ??
                'no directory listing for DOCS/',
        );

        await moveTo(WINDOW_X + 18 + 23, WINDOW_Y + 58 + 10);
        await clickLeft();

        await sleep(300);

        // Click the HelloWorld.txt row to preview it. The directories
        // come first (DOCS/, FONTS/, PICTURES/), then the files:
        // Beta.txt, FONT.CFG, and HelloWorld.txt is row five.
        let previewLog = null;

        for (let attempt = 0; attempt < 3 && previewLog === null; attempt += 1) {
            await moveTo(WINDOW_X + 120, WINDOW_Y + 106 + 22 * 5 + 10);
            await clickLeft();

            previewLog = await waitForSerial('SYS_FS_READ: HelloWorld.txt', 4_000);
        }

        check(
            'clicking a file previews it',
            previewLog !== null,
            previewLog?.match(/SYS_FS_READ:[^\n]*/i)?.[0] ??
                'no SYS_FS_READ after clicking the file',
        );

        const previewPane = {
            // Inside the pane border: only the preview text is bright here.
            x: WINDOW_X + 432,
            y: WINDOW_Y + 94,
            width: 250,
            height: 312,
        };

        const previewFrame = await pollFrame(
            qmp,
            'explorer-preview.ppm',
            (frame) => countPixels(frame, previewPane, (pixel) => brightness(pixel) > 200) > 2_000,
            10_000,
        );

        check(
            'the preview pane shows the file contents',
            previewFrame.matched,
            previewFrame.matched
                ? 'preview text is on screen'
                : 'no preview text appeared in the pane',
        );

        if (previewFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-explorer-preview.png'), previewFrame.image);
        }

        // Close the explorer again: its window sits where the terminal
        // window was, so the same control coordinates apply. A click can be
        // lost while the application is redrawing, so retry a few times.
        let explorerClosed = { matched: false };

        await sleep(500);

        for (let attempt = 0; attempt < 3 && !explorerClosed.matched; attempt += 1) {
            await moveTo(closeButton.x, closeButton.y);
            await clickLeft();

            explorerClosed = await pollFrame(
                qmp,
                'explorer-closed.ppm',
                (frame) => countPixels(frame, WINDOW_INSIDE, isExplorerBackground) < 5_000,
                6_000,
            );
        }

        check(
            'closing the File Explorer returns to the desktop',
            explorerClosed.matched,
            explorerClosed.matched
                ? 'File Explorer removed from the desktop'
                : 'File Explorer is still visible after the close click',
        );

        // ----------------------------------------------------
        // Notepad: a third application, opened from the Start
        // menu while the Terminal keeps running.
        // ----------------------------------------------------

        const notepadStatus = (offsetX, offsetY) => ({
            x: NOTEPAD_X + offsetX,
            y: NOTEPAD_Y + offsetY + NOTEPAD_HEIGHT - 22,
            width: NOTEPAD_WIDTH,
            height: 22,
        });

        const isStatusFace = (pixel) => closeTo(pixel, [0x3a, 0x3a, 0x46], 8);

        await openStartMenu();
        await moveTo(startMenuItemCenter(2).x, startMenuItemCenter(2).y);
        await sleep(200);
        await clickLeft();

        const notepadFrame = await pollFrame(
            qmp,
            'notepad.ppm',
            (frame) => countPixels(frame, notepadStatus(0, 0), isStatusFace) > 5_000,
            25_000,
        );

        check(
            'Start menu opens Notepad while the Terminal runs',
            notepadFrame.matched && readSerial().includes('LAUNCH: starting Notepad'),
            notepadFrame.matched
                ? 'the Notepad window is on screen'
                : 'no Notepad window appeared after clicking the menu entry',
        );

        if (notepadFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-notepad.png'), notepadFrame.image);
        }

        const notepadPage = {
            x: NOTEPAD_X + 10,
            y: NOTEPAD_Y + 10,
            width: NOTEPAD_WIDTH - 20,
            height: 120,
        };

        // A keystroke can be dropped as well, so type until the page changes.
        let notepadTyped = { matched: false };

        for (let attempt = 0; attempt < 3 && !notepadTyped.matched; attempt += 1) {
            await typeCharacter('n');

            notepadTyped = await pollFrame(
                qmp,
                'notepad-typed.ppm',
                (frame) => countChanged(notepadFrame.image, frame, notepadPage) > 20,
                5_000,
            );
        }

        check(
            'typing draws into the Notepad page',
            notepadTyped.matched,
            notepadTyped.matched
                ? 'the typed character reached the page'
                : 'no text appeared after typing',
        );

        // ----------------------------------------------------
        // Saving: the Save button writes NOTES.TXT into the
        // RAM volume with SYS_FS_WRITE.
        // ----------------------------------------------------

        // SAVE_X / SAVE_Y from user/notepad/src/main.rs: a 72x16
        // button in the status bar, 8 pixels from the right edge.
        const notepadSave = {
            x: NOTEPAD_X + NOTEPAD_WIDTH - 72 - 8 + 36,
            y: NOTEPAD_Y + NOTEPAD_HEIGHT - 22 + 3 + 8,
        };

        // A click can be lost while the app is redrawing, so retry a
        // few times before giving up.
        let notepadSaved = null;

        for (let attempt = 0; attempt < 4 && !notepadSaved; attempt += 1) {
            await moveTo(notepadSave.x, notepadSave.y);
            await clickLeft();

            notepadSaved = await waitForSerial('Notepad: saved NOTES.TXT', 3_000);
        }

        check(
            'Notepad writes the page to the boot volume',
            Boolean(notepadSaved) &&
                /SYS_FS_WRITE: NOTES\.TXT bytes=0x0*[1-9a-f]/i.test(readSerial()),
            notepadSaved?.match(/SYS_FS_WRITE:[^\n]*/i)?.[0] ??
                'no SYS_FS_WRITE: NOTES.TXT in the serial log',
        );

        {
            await sleep(600);

            const savedFrame = await capture(qmp, 'notepad-saved.ppm');
            writePng(path.join(OUT_DIR, 'screen-notepad-saved.png'), savedFrame);
        }

        // ----------------------------------------------------
        // Reading back: close Notepad, open it again and check the
        // saved page is loaded from the volume.
        // ----------------------------------------------------

        // A click can be lost while the compositor is redrawing, so the
        // close and the reopen are both retried until they take.
        let notepadClosed = { matched: false };

        for (let attempt = 0; attempt < 3 && !notepadClosed.matched; attempt += 1) {
            await moveTo(NOTEPAD_X + NOTEPAD_WIDTH - 13, NOTEPAD_Y - 11);
            await clickLeft();

            notepadClosed = await pollFrame(
                qmp,
                'notepad-closed.ppm',
                (frame) => countPixels(frame, notepadStatus(0, 0), isStatusFace) < 1_000,
                4_000,
            );
        }

        let notepadReloaded = null;

        for (let attempt = 0; attempt < 3 && !notepadReloaded; attempt += 1) {
            await openStartMenu();
            await moveTo(startMenuItemCenter(2).x, startMenuItemCenter(2).y);
            await sleep(200);
            await clickLeft();

            notepadReloaded = await waitForSerial('Notepad: loaded NOTES.TXT', 4_000);
        }

        check(
            'a saved page is loaded again when Notepad restarts',
            Boolean(notepadReloaded),
            notepadReloaded
                ? 'the page came back from the volume'
                : 'no Notepad: loaded NOTES.TXT after reopening the app',
        );

        await pollFrame(
            qmp,
            'notepad-reopened.ppm',
            (frame) => countPixels(frame, notepadStatus(0, 0), isStatusFace) > 5_000,
            10_000,
        );

        // ----------------------------------------------------
        // Dragging: a title bar press moves the window.
        // ----------------------------------------------------

        await moveTo(NOTEPAD_X + 200, NOTEPAD_Y - 12);
        await pressLeft();
        await moveTo(NOTEPAD_X + 260, NOTEPAD_Y - 62);
        await releaseLeft();

        const draggedFrame = await pollFrame(
            qmp,
            'notepad-dragged.ppm',
            (frame) =>
                countPixels(frame, notepadStatus(60, -50), isStatusFace) > 5_000 &&
                countPixels(frame, notepadStatus(0, 0), isStatusFace) < 1_000,
            15_000,
        );

        check(
            'dragging the title bar moves the window',
            draggedFrame.matched,
            draggedFrame.matched
                ? 'the window followed the pointer'
                : 'the window did not move with the title bar drag',
        );

        if (draggedFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-notepad-dragged.png'), draggedFrame.image);
        }

        // ----------------------------------------------------
        // Tetris: the fourth Start menu entry.
        // ----------------------------------------------------

        const TETRIS_X = 440;
        const TETRIS_Y = 140;

        const TETRIS_BOARD = {
            x: TETRIS_X + 12,
            y: TETRIS_Y + 12,
            width: 220,
            height: 440,
        };

        const TETRIS_PIECES = [
            [0x28, 0xc8, 0xe0],
            [0xf0, 0xc0, 0x28],
            [0xa8, 0x54, 0xd8],
            [0x48, 0xc8, 0x58],
            [0xe0, 0x48, 0x48],
            [0x38, 0x64, 0xe0],
            [0xf0, 0x8c, 0x28],
        ];

        const isBoardFace = (pixel) => closeTo(pixel, [0x1a, 0x1a, 0x26], 6);

        const isPiece = (pixel) => TETRIS_PIECES.some((color) => closeTo(pixel, color, 20));

        // The press that follows a title bar drag can be lost, so the
        // menu sequence is retried until the board appears.
        let tetrisFrame = { matched: false };

        for (let attempt = 0; attempt < 3 && !tetrisFrame.matched; attempt += 1) {
            await openStartMenu();
            await moveTo(startMenuItemCenter(3).x, startMenuItemCenter(3).y);
            await sleep(200);
            await clickLeft();

            tetrisFrame = await pollFrame(
                qmp,
                'tetris.ppm',
                (frame) =>
                    countPixels(frame, TETRIS_BOARD, isBoardFace) > 20_000 &&
                    countPixels(frame, TETRIS_BOARD, isPiece) > 300,
                10_000,
            );
        }

        check(
            'Start menu opens Tetris with a piece on the board',
            tetrisFrame.matched && readSerial().includes('LAUNCH: starting Tetris'),
            tetrisFrame.matched
                ? 'the board and a falling piece are drawn'
                : 'no Tetris board appeared after clicking the menu entry',
        );

        if (tetrisFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-tetris.png'), tetrisFrame.image);
        }

        check(
            'Tetris writes to stdout',
            readSerial().includes('RheniumOS: Tetris started'),
            readSerial().includes('RheniumOS: Tetris started')
                ? 'the startup line reached the kernel log through SYS_WRITE'
                : 'no write from Tetris appeared in the serial log',
        );

        // The piece must move left on 'a' (arrows and A/D both work).
        await typeCharacter('a');

        const movedFrame = await pollFrame(
            qmp,
            'tetris-moved.ppm',
            (frame) => countChanged(tetrisFrame.image, frame, TETRIS_BOARD) > 200,
            3_000,
        );

        check(
            'keystroke moves the Tetris piece',
            movedFrame.matched,
            movedFrame.matched
                ? 'the board repainted after pressing A'
                : 'the board did not change after pressing A',
        );

        if (movedFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-tetris-moved.png'), movedFrame.image);
        }

        // ----------------------------------------------------
        // High score: hard-drop pieces until the stack tops out,
        // then check the game wrote the score to TETRIS.HI.
        // ----------------------------------------------------

        let tetrisSaved = null;

        for (let attempt = 0; attempt < 90 && !tetrisSaved; attempt += 1) {
            await typeCharacter('spc');
            await sleep(80);

            tetrisSaved =
                readSerial().match(/Tetris: saved high score \d+ \(\d+ bytes\)/)?.[0] ?? null;
        }

        check(
            'Tetris saves the high score to the boot volume',
            Boolean(tetrisSaved) &&
                /SYS_FS_WRITE: TETRIS\.HI bytes=0x0*[1-9a-f]/i.test(readSerial()),
            tetrisSaved ?? 'the game over never wrote a high score',
        );

        // ----------------------------------------------------
        // Pictures: the fifth Start menu entry. The window must show
        // the PNG from the boot volume, decoded by the SDK.
        // ----------------------------------------------------

        // Content rect inset by the Pictures window margin, clear of
        // the frame and the status line.
        const PICTURES_WINDOW = { x: 306, y: 122, width: 408, height: 316 };

        // Palettes of the two sample PNGs in files/PICTURES.
        const PICTURE_COLORS = [
            [0x3b, 0x8f, 0xd4],
            [0x2e, 0x9e, 0x3c],
            [0xf2, 0xc1, 0x0b],
            [0xe0, 0x30, 0x2a],
            [0xf2, 0xf5, 0xfa],
        ];

        const picturesVisible = (frame) =>
            PICTURE_COLORS.filter(
                (color) =>
                    countPixels(frame, PICTURES_WINDOW, (pixel) => closeTo(pixel, color, 12)) >
                    1_500,
            ).length >= 2;

        // A click can be lost while the compositor is redrawing, so the
        // whole menu sequence is retried before the check fails.
        let picturesFrame = { matched: false };

        for (let attempt = 0; attempt < 3 && !picturesFrame.matched; attempt += 1) {
            await openStartMenu();
            await moveTo(startMenuItemCenter(4).x, startMenuItemCenter(4).y);
            await sleep(200);
            await clickLeft();

            picturesFrame = await pollFrame(qmp, 'pictures.ppm', picturesVisible, 8_000);
        }

        check(
            'Start menu opens Pictures with a decoded PNG',
            picturesFrame.matched && readSerial().includes('LAUNCH: starting Pictures'),
            picturesFrame.matched
                ? 'the picture colours from the PNG are on screen'
                : 'no decoded picture appeared after clicking the menu entry',
        );

        if (picturesFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-pictures.png'), picturesFrame.image);
        }

        // The first picture is 900x700, far larger than the window:
        // all three of its bands must be visible, which only happens
        // when the viewer downscales instead of clipping.
        const bands = picturesFrame.matched
            ? PICTURE_COLORS.slice(0, 3).map((color) =>
                countPixels(
                    picturesFrame.image,
                    PICTURES_WINDOW,
                    (pixel) => closeTo(pixel, color, 12),
                ),
            )
            : [0, 0, 0];

        check(
            'downscales a picture larger than the window',
            bands.every((count) => count > 8_000),
            bands.every((count) => count > 8_000)
                ? `all three bands visible: ${bands.join(', ')} pixels`
                : `bands on screen: ${bands.join(', ')}`,
        );

        // N cycles to the second picture in PICTURES/.
        await typeCharacter('n');

        const nextPicture = await pollFrame(
            qmp,
            'pictures-next.ppm',
            (frame) =>
                countPixels(frame, PICTURES_WINDOW, (pixel) => closeTo(pixel, [0xe0, 0x30, 0x2a], 12)) >
                    1_500 &&
                countPixels(frame, PICTURES_WINDOW, (pixel) => closeTo(pixel, [0xf2, 0xf5, 0xfa], 12)) >
                    1_500,
            6_000,
        );

        check(
            'N shows the next picture',
            nextPicture.matched,
            nextPicture.matched
                ? 'the viewer decoded the second palette PNG after the keypress'
                : 'the picture did not change after pressing N',
        );

        // Walk backwards until the unsupported .bmp comes up: every
        // key press shows the previous entry.
        let unsupportedLog = null;

        for (let attempt = 0; attempt < 6 && unsupportedLog === null; attempt += 1) {
            await typeCharacter('p');

            unsupportedLog = await waitForSerial(
                'Pictures: only PNG pictures are supported',
                1_500,
            );
        }

        check(
            'Pictures explains a format it cannot decode',
            unsupportedLog !== null,
            unsupportedLog !== null
                ? 'the viewer reported the unsupported file instead of going blank'
                : 'no unsupported-format message in the serial log',
        );

        if (unsupportedLog !== null) {
            const unsupportedFrame = await pollFrame(
                qmp,
                'pictures-unsupported.ppm',
                (frame) =>
                    countPixels(
                        frame,
                        PICTURES_WINDOW,
                        (pixel) => closeTo(pixel, [0x1a, 0x1d, 0x24], 6),
                    ) > 60_000,
                8_000,
            );

            if (unsupportedFrame.matched) {
                writePng(
                    path.join(OUT_DIR, 'screen-pictures-unsupported.png'),
                    unsupportedFrame.image,
                );
            }
        }

        // ----------------------------------------------------
        // Control Panel: the last Start menu entry. It lists the
        // fonts stored on the boot volume and saves the selection.
        // ----------------------------------------------------

        const menuPanel = {
            x: 3,
            y: startMenuY,
            width: START_MENU_WIDTH,
            height: START_MENU_HEIGHT,
        };

        const menuVisible = async () => {
            const frame = await capture(qmp, 'control-menu.ppm');

            return (
                countPixels(
                    frame,
                    menuPanel,
                    (pixel) => closeTo(pixel, WIN98_FACE, 12),
                ) > 4_000
            );
        };

        let controlLog = null;

        for (let attempt = 0; attempt < 8 && controlLog === null; attempt += 1) {
            // Clicks can be dropped while compositing, so never toggle
            // blindly: reopen only when the menu is really closed.
            if (!(await menuVisible())) {
                await moveTo(startButtonCenter.x, startButtonCenter.y);
                await clickLeft();
                await sleep(700);
            }

            if (!(await menuVisible())) {
                continue;
            }

            await moveTo(startMenuItemCenter(5).x, startMenuItemCenter(5).y);
            await sleep(300);
            await clickLeft();

            controlLog = await waitForSerial('RheniumOS: Control Panel started', 5_000);
        }

        check(
            'Start menu opens the Control Panel',
            controlLog !== null,
            controlLog !== null
                ? 'the Control Panel process started from the Start menu'
                : 'no Control Panel startup line in the serial log',
        );

        const CONTROL_WINDOW = { x: 340, y: 150, width: 560, height: 400 };

        const CONTROL_HEADER = { x: 340, y: 150, width: 560, height: 64 };

        // The panel opens on its home page; the font list lives
        // behind the Fonts button.
        const controlHome = await pollFrame(
            qmp,
            'control-home.ppm',
            (frame) =>
                countPixels(
                    frame,
                    CONTROL_HEADER,
                    (pixel) => closeTo(pixel, [0x24, 0x36, 0x5a], 8),
                ) > 20_000 &&
                countPixels(
                    frame,
                    { x: 372, y: 288, width: 140, height: 44 },
                    (pixel) => brightness(pixel) > 180,
                ) > 60,
            10_000,
        );

        check(
            'Control Panel opens on its home page',
            controlHome.matched,
            controlHome.matched
                ? 'the panel header and Fonts button are on screen'
                : 'no Control Panel header or Fonts button on screen',
        );

        if (controlHome.matched) {
            writePng(
                path.join(OUT_DIR, 'screen-control-home.png'),
                controlHome.image,
            );
        }

        // FONTS button at window-local (16, 118, 240, 104).
        for (let attempt = 0; attempt < 3; attempt += 1) {
            await moveTo(340 + 136, 150 + 170);
            await clickLeft();
            await sleep(200);

            const probe = await capture(qmp, 'control-probe.ppm');

            if (
                countPixels(
                    probe,
                    { x: 356, y: 228, width: 520, height: 18 },
                    (pixel) => brightness(pixel) > 180,
                ) > 60
            ) {
                break;
            }
        }

        const controlFrame = await pollFrame(
            qmp,
            'control-panel.ppm',
            (frame) =>
                countPixels(
                    frame,
                    CONTROL_HEADER,
                    (pixel) => closeTo(pixel, [0x24, 0x36, 0x5a], 8),
                ) > 20_000 &&
                countPixels(
                    frame,
                    { x: 356, y: 228, width: 520, height: 18 },
                    (pixel) => brightness(pixel) > 180,
                ) > 60,
            10_000,
        );

        check(
            'Control Panel draws its font list in userspace',
            controlFrame.matched,
            controlFrame.matched
                ? 'the panel header and font row are on screen'
                : 'no Control Panel header or font label on screen',
        );

        if (controlFrame.matched) {
            writePng(
                path.join(OUT_DIR, 'screen-control-panel.png'),
                controlFrame.image,
            );
        }

        // The first font row writes FONT.CFG and reloads the face.
        let fontLog = null;

        for (let attempt = 0; attempt < 3 && fontLog === null; attempt += 1) {
            await moveTo(340 + 200, 150 + 78 + 13);
            await clickLeft();

            fontLog = await waitForSerial('Control Panel: font selected', 4_000);
        }

        check(
            'Control Panel saves the selected font',
            fontLog !== null &&
                /SYS_FS_WRITE: FONT\.CFG bytes=0x0*[1-9a-f]/i.test(readSerial()),
            fontLog ?? 'no font selection after clicking a font row',
        );
    } finally {
        if (qmp) {
            qmp.close();
        }

        qemu.kill();

        await sleep(500);

        if (qemuOutput.trim().length > 0) {
            fs.writeFileSync(path.join(OUT_DIR, 'qemu.log'), qemuOutput);
        }
    }

    const failed = results.filter((result) => !result.ok);

    console.log('');
    console.log(`${results.length - failed.length}/${results.length} checks passed`);

    if (failed.length > 0) {
        console.log('');
        console.log('Failures:');

        for (const result of failed) {
            console.log(`  - ${result.name}: ${result.detail}`);
        }

        console.log('');
        console.log(`serial log: ${SERIAL_LOG}`);
        console.log(`screendumps: ${OUT_DIR}`);

        process.exitCode = 1;

        return;
    }

    if (!KEEP) {
        for (const frame of [
            'before.ppm',
            'after.ppm',
            'controls.ppm',
            'minimized.ppm',
            'restored.ppm',
            'closed.ppm',
            'relaunched.ppm',
            'closed-again.ppm',
            'start-menu.ppm',
            'explorer.ppm',
            'two-apps-back.ppm',
            'two-apps-front.ppm',
            'explorer-preview.ppm',
            'explorer-closed.ppm',
            'notepad.ppm',
            'notepad-typed.ppm',
            'notepad-dragged.ppm',
            'boot.ppm',
            'tetris.ppm',
            'tetris-moved.ppm',
        ]) {
            fs.rmSync(path.join(OUT_DIR, frame), { force: true });
        }
    }

    console.log('');
    console.log('All desktop checks passed.');
    console.log(`serial log: ${SERIAL_LOG}`);
    console.log(
        `screenshots: ${path.join(OUT_DIR, 'screen.png')}, ` +
            `${path.join(OUT_DIR, 'screen-menu.png')}, ` +
            `${path.join(OUT_DIR, 'screen-two-apps.png')}, ` +
            `${path.join(OUT_DIR, 'screen-explorer.png')}, ` +
            `${path.join(OUT_DIR, 'screen-notepad.png')}, ` +
            `${path.join(OUT_DIR, 'screen-notepad-dragged.png')}`,
    );
}

main().catch((error) => {
    console.error('');
    console.error(`desktop test failed: ${error.message}`);
    console.error('');

    process.exitCode = 1;
});
