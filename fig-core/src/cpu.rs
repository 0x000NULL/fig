//! The R3000A's architectural state. The interpreter arrives in M1.

/// Register numbers by their MIPS ABI names.
pub mod reg {
    pub const A0: usize = 4;
    pub const A1: usize = 5;
    pub const GP: usize = 28;
    pub const SP: usize = 29;
    pub const FP: usize = 30;
    pub const RA: usize = 31;
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Cpu {
    /// r0-r31; r0 reads as zero.
    pub r: [u32; 32],
    pub hi: u32,
    pub lo: u32,
    /// The instruction about to execute, and the one after it (the branch delay slot model).
    pub pc: u32,
    pub next_pc: u32,
}

impl Cpu {
    /// Sets the PC to `pc`, with no branch pending.
    pub fn jump(&mut self, pc: u32) {
        self.pc = pc;
        self.next_pc = pc.wrapping_add(4);
    }
}
