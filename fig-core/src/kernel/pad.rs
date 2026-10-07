//! The kernel's pad driver (psx-spx "Joypad Functions"): InitPAD2/StartPAD2/StopPAD2, the old
//! PAD_init2/PAD_dr pair, and PadCardIrq, the priority-2 chain element that reads both pads on
//! each VBlank into the game's buffers. Fig's element reads the controllers through the SIO0
//! device models directly (the BIOS clocks the same bytes through SIO0).

use super::exc::{self, E_PADCARD};
use super::*;
use crate::irq;

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct PadState {
    /// InitPAD2's buffers (0 = none).
    pub buf: [u32; 2],
    /// Pads are read on VBlank ("pad_enable_flag", also set by InitCARD2(pad_enable)).
    pub enabled: bool,
    /// PadCardIrq is in its chain (StartPAD2 / StartCARD2).
    pub started: bool,
    /// PAD_init2's button destination (0 = PAD_dr is not called automatically).
    pub dr_dest: u32,
    /// PAD_init2 was used: its hidden buffers feed PAD_dr.
    pub hidden: bool,
    /// Status, ID and switches of each pad's last read (for PAD_dr).
    pub last: [[u8; 4]; 2],
}

/// B(12h) InitPAD2(buf1, siz1, buf2, siz2): memorises and zero-fills the buffers.
pub fn init(sys: &mut System, buf1: u32, siz1: u32, buf2: u32, siz2: u32) -> u32 {
    for (b, s) in [(buf1, siz1), (buf2, siz2)] {
        for i in 0..s.min(0x22) {
            wr8(sys, b + i, 0);
        }
    }
    sys.kernel.pad.buf = [buf1, buf2];
    sys.kernel.pad.enabled = true;
    1
}

/// B(13h) StartPAD2 / B(4Bh) StartCARD2: enqueue PadCardIrq (once).
pub fn start(sys: &mut System) -> u32 {
    if !sys.kernel.pad.started {
        sys.kernel.pad.started = true;
        exc::enqueue(sys, 2, exc::element_addr(E_PADCARD));
    }
    // The pad and card handler runs on VBlank: make sure IRQ0 reaches the CPU.
    sys.irq.set_mask(sys.irq.mask | 1 << irq::VBLANK);
    1
}

/// B(14h) StopPAD2: dequeue PadCardIrq (cards stop too).
pub fn stop(sys: &mut System) -> u32 {
    if sys.kernel.pad.started {
        sys.kernel.pad.started = false;
        exc::dequeue(sys, 2, exc::element_addr(E_PADCARD));
    }
    1
}

/// B(15h) PAD_init2(type, button_dest, ...): only types 20000000h/20000001h; hidden buffers,
/// then InitPAD2 and StartPAD2. Returns 2 (0 for another type).
pub fn init_old(sys: &mut System, kind: u32, dest: u32) -> u32 {
    if kind & !1 != 0x2000_0000 {
        return 0;
    }
    sys.kernel.pad.buf = [0, 0];
    sys.kernel.pad.hidden = true;
    sys.kernel.pad.enabled = true;
    sys.kernel.pad.dr_dest = dest;
    start(sys);
    2
}

/// B(16h) PAD_dr: pad 1's buttons in the low half, pad 2's in the high half, each with its
/// two bytes swapped; FFFFh for anything but a digital pad (ID 41h) or ID 23h.
pub fn dr(sys: &mut System) -> u32 {
    let mut v = 0u32;
    for port in 0..2 {
        let b = &sys.kernel.pad.last[port];
        let half = match (b[0], b[1]) {
            (0, 0x41) => (b[2] as u16) << 8 | b[3] as u16,
            (0, 0x23) => ((b[2] as u16) << 8 | b[3] as u16) | 0x07C7,
            _ => 0xFFFF,
        };
        v |= (half as u32) << (16 * port);
    }
    let dest = sys.kernel.pad.dr_dest;
    wr32(sys, dest, v);
    v
}

/// PadCardIrq's func1: on VBlank, read both pads into the buffers (and run PAD_dr when
/// PAD_init2 asked for it). Acknowledges VBlank only after ChangeClearPAD(1).
pub fn element(sys: &mut System) -> u32 {
    if sys.irq.stat & sys.irq.mask & (1 << irq::VBLANK) == 0 {
        return 0;
    }
    if sys.kernel.pad.enabled {
        for port in 0..2 {
            let b = sys.sio0.pad_buffer(port);
            sys.kernel.pad.last[port].copy_from_slice(&b[..4]);
            let dst = sys.kernel.pad.buf[port];
            if dst != 0 {
                for (i, &v) in b[..0x22].iter().enumerate() {
                    wr8(sys, dst + i as u32, v);
                }
            }
        }
        if sys.kernel.pad.dr_dest != 0 {
            dr(sys);
        }
    }
    if sys.kernel.clear_pad {
        sys.irq.ack(!(1 << irq::VBLANK));
    }
    0
}
