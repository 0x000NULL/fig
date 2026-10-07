//! The interrupt controller (psx-spx "Interrupts"): I_STAT at 1F801070h (write 0 to acknowledge)
//! and I_MASK at 1F801074h. Requests are edges: a device calls [`Irq::raise`] when its line goes
//! from false to true. The CPU sees (I_STAT AND I_MASK) != 0 on CAUSE bit 10.

pub const VBLANK: u32 = 0;
pub const GPU: u32 = 1;
pub const CDROM: u32 = 2;
pub const DMA: u32 = 3;
pub const TMR0: u32 = 4;
pub const TMR1: u32 = 5;
pub const TMR2: u32 = 6;
pub const SIO0: u32 = 7;
pub const SIO1: u32 = 8;
pub const SPU: u32 = 9;
pub const PIO: u32 = 10;

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Irq {
    pub stat: u32,
    pub mask: u32,
}

impl Irq {
    #[inline]
    pub fn raise(&mut self, n: u32) {
        self.stat |= 1 << n;
    }

    #[inline]
    pub fn line(&self) -> bool {
        self.stat & self.mask != 0
    }

    /// I_STAT write: 0 bits acknowledge, 1 bits leave the bit alone.
    pub fn ack(&mut self, v: u32) {
        self.stat &= v & 0x7FF;
    }

    pub fn set_mask(&mut self, v: u32) {
        self.mask = v & 0x7FF;
    }
}
