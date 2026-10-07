//! The memory map (psx-spx "Memory Map"): KUSEG, KSEG0 and KSEG1 are mirrors of one 512 MB
//! physical space; KSEG2 holds only the cache control register at FFFE0130h. Main RAM (2 MB,
//! mirrored through the first 8 MB by default), the 1K scratchpad (KUSEG and KSEG0 only) and
//! the 512K BIOS window, where Fig keeps its own HLE vectors and trampolines (`bios.rs`).

/// Main RAM size.
pub const RAM_SIZE: usize = 2 * 1024 * 1024;
pub const SCRATCH_SIZE: usize = 1024;
pub const BIOS_SIZE: usize = 512 * 1024;

pub const RAM_BASE: u32 = 0x0000_0000;
pub const SCRATCH_BASE: u32 = 0x1F80_0000;
pub const IO_BASE: u32 = 0x1F80_1000;
pub const BIOS_BASE: u32 = 0x1FC0_0000;

/// What a CPU address names, after segment translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    /// Offset into main RAM (already wrapped to 2 MB).
    Ram(u32),
    Scratch(u32),
    Bios(u32),
    /// A physical address in the I/O, expansion or unused areas.
    Other(u32),
    /// FFFE0000h-FFFE01FFh (KSEG2).
    CacheControl(u32),
    /// KUSEG beyond 512 MB, or KSEG2 outside the cache control block: a bus error.
    Unmapped,
}

/// Translates a CPU address. Scratchpad only answers in KUSEG and KSEG0.
pub fn region(addr: u32) -> Region {
    let seg = addr >> 29;
    if seg >= 6 {
        return if addr & 0xFFFF_FE00 == 0xFFFE_0000 { Region::CacheControl(addr & 0x1FF) } else { Region::Unmapped };
    }
    if seg < 4 && seg != 0 {
        return Region::Unmapped;
    }
    let phys = addr & 0x1FFF_FFFF;
    match phys {
        0x0000_0000..=0x007F_FFFF => Region::Ram(phys & (RAM_SIZE as u32 - 1)),
        0x1F80_0000..=0x1F80_03FF if seg != 5 => Region::Scratch(phys & 0x3FF),
        0x1FC0_0000..=0x1FC7_FFFF => Region::Bios(phys & (BIOS_SIZE as u32 - 1)),
        _ => Region::Other(phys),
    }
}

/// The machine's memories.
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Memory {
    pub ram: Box<[u8]>,
    pub scratch: Box<[u8]>,
    pub bios: Box<[u8]>,
}

impl Default for Memory {
    fn default() -> Memory {
        Memory {
            ram: vec![0; RAM_SIZE].into_boxed_slice(),
            scratch: vec![0; SCRATCH_SIZE].into_boxed_slice(),
            bios: vec![0; BIOS_SIZE].into_boxed_slice(),
        }
    }
}

impl Memory {
    /// Copies `bytes` to RAM at CPU address `addr` (loader use: wraps within RAM).
    pub fn load(&mut self, addr: u32, bytes: &[u8]) -> Result<(), u32> {
        for (i, &b) in bytes.iter().enumerate() {
            let a = addr.wrapping_add(i as u32);
            match region(a) {
                Region::Ram(o) => self.ram[o as usize] = b,
                Region::Scratch(o) => self.scratch[o as usize] = b,
                _ => return Err(a),
            }
        }
        Ok(())
    }

    /// Fills `len` bytes of RAM from `addr` with `v`.
    pub fn fill(&mut self, addr: u32, len: u32, v: u8) -> Result<(), u32> {
        for i in 0..len {
            let a = addr.wrapping_add(i);
            match region(a) {
                Region::Ram(o) => self.ram[o as usize] = v,
                Region::Scratch(o) => self.scratch[o as usize] = v,
                _ => return Err(a),
            }
        }
        Ok(())
    }

    /// Reads a little-endian word from RAM, scratchpad or BIOS (debugger and test use).
    pub fn peek32(&self, addr: u32) -> Option<u32> {
        let mut b = [0u8; 4];
        for (i, out) in b.iter_mut().enumerate() {
            *out = match region(addr.wrapping_add(i as u32)) {
                Region::Ram(o) => self.ram[o as usize],
                Region::Scratch(o) => self.scratch[o as usize],
                Region::Bios(o) => self.bios[o as usize],
                _ => return None,
            };
        }
        Some(u32::from_le_bytes(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_and_mirrors() {
        assert_eq!(region(0x8001_0000), Region::Ram(0x1_0000));
        assert_eq!(region(0xA001_0000), Region::Ram(0x1_0000));
        assert_eq!(region(0x0021_0000), Region::Ram(0x1_0000), "2 MB mirrored through 8 MB");
        assert_eq!(region(0x0080_0000), Region::Other(0x0080_0000));
        assert_eq!(region(0x1F80_0010), Region::Scratch(0x10));
        assert_eq!(region(0x9F80_0010), Region::Scratch(0x10));
        assert_eq!(region(0xBF80_0010), Region::Other(0x1F80_0010), "no scratchpad in KSEG1");
        assert_eq!(region(0xBFC0_0180), Region::Bios(0x180));
        assert_eq!(region(0xFFFE_0130), Region::CacheControl(0x130));
        assert_eq!(region(0x2000_0000), Region::Unmapped, "KUSEG past 512 MB");
        assert_eq!(region(0xC000_0000), Region::Unmapped);
    }
}
