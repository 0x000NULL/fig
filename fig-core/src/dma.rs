//! The DMA controller's registers (psx-spx "DMA Channels"). The transfers themselves run in
//! `system.rs`, which owns the memories and devices they move data between.

pub const MDEC_IN: usize = 0;
pub const MDEC_OUT: usize = 1;
pub const GPU: usize = 2;
pub const CDROM: usize = 3;
pub const SPU: usize = 4;
pub const PIO: usize = 5;
pub const OTC: usize = 6;

#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Channel {
    pub madr: u32,
    pub bcr: u32,
    pub chcr: u32,
}

impl Channel {
    pub fn sync_mode(&self) -> u32 {
        (self.chcr >> 9) & 3
    }
    pub fn to_device(&self) -> bool {
        self.chcr & 1 != 0
    }
    pub fn step(&self) -> u32 {
        if self.chcr & 2 != 0 { 4u32.wrapping_neg() } else { 4 }
    }
    pub fn busy(&self) -> bool {
        self.chcr & (1 << 24) != 0
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Dma {
    pub ch: [Channel; 7],
    pub dpcr: u32,
    pub dicr: u32,
}

impl Default for Dma {
    fn default() -> Dma {
        Dma { ch: [Channel::default(); 7], dpcr: 0x0765_4321, dicr: 0 }
    }
}

impl Dma {
    pub fn enabled(&self, n: usize) -> bool {
        self.dpcr & (8 << (n * 4)) != 0
    }

    fn master(&self) -> bool {
        self.dicr & (1 << 15) != 0 || (self.dicr & (1 << 23) != 0 && self.dicr & 0x7F00_0000 != 0)
    }

    /// Recomputes bit 31; returns true on its 0-to-1 edge (IRQ3).
    fn update_master(&mut self) -> bool {
        let was = self.dicr & (1 << 31) != 0;
        let now = self.master();
        if now {
            self.dicr |= 1 << 31;
        } else {
            self.dicr &= !(1 << 31);
        }
        now && !was
    }

    /// A channel finished: its flag (if enabled) and maybe IRQ3.
    pub fn complete(&mut self, n: usize) -> bool {
        self.ch[n].chcr &= !(1 << 24 | 1 << 28);
        if self.dicr & (1 << 23) != 0 && self.dicr & (1 << (16 + n)) != 0 {
            self.dicr |= 1 << (24 + n);
        }
        self.update_master()
    }

    pub fn read(&self, off: u32) -> u32 {
        let n = (off >> 4) as usize;
        if n < 7 {
            let c = &self.ch[n];
            match off & 0xC {
                0x0 => c.madr,
                0x4 => c.bcr,
                0x8 => c.chcr,
                _ => c.chcr, // the "C" register mirrors CHCR (psx-spx memory map note)
            }
        } else {
            match off {
                0x70 => self.dpcr,
                0x74 => self.dicr,
                0x78 => 0x7FFA_C68B,
                0x7C => 0x00FF_FFF7,
                _ => 0,
            }
        }
    }

    /// A register write; returns (the channel that may now start, IRQ3 edge).
    pub fn write(&mut self, off: u32, v: u32) -> (Option<usize>, bool) {
        let n = (off >> 4) as usize;
        if n < 7 {
            let c = &mut self.ch[n];
            match off & 0xC {
                0x0 => c.madr = v & 0xFF_FFFF,
                0x4 => c.bcr = v,
                _ => {
                    c.chcr = if n == OTC { (v & (1 << 24 | 1 << 28 | 1 << 30)) | 2 } else { v };
                    return (Some(n), false);
                }
            }
            (None, false)
        } else {
            match off {
                0x70 => {
                    self.dpcr = v;
                    // A channel started while disabled begins now.
                    let first = (0..7).find(|&i| self.ch[i].busy() && self.enabled(i));
                    (first, false)
                }
                0x74 => {
                    let ack = v & 0x7F00_0000;
                    // Bit 6 is not stored, though psx-spx lists bits 0-6 (cpu/io-access-bitwidth
                    // reads 78h back as 38h).
                    self.dicr = (self.dicr & 0x7F00_0000 & !ack) | (v & 0x00FF_803F);
                    (None, self.update_master())
                }
                _ => (None, false),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dicr_does_not_store_bit_6() {
        // cpu/io-access-bitwidth: 12345678h written to DICR reads back 00340038h (bits 0-5,
        // the enables 16-22 and master 23; bit 6 and the unused 7-14 read 0).
        let mut d = Dma::default();
        d.write(0x74, 0x1234_5678);
        assert_eq!(d.read(0x74), 0x0034_0038);
        d.write(0x74, 0x0000_0078);
        assert_eq!(d.read(0x74) & 0x7F, 0x38);
    }
}
