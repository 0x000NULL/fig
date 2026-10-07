//! COP2, the GTE. M1 keeps only its 64 registers as plain storage so the transfers (MFC2, CFC2,
//! MTC2, CTC2, LWC2, SWC2) move data; the register semantics and every command arrive in M5.

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Gte {
    pub data: [u32; 32],
    pub control: [u32; 32],
}

impl Gte {
    pub fn read_data(&self, r: usize) -> u32 {
        self.data[r]
    }

    pub fn write_data(&mut self, r: usize, v: u32) {
        self.data[r] = v;
    }

    pub fn read_control(&self, r: usize) -> u32 {
        self.control[r]
    }

    pub fn write_control(&mut self, r: usize, v: u32) {
        self.control[r] = v;
    }

    /// A GTE command (imm25). M5.
    pub fn command(&mut self, _cmd: u32) {}
}
