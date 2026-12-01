#!/usr/bin/env node
//
// RustyOS desktop test.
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
            } else if (entry.name === 'rusty-uefi.img') {
                candidates.push(full);
            }
        }
    };

    collect(buildDir, 0);

    if (candidates.length === 0) {
        throw new Error('no rusty-uefi.img found; run cargo build first');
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

    console.log('RustyOS desktop test');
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

        const windowDrawn = (frame) =>
            sameColor(frame.pixel(WINDOW_X + 10, WINDOW_Y + 10), COLOR_BLACK) &&
            sameColor(frame.pixel(WINDOW_X + 100, WINDOW_Y + 40), COLOR_BLACK);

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

        const listed = kernelLog?.match(/FS: file HELLO\.[Tt][Xx][Tt] size=[^\n]*/)?.[0];

        check(
            'files volume exposes the extra files',
            Boolean(listed),
            listed ?? 'HELLO.TXT missing from the boot log',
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

        await clickLeft();

        const minimizedFrame = await pollFrame(qmp, 'minimized.ppm', windowHidden, 15_000);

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
        await moveTo(closeButton.x, closeButton.y);
        await clickLeft();

        const closedFrame = await pollFrame(qmp, 'closed.ppm', windowHidden, 15_000);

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
        // The idle desktop must still be alive: clicking the
        // Start button starts a fresh process.
        // ----------------------------------------------------

        await moveTo(startButtonCenter.x, startButtonCenter.y);
        await clickLeft();

        const relaunchedFrame = await pollFrame(qmp, 'relaunched.ppm', windowDrawn, 25_000);

        check(
            'idle desktop relaunches Terminal from the Start button',
            relaunchedFrame.matched && readSerial().includes('DESKTOP: launching terminal'),
            relaunchedFrame.matched
                ? 'a new Terminal window is visible after the quit'
                : 'no window appeared after clicking Start',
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
        // File Explorer: the Files button starts the second
        // userspace application, which lists the boot volume.
        // ----------------------------------------------------

        // The relaunched Terminal owns the only window, so close it
        // before asking the idle desktop for another application.
        await moveTo(closeButton.x, closeButton.y);
        await clickLeft();

        await pollFrame(qmp, 'closed-again.ppm', windowHidden, 15_000);

        const explorerButtonCenter = {
            // Chrome layout: screen width - tray (76) - gap (6) - half
            // of the 58 pixel Files button.
            x: before.width - 76 - 6 - 29,
            y: taskbar.y + 15,
        };

        const isExplorerBackground = (pixel) => closeTo(pixel, [0x1e, 0x1e, 0x26], 6);

        await moveTo(explorerButtonCenter.x, explorerButtonCenter.y);
        await clickLeft();

        const explorerFrame = await pollFrame(
            qmp,
            'explorer.ppm',
            (frame) => countPixels(frame, WINDOW_INSIDE, isExplorerBackground) > 100_000,
            25_000,
        );

        check(
            'Files button opens the File Explorer',
            explorerFrame.matched && readSerial().includes('DESKTOP: launching explorer'),
            explorerFrame.matched
                ? 'the File Explorer window is on screen'
                : 'no File Explorer window appeared after clicking Files',
        );

        const explorerLog = readSerial();

        check(
            'File Explorer lists the boot volume',
            /SYS_FS_LIST_DIR: .*bytes=0x[0-9a-f]+/i.test(explorerLog),
            explorerLog.match(/SYS_FS_LIST_DIR:[^\n]*/i)?.[0] ??
                'no SYS_FS_LIST_DIR in the serial log',
        );

        if (explorerFrame.matched) {
            writePng(path.join(OUT_DIR, 'screen-explorer.png'), explorerFrame.image);
        }

        // Open the first row (DOCS/ sorts before the files), then come back
        // with Up: the preview click below then also proves navigation.
        await moveTo(WINDOW_X + 120, WINDOW_Y + 106 + 10);
        await clickLeft();

        const directoryLog = await waitForSerial('SYS_FS_LIST_DIR: DOCS/', 15_000);

        check(
            'clicking a directory lists its contents',
            directoryLog !== null,
            directoryLog?.match(/SYS_FS_LIST_DIR: DOCS\/[^\n]*/i)?.[0] ??
                'no directory listing for DOCS/',
        );

        await moveTo(WINDOW_X + 18 + 23, WINDOW_Y + 58 + 10);
        await clickLeft();

        await sleep(300);

        // Click the second row (HELLO.TXT) to preview it.
        await moveTo(WINDOW_X + 120, WINDOW_Y + 106 + 22 + 10);
        await clickLeft();

        const previewLog = await waitForSerial('SYS_FS_READ: HELLO.TXT', 15_000);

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
            'explorer.ppm',
            'explorer-preview.ppm',
            'explorer-closed.ppm',
        ]) {
            fs.rmSync(path.join(OUT_DIR, frame), { force: true });
        }
    }

    console.log('');
    console.log('All desktop checks passed.');
    console.log(`serial log: ${SERIAL_LOG}`);
    console.log(
        `screenshots: ${path.join(OUT_DIR, 'screen.png')}, ` +
            `${path.join(OUT_DIR, 'screen-controls.png')}, ` +
            `${path.join(OUT_DIR, 'screen-closed.png')}, ` +
            `${path.join(OUT_DIR, 'screen-relaunched.png')}, ` +
            `${path.join(OUT_DIR, 'screen-explorer.png')}, ` +
            `${path.join(OUT_DIR, 'screen-explorer-preview.png')}`,
    );
}

main().catch((error) => {
    console.error('');
    console.error(`desktop test failed: ${error.message}`);
    console.error('');

    process.exitCode = 1;
});
