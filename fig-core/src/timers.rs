//! The three root counters (psx-spx "Timers").
//!
//! Counters are caught up lazily: on any register access, at every hblank and vblank edge (the
//! video timing calls in), and when the scheduler reaches [`Timers::next_event`], the cycle at
//! which a system-clock counter next reaches its target or FFFFh. Dotclock and hblank sources
//! are driven from the video timing (dots as a fraction of CPU cycles, hblanks as edges).
//!
//! Not modelled yet (M7): the 2-cycle hold at 0000h after a reset, the write-hold of COUNT.

use crate::irq::{Irq, TMR0};

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Timer {
    pub count: u32,
    pub mode: u32,
    pub target: u32,
    /// An IRQ has fired since the mode write (one-shot suppression).
    fired: bool,
    /// Sync state: paused by the gate, or waiting for the first blank (mode 3).
    paused: bool,
    /// Sub-tick remainder: CPU cycles (sysclock/8) or dot fractions (dotclock), in 1/7 units.
    frac: u64,
}

const M_SYNC: u32 = 1 << 0;
const M_ZRET: u32 = 1 << 3;
const M_CMP: u32 = 1 << 4;
const M_OVFL: u32 = 1 << 5;
const M_REPT: u32 = 1 << 6;
const M_LEVL: u32 = 1 << 7;
const M_EXTC: u32 = 1 << 8;
const M_PSCL: u32 = 1 << 9;
const M_INTF: u32 = 1 << 10;
const M_EQUF: u32 = 1 << 11;
const M_OVFF: u32 = 1 << 12;

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Timers {
    pub t: [Timer; 3],
    /// CPU cycle the counters are caught up to.
    pub last: u64,
    /// Dotclock divider of the current horizontal resolution (video clocks per dot).
    pub dot_div: u32,
    /// In hblank / vblank right now (for the pause/reset gates).
    pub in_hblank: bool,
    pub in_vblank: bool,
}

impl Timer {
    fn gate_mode(&self) -> u32 {
        (self.mode >> 1) & 3
    }

    /// Advances by `n` ticks of its clock. Each tick moves COUNT to COUNT+1, or to 0 from FFFFh
    /// or (with ZRET) from the target; arriving at the target or FFFFh sets EQUF / OVFF and may
    /// raise the IRQ. So with ZRET the period is target + 1.
    fn advance(&mut self, mut n: u64, irq: &mut Irq, idx: u32) {
        while n > 0 {
            if (self.mode & M_ZRET != 0 && self.count == self.target) || self.count == 0xFFFF {
                self.count = 0;
                n -= 1;
                self.arrived(irq, idx);
                continue;
            }
            let lim = if self.count < self.target { self.target } else { 0xFFFF };
            let d = (lim - self.count) as u64;
            let s = d.min(n);
            self.count += s as u32;
            n -= s;
            if s == d {
                self.arrived(irq, idx);
            }
        }
    }

    fn arrived(&mut self, irq: &mut Irq, idx: u32) {
        if self.count == self.target {
            self.mode |= M_EQUF;
            if self.mode & M_CMP != 0 {
                self.request(irq, idx);
            }
        }
        if self.count == 0xFFFF {
            self.mode |= M_OVFF;
            if self.mode & M_OVFL != 0 {
                self.request(irq, idx);
            }
        }
    }

    fn request(&mut self, irq: &mut Irq, idx: u32) {
        if self.mode & M_REPT == 0 && self.fired {
            return;
        }
        self.fired = true;
        if self.mode & M_LEVL != 0 {
            self.mode ^= M_INTF;
            if self.mode & M_INTF == 0 {
                irq.raise(TMR0 + idx);
            }
        } else {
            // Pulse: INTF drops for a few cycles; the edge is what I_STAT sees.
            irq.raise(TMR0 + idx);
        }
    }

    /// Ticks to the next arrival at the target or FFFFh (at least 1).
    fn ticks_to_event(&self) -> u64 {
        if (self.mode & M_ZRET != 0 && self.count == self.target) || self.count == 0xFFFF {
            return 1;
        }
        let lim = if self.count < self.target { self.target } else { 0xFFFF };
        ((lim - self.count) as u64).max(1)
    }
}

impl Timers {
    pub fn new() -> Timers {
        Timers { dot_div: 8, ..Default::default() }
    }

    fn uses_sysclock(&self, i: usize) -> bool {
        let m = self.t[i].mode;
        match i {
            0 | 1 => m & M_EXTC == 0,
            _ => true,
        }
    }

    /// Catches the counters up to `now`.
    pub fn catch_up(&mut self, now: u64, irq: &mut Irq) {
        let dt = now.saturating_sub(self.last);
        self.last = now;
        if dt == 0 {
            return;
        }
        for i in 0..3 {
            let t = &mut self.t[i];
            if t.paused {
                continue;
            }
            let m = t.mode;
            let ticks = match i {
                0 if m & M_EXTC != 0 => {
                    // Dots: CPU cycles x 11/7 video clocks, / the divider.
                    t.frac += dt * 11;
                    let per = 7 * self.dot_div as u64;
                    let n = t.frac / per;
                    t.frac %= per;
                    n
                }
                1 if m & M_EXTC != 0 => 0, // hblank-clocked: counted at the edges
                2 if m & M_PSCL != 0 => {
                    t.frac += dt;
                    let n = t.frac / 8;
                    t.frac %= 8;
                    n
                }
                _ => dt,
            };
            if i == 2 && m & M_SYNC != 0 && matches!(t.gate_mode(), 0 | 3) {
                continue; // stopped
            }
            t.advance(ticks, irq, i as u32);
        }
    }

