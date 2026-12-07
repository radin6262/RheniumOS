// ============================================================
// Rhenium ABI
// ============================================================
//
// The interface between RheniumOS and its Ring 3 applications.
// It ships inside this repository, so a checkout always carries
// the ABI that matches the kernel's syscalls:
//
//     abi/src/syscalls   the int 0x80 wrappers
//     abi/src/ui         windows, colour, userspace text
//     abi/src/image      PNG decoding
//
// Applications are separate no_std crates that depend on this
// one by path (`../../../abi`).
//
// ============================================================

#![no_std]

pub mod image;
pub mod syscalls;
pub mod ui;
