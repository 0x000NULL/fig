//! Fig's own 512K BIOS window at BFC00000h. Fig never runs a Sony BIOS: the window holds Fig's
//! vectors and HLE trampolines (an interpreter fetch from a trampoline calls the HLE kernel, M2)
//! and the header fields psx-spx "Memory Map" lists, so code that peeks at them reads sane values.
//!
//! The boot path only needs [`BOOT_RETURN`]; the kernel tables land in M2. An LLE BIOS image could
//! later be dropped into the same window by a different [`crate::boot::Kernel`].

use crate::bus::BIOS_SIZE;

/// KSEG1 address of the window.
pub const BASE: u32 = 0xBFC0_0000;
/// Where a boot executable that returns lands (its RA at entry). psx-spx: the real shell calls
/// SystemErrorBootOrDiskFailure here; Fig's HLE stops the machine with a logged error.
pub const BOOT_RETURN: u32 = BASE + 0x0F00;

/// Builds the window's contents.
pub fn image() -> Box<[u8]> {
    let mut b = vec![0u8; BIOS_SIZE].into_boxed_slice();
    // BFC00100h kernel BCD date, BFC00104h console type, BFC00108h maker/version strings.
    b[0x100..0x104].copy_from_slice(&0x2026_1007u32.to_le_bytes());
    b[0x104..0x108].copy_from_slice(&0u32.to_le_bytes());
    let id = b"Fig HLE kernel\0Fruit Basket\0";
    b[0x108..0x108 + id.len()].copy_from_slice(id);
    crate::kernel::build_bios(&mut b);
    b
}