    /// The CPU cycle of the next system-clock timer event (for the scheduler).
    pub fn next_event(&self) -> u64 {
        let mut best = u64::MAX;
        for i in 0..3 {
            let t = &self.t[i];
            if t.paused || t.mode & (M_CMP | M_OVFL) == 0 {
                continue;
            }
            let ticks = t.ticks_to_event();
            let cycles = if self.uses_sysclock(i) {
                if i == 2 && t.mode & M_PSCL != 0 { ticks * 8 - t.frac.min(ticks * 8 - 1) } else { ticks }
            } else if i == 0 {
                (ticks * 7 * self.dot_div as u64).saturating_sub(t.frac).div_ceil(11).max(1)
            } else {
                continue;
            };
            best = best.min(self.last + cycles);
        }
        best
    }

    /// An hblank edge (start, `true`, or end).
    pub fn hblank(&mut self, now: u64, start: bool, irq: &mut Irq) {
        self.catch_up(now, irq);
        self.in_hblank = start;
        if start && self.t[1].mode & M_EXTC != 0 && !self.t[1].paused {
            self.t[1].advance(1, irq, 1);
        }
        Self::gate(&mut self.t[0], start);
    }

    /// A vblank edge.
    pub fn vblank(&mut self, now: u64, start: bool, irq: &mut Irq) {
        self.catch_up(now, irq);
        self.in_vblank = start;
        Self::gate(&mut self.t[1], start);
    }

    /// Timer 0/1 synchronization on its blank signal (psx-spx sync modes 0-3).
    fn gate(t: &mut Timer, start: bool) {
        if t.mode & M_SYNC == 0 {
            return;
        }
        match t.gate_mode() {
            0 => t.paused = start,
            1 => {
                if start {
                    t.count = 0;
                }
            }
            2 => {
                if start {
                    t.count = 0;
                }
                t.paused = !start;
            }
            _ => {
                if start {
                    t.paused = false;
                    t.mode &= !M_SYNC; // then free run
                }
            }
        }
    }

    pub fn read(&mut self, now: u64, irq: &mut Irq, off: u32) -> u32 {
        self.catch_up(now, irq);
        let i = ((off >> 4) & 3) as usize;
        if i > 2 {
            return 0;
        }
        let t = &mut self.t[i];
        match off & 0xF {
            0x0 => t.count,
            0x4 => {
                let v = t.mode;
                t.mode &= !(M_EQUF | M_OVFF);
                v
            }
            0x8 => t.target,
            _ => 0,
        }
    }

    pub fn write(&mut self, now: u64, irq: &mut Irq, off: u32, v: u32) {
        self.catch_up(now, irq);
        let i = ((off >> 4) & 3) as usize;
        if i > 2 {
            return;
        }
        let (in_h, in_v) = (self.in_hblank, self.in_vblank);
        let t = &mut self.t[i];
        match off & 0xF {
            0x0 => t.count = v & 0xFFFF,
            0x4 => {
                t.mode = (v & 0x3FF) | M_INTF;
                t.count = 0;
                t.fired = false;
                t.frac = 0;
                t.paused = false;
                if t.mode & M_SYNC != 0 {
                    let in_blank = if i == 0 { in_h } else { in_v };
                    match (i, t.gate_mode()) {
                        (0 | 1, 0) => t.paused = in_blank,
                        (0 | 1, 2) => t.paused = !in_blank,
                        (0 | 1, 3) => t.paused = true,
                        _ => {}
                    }
                }
            }
            0x8 => t.target = v & 0xFFFF,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_irq_and_zret() {
        let mut irq = Irq::default();
        let mut t = Timers::new();
        t.write(0, &mut irq, 0x28, 99); // timer 2 target 99
        t.write(0, &mut irq, 0x24, M_ZRET | M_CMP | M_REPT); // sysclock, reset at target
        assert_eq!(t.next_event(), 99);
        t.catch_up(99, &mut irq);
        assert_eq!(t.t[2].count, 99);
        assert_ne!(irq.stat & 1 << 6, 0, "IRQ6 at the target");
        t.catch_up(100, &mut irq);
        assert_eq!(t.t[2].count, 0, "restarts after the target");
        t.catch_up(100 + 250, &mut irq);
        assert_eq!(t.t[2].count, 50, "period target + 1");
        let m = t.read(350, &mut irq, 0x24);
        assert_ne!(m & M_EQUF, 0);
        assert_eq!(t.read(350, &mut irq, 0x24) & M_EQUF, 0, "EQUF clears on read");
    }

    #[test]
    fn overflow_wraps() {
        let mut irq = Irq::default();
        let mut t = Timers::new();
        t.write(0, &mut irq, 0x14, M_OVFL); // timer 1 sysclock, one-shot overflow IRQ
        t.catch_up(0x10000, &mut irq);
        assert_eq!(t.t[1].count, 0);
        assert_ne!(irq.stat & 1 << 5, 0);
        irq.stat = 0;
        t.catch_up(0x20000, &mut irq);
        assert_eq!(irq.stat, 0, "one-shot");
    }
}
