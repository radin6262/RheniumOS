use core::time::Duration;
use x86_64::instructions::port::Port;
use spin::Once;

/// The calibrated TSC frequency in MHz (cycles per microsecond).
static TSC_MHZ: Once<u64> = Once::new();

/// Calibrates the TSC frequency using the PIT.
///
/// This should be called once during kernel initialization.
pub fn init() {
    TSC_MHZ.call_once(|| unsafe { calibrate_tsc() });
}

/// Measures the TSC frequency using multiple methods.
///
/// 1. CPUID leaf 0x15 (instant and accurate on Intel).
/// 2. A timed countdown on 8254 channel 0 (portable, no channel 2 needed).
/// 3. CPUID leaf 0x16 base frequency (MHz).
/// 4. A conservative 3 GHz guess.
unsafe fn calibrate_tsc() -> u64 {
    crate::serial::write_str("TSC: calibrating...\n");

    // Check maximum CPUID leaf.
    let max_leaf = core::arch::x86_64::__cpuid(0x00).eax;

    // Method 1: CPUID Leaf 0x15 (Intel)
    // EAX = Denominator, EBX = Numerator, ECX = Crystal Hz.
    if max_leaf >= 0x15 {
        let res = core::arch::x86_64::__cpuid(0x15);

        if res.eax > 0 && res.ebx > 0 && res.ecx > 0 {
            let hz = (res.ecx as u64)
                .saturating_mul(res.ebx as u64)
                / res.eax as u64;
            let mhz = hz / 1_000_000;

            if mhz > 0 {
                crate::serial::write_str(
                    "TSC: calibrated via CPUID 0x15: ",
                );
                crate::serial::write_hex(mhz);
                crate::serial::write_str(" MHz\n");
                return mhz;
            }
        }
    }

    // Method 2: measure against PIT channel 0. Modern laptops may not have
    // a physical 8254, but the chipset still emulates channel 0 for the
    // legacy timer. Channel 2 (and port 0x61) is not used here.
    if let Some(mhz) = calibrate_tsc_pit() {
        crate::serial::write_str(
            "TSC: calibrated via PIT channel 0: ",
        );
        crate::serial::write_hex(mhz);
        crate::serial::write_str(" MHz\n");
        return mhz;
    }

    // Method 3: CPUID Leaf 0x16 reports the base frequency in MHz.
    if max_leaf >= 0x16 {
        let res = core::arch::x86_64::__cpuid(0x16);
        let mhz = res.eax as u64;

        if mhz > 0 {
            crate::serial::write_str(
                "TSC: calibrated via CPUID 0x16: ",
            );
            crate::serial::write_hex(mhz);
            crate::serial::write_str(" MHz\n");
            return mhz;
        }
    }

    crate::serial::write_str(
        "TSC: WARNING: calibration failed! Using 3GHz default.\n",
    );
    3000
}

/// Measure the TSC against a full countdown of 8254 channel 0.
///
/// Channel 0 is programmed to mode 0 (interrupt on terminal count) with the
/// maximum divisor, so the countdown lasts about 55 ms. The counter is read
/// back through the latch command; no gate/output pin (port 0x61) is needed.
unsafe fn calibrate_tsc_pit() -> Option<u64> {
    const PIT_FREQUENCY: u64 = 1_193_182;

    let mut command = Port::<u8>::new(0x43);
    let mut channel0 = Port::<u8>::new(0x40);

    let divisor: u16 = 0xFFFF;

    // Channel 0, access lobyte/hibyte, mode 0, binary.
    command.write(0x30);
    channel0.write((divisor & 0xFF) as u8);
    channel0.write((divisor >> 8) as u8);

    let start = core::arch::x86_64::_rdtsc();

    let mut previous = divisor;
    let mut guard = 0u64;
    let mut finished = false;

    loop {
        // Counter Latch Command: latch channel 0, then read low then high.
        command.write(0x00);

        let low = channel0.read() as u16;
        let high = channel0.read() as u16;
        let count = low | (high << 8);

        // Mode 0 stops at zero and then rolls over to the divisor.
        if count == 0 || count > previous {
            finished = true;
            break;
        }

        previous = count;

        guard += 1;

        if guard > 50_000_000 {
            break;
        }

        core::hint::spin_loop();
    }

    let end = core::arch::x86_64::_rdtsc();

    // Restore the rate the periodic kernel tick expects.
    crate::timer::init();

    if !finished {
        return None;
    }

    let elapsed_tsc = end.wrapping_sub(start);

    // A full divisor countdown is divisor / PIT_FREQUENCY seconds.
    let elapsed_us = (divisor as u64)
        .saturating_mul(1_000_000)
        / PIT_FREQUENCY;

    if elapsed_us == 0 || elapsed_tsc < 100_000 {
        return None;
    }

    let mhz = elapsed_tsc / elapsed_us;

    if mhz == 0 {
        None
    } else {
        Some(mhz)
    }
}

#[inline(always)]
fn get_tsc_mhz() -> u64 {
    *TSC_MHZ.get().unwrap_or(&3000)
}

/// TSC cycles in one millisecond, for the local APIC TSC-deadline timer.
#[inline(always)]
pub fn cycles_per_ms() -> u64 {
    get_tsc_mhz().max(1).saturating_mul(1000)
}

/// Returns the calibrated TSC-derived timestamp in microseconds.
///
/// The value is intended for monotonic deadline comparisons inside the
/// kernel.  `init()` should be called during early kernel initialization.
#[inline(always)]
pub fn now_us() -> u64 {
    let mhz = get_tsc_mhz().max(1);
    let tsc = unsafe { core::arch::x86_64::_rdtsc() };

    tsc / mhz
}

/// Busy-waits for the requested duration using the calibrated TSC.
pub fn delay(duration: Duration) {
    let mhz = get_tsc_mhz();

    let secs_part = duration
        .as_secs()
        .saturating_mul(mhz)
        .saturating_mul(1_000_000);

    let nanos_part =
        (duration.subsec_nanos() as u64).saturating_mul(mhz) / 1_000;

    let cycles = secs_part.saturating_add(nanos_part);

    if cycles == 0 {
        return;
    }

    let start = unsafe { core::arch::x86_64::_rdtsc() };

    while unsafe {
        core::arch::x86_64::_rdtsc()
    }
    .wrapping_sub(start)
        < cycles
    {
        core::hint::spin_loop();
    }
}

#[inline(always)]
pub fn delay_seconds(seconds: u64) {
    delay(Duration::from_secs(seconds));
}

#[inline(always)]
pub fn delay_ms(ms: u64) {
    delay(Duration::from_millis(ms));
}

#[inline(always)]
pub fn delay_us(us: u64) {
    delay(Duration::from_micros(us));
}
