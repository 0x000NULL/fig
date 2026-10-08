//! The SPU (psx-spx "Sound Processing Unit"): 512 KB of sound RAM, 24 ADPCM voices with 4-point
//! interpolation, ADSR and sweep envelopes, pitch modulation and noise, the reverberator with its
//! 44.1/22.05 kHz resampling, CD audio input (from [`CdAudio`]), the capture buffers, manual and
//! DMA4 transfers, and the SPU interrupt (I_STAT bit 9). One sample is 768 CPU cycles (44.1 kHz).
//!
//! The SPU runs lazily: [`Spu::run`] catches it up to the CPU before every register access and
//! at every scheduled batch of [`BATCH`] samples, so the interrupt lands within a batch of where
//! the voice read it. What psx-spx leaves open, and Fig's choice (COMPAT, "SPU"):
//! - Key On and register writes take effect at once (the hardware services them on its own
//!   44.1 kHz grid, 1-2 samples later);
//! - the voice interrupt fires on the 16-byte block a voice starts reading that holds the IRQ
//!   address (the hardware's two reads per sample are finer, and psx-spx says unaligned IRQ
//!   addresses fire unreliably);
//! - the main volume applies to the whole mix, voices, CD and reverb (the block diagram's main
//!   mixer); ATTR's mute silences voices and reverb, not CD audio.

use crate::cdaudio::{self, CdAudio};
use crate::irq::{self, Irq};

pub const RAM: usize = 512 * 1024;
/// CPU cycles per SPU sample.
pub const CYCLES_PER_SAMPLE: u64 = 768;
/// Samples run per scheduled catch-up.
pub const BATCH: u64 = 32;
/// Frames the output buffer keeps when nobody drains it (two seconds).
const OUT_CAP: usize = 2 * 44_100;

// psx-spx "4-Point Gaussian Interpolation" (each four of its entries sum to 7F7Fh-7F81h).
include!("spu_gauss.rs");

/// psx-spx "Reverb Buffer Resampling": the 39-tap FIR (gain 8000h).
#[rustfmt::skip]
const FIR: [i32; 39] = [
    -0x0001, 0, 0x0002, 0, -0x000A, 0, 0x0023, 0, -0x0067, 0, 0x010A, 0, -0x0268, 0, 0x0534, 0,
    -0x0B90, 0, 0x2806, 0x4000, 0x2806, 0, -0x0B90, 0, 0x0534, 0, -0x0268, 0, 0x010A, 0, -0x0067, 0,
    0x0023, 0, -0x000A, 0, 0x0002, 0, -0x0001,
];

#[inline]
fn sat(v: i32) -> i32 {
    v.clamp(-0x8000, 0x7FFF)
}

#[inline]
fn mul(a: i32, b: i32) -> i32 {
    (a * b) >> 15
}

// ---- envelopes ---------------------------------------------------------------------------------

/// One envelope rate: psx-spx "Envelope Operation depending on Shift/Step/Mode/Direction".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Rate {
    exp: bool,
    dec: bool,
    /// Phase negative (sweep volumes only).
    neg: bool,
    shift: u32,
    step: u32,
    /// The rate never steps (all its bits set).
    frozen: bool,
}

/// Steps `level` once per sample at `rate`; `counter` is the envelope's step counter.
fn envelope(level: &mut i32, counter: &mut u32, r: Rate) {
    let mut step = 7 - r.step as i32;
    if r.dec ^ r.neg {
        step = !step;
    }
    step <<= 11u32.saturating_sub(r.shift);
    let mut inc = 0x8000u32 >> r.shift.saturating_sub(11);
    if r.exp && !r.dec && *level > 0x6000 {
        if r.shift < 10 {
            step >>= 2;
        } else if r.shift >= 11 {
            inc >>= 2;
        } else {
            step >>= 1;
            inc >>= 1;
        }
    } else if r.exp && r.dec {
        step = step * *level / 0x8000;
    }
    if r.frozen {
        return;
    }
    inc = inc.max(1);
    *counter += inc;
    if *counter & 0x8000 == 0 {
        return;
    }
    *counter &= 0x7FFF;
    let v = *level + step;
    *level = if !r.dec {
        v.clamp(-0x8000, 0x7FFF)
    } else if r.neg {
        v.clamp(-0x8000, 0)
    } else {
        v.max(0)
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum Phase {
    Attack,
    Decay,
    Sustain,
    #[default]
    Release,
}

/// A volume register (VOLL/VOLR/MVOLL/MVOLR): direct, or a sweep from the current level.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
struct Volume {
    reg: u16,
    level: i32,
    counter: u32,
}

impl Volume {
    fn write(&mut self, v: u16) {
        self.reg = v;
        if v & 0x8000 == 0 {
            self.level = ((v << 1) as i16) as i32;
        }
        self.counter = 0;
    }

    #[inline]
    fn tick(&mut self) {
        let v = self.reg;
        if v & 0x8000 == 0 {
            return;
        }
        let r = Rate {
            exp: v & 0x4000 != 0,
            dec: v & 0x2000 != 0,
            neg: v & 0x1000 != 0,
            shift: (v >> 2) as u32 & 0x1F,
            step: v as u32 & 3,
            frozen: v & 0x7F == 0x7F,
        };
        envelope(&mut self.level, &mut self.counter, r);
    }
}

// ---- voices ------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
struct Voice {
    vol: [Volume; 2],
    pitch: u16,
    ssa: u16,
    adsr1: u16,
    adsr2: u16,
    /// LSAX: the repeat address (8-byte units).
    lsa: u16,
    /// The current block's byte address, its flags and the decoded samples, three older ones in
    /// front for the interpolation.
    cur: u32,
    flags: u8,
    samples: [i16; 31],
    /// ADPCM history (old, older).
    hist: [i32; 2],
    counter: u32,
    phase: Phase,
    env: i32,
    env_counter: u32,
    /// The last output after the envelope (pitch modulation and capture).
    out: i32,
}

impl Voice {
    fn rate(&self) -> Rate {
        let (a1, a2) = (self.adsr1 as u32, self.adsr2 as u32);
        match self.phase {
            Phase::Attack => {
                let (shift, step) = (a1 >> 10 & 0x1F, a1 >> 8 & 3);
                Rate { exp: a1 & 0x8000 != 0, dec: false, neg: false, shift, step, frozen: (shift << 2 | step) == 0x7F }
            }
            Phase::Decay => Rate { exp: true, dec: true, neg: false, shift: a1 >> 4 & 0xF, step: 0, frozen: false },
            Phase::Sustain => {
                let (shift, step) = (a2 >> 8 & 0x1F, a2 >> 6 & 3);
                Rate { exp: a2 & 0x8000 != 0, dec: a2 & 0x4000 != 0, neg: false, shift, step, frozen: (shift << 2 | step) == 0x7F }
            }
            Phase::Release => {
                let shift = a2 & 0x1F;
                Rate { exp: a2 & 0x20 != 0, dec: true, neg: false, shift, step: 0, frozen: shift == 0x1F }
            }
        }
    }

    fn adsr_tick(&mut self) {
        if self.phase == Phase::Release && self.env == 0 {
            return;
        }
        let r = self.rate();
        envelope(&mut self.env, &mut self.env_counter, r);
        match self.phase {
            Phase::Attack if self.env >= 0x7FFF => {
                self.phase = Phase::Decay;
                self.env_counter = 0;
            }
            Phase::Decay if self.env <= ((self.adsr1 as i32 & 0xF) + 1) * 0x800 => {
                self.phase = Phase::Sustain;
                self.env_counter = 0;
            }
            _ => {}
        }
    }

    /// Decodes the block at `cur` (psx-spx "SPU ADPCM Samples": five filters).
    fn decode(&mut self, ram: &[u8]) {
        let a = self.cur as usize & (RAM - 1) & !15;
        let b = &ram[a..a + 16];
        let mut shift = (b[0] & 15) as u32;
        if shift > 12 {
            shift = 9;
        }
        let filter = ((b[0] >> 4) & 7).min(4) as usize;
        let (f0, f1) = (cdaudio::POS[filter], cdaudio::NEG[filter]);
        self.flags = b[1];
        if self.flags & 4 != 0 {
            self.lsa = (a / 8) as u16;
        }
        self.samples.copy_within(28..31, 0);
        let [mut old, mut older] = self.hist;
        for i in 0..28 {
            let nib = (b[2 + i / 2] >> ((i & 1) * 4)) & 15;
            let t = (((nib as i32) << 28) >> 16) >> shift;
            let s = sat(t + ((old * f0 + older * f1 + 32) >> 6));
            self.samples[3 + i] = s as i16;
            older = old;
            old = s;
        }
        self.hist = [old, older];
    }

    fn key_on(&mut self, ram: &[u8]) {
        self.cur = self.ssa as u32 * 8;
        self.samples = [0; 31];
        self.hist = [0; 2];
        self.counter = 0;
        self.phase = Phase::Attack;
        self.env = 0;
        self.env_counter = 0;
        self.decode(ram);
    }

    fn key_off(&mut self) {
        self.phase = Phase::Release;
        self.env_counter = 0;
    }

    /// The interpolated sample at the pitch counter.
    #[inline]
    fn interpolate(&self) -> i32 {
        let i = (self.counter >> 4 & 0xFF) as usize;
        let s = (self.counter >> 12) as usize;
        let w = &self.samples[s..s + 4];
        let g = &GAUSS;
        ((g[0xFF - i] as i32 * w[0] as i32) >> 15)
            + ((g[0x1FF - i] as i32 * w[1] as i32) >> 15)
            + ((g[0x100 + i] as i32 * w[2] as i32) >> 15)
            + ((g[i] as i32 * w[3] as i32) >> 15)
    }
}

// ---- the reverb resamplers ------------------------------------------------------------------

#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
struct Fir {
    ring: Vec<i16>,
    pos: usize,
}

impl Fir {
    fn new() -> Fir {
        Fir { ring: vec![0; 64], pos: 0 }
    }

    #[inline]
    fn push(&mut self, v: i32) {
        self.ring[self.pos & 63] = v as i16;
        self.pos = self.pos.wrapping_add(1);
    }

    /// The filter over the 39 newest inputs (centred 19 back).
    #[inline]
    fn out(&self) -> i32 {
        let mut sum = 0;
        for (k, &h) in FIR.iter().enumerate() {
            if h != 0 {
                sum += self.ring[self.pos.wrapping_sub(1 + k) & 63] as i32 * h;
            }
        }
        sum >> 15
    }
}

// ---- the SPU -----------------------------------------------------------------------------------

#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Spu {
    pub ram: Vec<u8>,
    /// The registers as written, for read-back (1F801C00h-1F801FFFh in halfwords).
    regs: Vec<u16>,
    voices: Vec<Voice>,
    main: [Volume; 2],
    endx: u32,
    attr: u16,
    stat_irq: bool,
    /// The transfer address (bytes) and the manual-write FIFO.
    taddr: u32,
    fifo: Vec<u16>,
    noise_timer: i32,
    noise: u16,
    /// Reverb: the current buffer address (bytes), which side runs next, the resamplers.
    rev_addr: u32,
    rev_right: bool,
    rev_in: [Fir; 2],
    rev_out: [Fir; 2],
    rev_last: [i32; 2],
    capture: u32,
    /// The cycle the next sample is due.
    next_at: u64,
    /// Samples made since power-on.
    pub samples: u64,
    /// Output frames not yet drained (44.1 kHz stereo).
    #[cfg_attr(feature = "savestate", serde(skip))]
    pub out: Vec<[i16; 2]>,
}

impl Default for Spu {
    fn default() -> Spu {
        Spu::new()
    }
}

impl Spu {
    pub fn new() -> Spu {
        Spu {
            ram: vec![0; RAM],
            regs: vec![0; 0x200],
            voices: vec![Voice::default(); 24],
            main: [Volume::default(); 2],
            endx: 0,
            attr: 0,
            stat_irq: false,
            taddr: 0,
            fifo: Vec::with_capacity(32),
            noise_timer: 0,
            noise: 0,
            rev_addr: 0,
            rev_right: false,
            rev_in: [Fir::new(), Fir::new()],
            rev_out: [Fir::new(), Fir::new()],
            rev_last: [0; 2],
            capture: 0,
            next_at: CYCLES_PER_SAMPLE,
            samples: 0,
            out: Vec::with_capacity(4096),
        }
    }

    /// The cycle of the next scheduled catch-up.
    pub fn next_event(&self) -> u64 {
        self.next_at + (BATCH - 1) * CYCLES_PER_SAMPLE
    }

    /// Runs every sample due by `now`.
    pub fn run(&mut self, now: u64, cd: &mut CdAudio, irq: &mut Irq) {
        while self.next_at <= now {
            self.next_at += CYCLES_PER_SAMPLE;
            self.tick(cd, irq);
        }
    }

    fn irq_enabled(&self) -> bool {
        self.attr & 0x8040 == 0x8040
    }

    /// The SPU interrupt when `[addr, addr + len)` holds the IRQ address.
    #[inline]
    fn check_irq(&mut self, addr: u32, len: u32, irq: &mut Irq) {
        if self.attr & 0x8040 != 0x8040 || self.stat_irq {
            return;
        }
        let at = self.regs[0x1A4 / 2] as u32 * 8;
        if at.wrapping_sub(addr & (RAM as u32 - 1)) < len {
            self.stat_irq = true;
            irq.raise(irq::SPU);
        }
    }

    // ---- sound RAM transfers -------------------------------------------------------------

    fn ram_write(&mut self, v: u16, irq: &mut Irq) {
        let a = self.taddr as usize & (RAM - 2);
        self.ram[a..a + 2].copy_from_slice(&v.to_le_bytes());
        self.check_irq(a as u32, 2, irq);
        self.taddr = (a as u32 + 2) & (RAM as u32 - 1);
    }

    fn ram_read(&mut self, irq: &mut Irq) -> u16 {
        let a = self.taddr as usize & (RAM - 2);
        let v = u16::from_le_bytes([self.ram[a], self.ram[a + 1]]);
        self.check_irq(a as u32, 2, irq);
        self.taddr = (a as u32 + 2) & (RAM as u32 - 1);
        v
    }

    /// A DMA4 word to sound RAM (two halfwords, low first).
    pub fn dma_write(&mut self, w: u32, irq: &mut Irq) {
        self.ram_write(w as u16, irq);
        self.ram_write((w >> 16) as u16, irq);
    }

    /// A DMA4 word from sound RAM.
    pub fn dma_read(&mut self, irq: &mut Irq) -> u32 {
        let lo = self.ram_read(irq) as u32;
        lo | (self.ram_read(irq) as u32) << 16
    }

    /// DMA4's request: the transfer mode is DMA write or read.
    pub fn dreq(&self) -> bool {
        self.attr >> 4 & 3 >= 2
    }

    // ---- registers -----------------------------------------------------------------------

    fn statx(&self) -> u16 {
        let mode = self.attr & 0x3F;
        let mut v = mode;
        v |= (self.stat_irq as u16) << 6;
        v |= (self.attr & 0x20) << 2;
        match mode >> 4 {
            2 => v |= 0x100,
            3 => v |= 0x200,
            _ => {}
        }
        v |= ((self.capture >= 0x100) as u16) << 11;
        v
    }

    /// A halfword read at 1F801C00h + `off` (even).
    pub fn read16(&self, off: u32) -> u16 {
        let off = off & 0x3FE;
        match off {
            0x000..=0x17F => {
                let v = &self.voices[(off >> 4) as usize];
                match off & 0xF {
                    0xC => v.env as u16,
                    0xE => v.lsa,
                    _ => self.regs[(off / 2) as usize],
                }
            }
            0x19C => self.endx as u16,
            0x19E => (self.endx >> 16) as u16,
            0x1AA => self.attr,
            0x1AE => self.statx(),
            0x1B8 => self.main[0].level as u16,
            0x1BA => self.main[1].level as u16,
            0x200..=0x25F => self.voices[((off - 0x200) >> 2) as usize].vol[((off >> 1) & 1) as usize].level as u16,
            _ => self.regs[(off / 2) as usize],
        }
    }

    /// A halfword write at 1F801C00h + `off` (even).
    pub fn write16(&mut self, off: u32, v: u16, irq: &mut Irq) {
        let off = off & 0x3FE;
        if off < 0x200 {
            self.regs[(off / 2) as usize] = v;
        }
        match off {
            0x000..=0x17F => {
                let voice = &mut self.voices[(off >> 4) as usize];
                match off & 0xF {
                    0x0 => voice.vol[0].write(v),
                    0x2 => voice.vol[1].write(v),
                    0x4 => voice.pitch = v,
                    0x6 => voice.ssa = v,
                    0x8 => voice.adsr1 = v,
                    0xA => voice.adsr2 = v,
                    0xC => voice.env = v as i16 as i32,
                    _ => voice.lsa = v,
                }
            }
            0x180 => self.main[0].write(v),
            0x182 => self.main[1].write(v),
            0x188 | 0x18A => {
                let base = if off == 0x18A { 16 } else { 0 };
                for i in 0..16 {
                    if v >> i & 1 != 0 && base + i < 24 {
                        self.voices[base + i].key_on(&self.ram);
                        self.endx &= !(1 << (base + i));
                        let a = self.voices[base + i].cur;
                        self.check_irq(a, 16, irq);
                    }
                }
            }
            0x18C | 0x18E => {
                let base = if off == 0x18E { 16 } else { 0 };
                for i in 0..16 {
                    if v >> i & 1 != 0 && base + i < 24 {
                        self.voices[base + i].key_off();
                    }
                }
            }
            0x1A2 => self.rev_addr = v as u32 * 8,
            0x1A6 => self.taddr = v as u32 * 8,
            0x1A8 => {
                if self.attr >> 4 & 3 == 1 {
                    self.ram_write(v, irq);
                } else if self.fifo.len() < 32 {
                    self.fifo.push(v);
                }
            }
            0x1AA => {
                self.attr = v;
                if v & 0x40 == 0 {
                    self.stat_irq = false;
                }
                if v >> 4 & 3 == 1 {
                    let fifo = std::mem::take(&mut self.fifo);
                    for &h in &fifo {
                        self.ram_write(h, irq);
                    }
                    self.fifo = fifo;
                    self.fifo.clear();
                }
            }
            0x200..=0x25F => {
                let vol = &mut self.voices[((off - 0x200) >> 2) as usize].vol[((off >> 1) & 1) as usize];
                vol.level = v as i16 as i32;
            }
            _ => {}
        }
    }

    // ---- a sample ------------------------------------------------------------------------

    fn noise_tick(&mut self) {
        let step = (self.attr >> 8 & 3) as i32 + 4;
        let shift = (self.attr >> 10 & 15) as u32;
        self.noise_timer -= step;
        let n = self.noise;
        let parity = ((n >> 15) ^ (n >> 12) ^ (n >> 11) ^ (n >> 10) ^ 1) & 1;
        if self.noise_timer < 0 {
            self.noise = n << 1 | parity;
            self.noise_timer += 0x20000 >> shift;
            if self.noise_timer < 0 {
                self.noise_timer += 0x20000 >> shift;
            }
        }
    }

    fn reg(&self, off: u32) -> u16 {
        self.regs[(off / 2) as usize]
    }

    fn reg24(&self, off: u32) -> u32 {
        self.reg(off) as u32 | (self.reg(off + 2) as u32) << 16
    }

    fn tick(&mut self, cd: &mut CdAudio, irq: &mut Irq) {
        self.noise_tick();
        let pmon = self.reg24(0x190);
        let non = self.reg24(0x194);
        let eon = self.reg24(0x198);
        let mut dry = [0i32; 2];
        let mut wet = [0i32; 2];
        let mut prev = 0;
        let mut voices = std::mem::take(&mut self.voices);
        let mut irq_reads = 0u32;
        for (n, v) in voices.iter_mut().enumerate() {
            let sample = if non >> n & 1 != 0 {
                self.noise as i16 as i32
            } else if v.env != 0 {
                v.interpolate()
            } else {
                0
            };
            v.adsr_tick();
            let out = mul(sample, v.env);
            v.out = out;
            v.vol[0].tick();
            v.vol[1].tick();
            let (l, r) = (mul(out, v.vol[0].level), mul(out, v.vol[1].level));
            dry[0] += l;
            dry[1] += r;
            if eon >> n & 1 != 0 {
                wet[0] += l;
                wet[1] += r;
            }
            // The pitch counter.
            let mut step = v.pitch as u32;
            if n > 0 && pmon >> n & 1 != 0 {
                let factor = (prev + 0x8000) as u32;
                step = ((step as i16 as i32 * factor as i32) >> 15) as u32 & 0xFFFF;
            }
            v.counter += step.min(0x4000);
            prev = out;
            while v.counter >= 28 << 12 {
                v.counter -= 28 << 12;
                if v.flags & 1 != 0 {
                    self.endx |= 1 << n;
                    v.cur = v.lsa as u32 * 8;
                    if v.flags & 2 == 0 && non >> n & 1 == 0 {
                        v.phase = Phase::Release;
                        v.env = 0;
                    }
                } else {
                    v.cur = (v.cur + 16) & (RAM as u32 - 1);
                }
                v.decode(&self.ram);
                irq_reads |= 1 << n;
            }
        }
        self.voices = voices;
        while irq_reads != 0 {
            let n = irq_reads.trailing_zeros() as usize;
            irq_reads &= irq_reads - 1;
            let a = self.voices[n].cur;
            self.check_irq(a, 16, irq);
        }

        // CD input and the capture buffers (always running).
        let cdf = cd.pop();
        let cap = self.capture * 2;
        let v1 = sat(self.voices[1].out) as i16;
        let v3 = sat(self.voices[3].out) as i16;
        for (base, s) in [(0x000, cdf[0]), (0x400, cdf[1]), (0x800, v1), (0xC00, v3)] {
            let a = (base + cap) as usize;
            self.ram[a..a + 2].copy_from_slice(&s.to_le_bytes());
            if self.reg(0x1AC) & 0xC != 0 {
                self.check_irq(a as u32, 2, irq);
            }
        }
        self.capture = (self.capture + 1) & 0x1FF;
        let mut cdm = [0i32; 2];
        if self.attr & 1 != 0 {
            cdm = [mul(cdf[0] as i32, self.reg(0x1B0) as i16 as i32), mul(cdf[1] as i32, self.reg(0x1B2) as i16 as i32)];
            if self.attr & 4 != 0 {
                wet[0] += cdm[0];
                wet[1] += cdm[1];
            }
        }

        let rev = self.reverb([sat(wet[0]), sat(wet[1])]);
        let unmuted = self.attr & 0x4000 != 0;
        self.main[0].tick();
        self.main[1].tick();
        let mut frame = [0i16; 2];
        for ch in 0..2 {
            let mut s = cdm[ch];
            if unmuted {
                s += sat(dry[ch]) + rev[ch];
            }
            frame[ch] = sat(mul(sat(s), self.main[ch].level)) as i16;
        }
        if self.out.len() >= OUT_CAP {
            self.out.drain(..OUT_CAP / 2);
        }
        self.out.push(frame);
        self.samples += 1;
    }

    // ---- reverb ------------------------------------------------------------------------------

    fn rev_at(&self, off: i64) -> usize {
        let base = self.reg(0x1A2) as i64 * 8;
        let size = (RAM as i64 - base).max(2);
        let a = base + (self.rev_addr as i64 - base + off).rem_euclid(size);
        a as usize & (RAM - 2)
    }

    fn rev_read(&self, off: i64) -> i32 {
        let a = self.rev_at(off);
        i16::from_le_bytes([self.ram[a], self.ram[a + 1]]) as i32
    }

    fn rev_write(&mut self, off: i64, v: i32) {
        let a = self.rev_at(off);
        self.ram[a..a + 2].copy_from_slice(&(sat(v) as i16).to_le_bytes());
    }

    /// A reverb register (1F801DC0h + 2*i) as a signed volume, or as a byte offset.
    fn rv(&self, i: u32) -> i32 {
        self.reg(0x1C0 + 2 * i) as i16 as i32
    }

    fn ro(&self, i: u32) -> i64 {
        self.reg(0x1C0 + 2 * i) as i64 * 8
    }

    /// The reverberator at 44.1 kHz: the input resampled down, one side computed per sample
    /// (left then right, psx-spx "Notes"), the output resampled up.
    fn reverb(&mut self, input: [i32; 2]) -> [i32; 2] {
        let evol = [self.reg(0x184) as i16 as i32, self.reg(0x186) as i16 as i32];
        let master = self.attr & 0x80 != 0;
        if !master && evol == [0, 0] {
            return [0, 0];
        }
        self.rev_in[0].push(input[0]);
        self.rev_in[1].push(input[1]);
        let ch = self.rev_right as usize;
        let x = sat(mul(sat(self.rev_in[ch].out()), self.rv(30 + ch as u32)));
        if master {
            let (viir, vwall) = (self.rv(2), self.rv(7));
            let m_same = self.ro(10 + ch as u32);
            let d_same = self.ro(16 + ch as u32);
            let m_diff = self.ro(18 + ch as u32);
            let d_diff = self.ro(25 - ch as u32);
            let prev = self.rev_read(m_same - 2);
            let same = sat(mul(sat(x + mul(self.rev_read(d_same), vwall) - prev), viir) + prev);
            self.rev_write(m_same, same);
            let prev = self.rev_read(m_diff - 2);
            let diff = sat(mul(sat(x + mul(self.rev_read(d_diff), vwall) - prev), viir) + prev);
            self.rev_write(m_diff, diff);
        }
        let c = ch as u32;
        let mut out = sat(mul(self.rv(3), self.rev_read(self.ro(12 + c)))
            + mul(self.rv(4), self.rev_read(self.ro(14 + c)))
            + mul(self.rv(5), self.rev_read(self.ro(20 + c)))
            + mul(self.rv(6), self.rev_read(self.ro(22 + c))));
        for (m, d, vol) in [(26 + c, 0, 8), (28 + c, 1, 9)] {
            let at = self.ro(m);
            let t = self.rev_read(at - self.ro(d));
            let vapf = self.rv(vol);
            out = sat(out - mul(vapf, t));
            if master {
                self.rev_write(at, out);
            }
            out = sat(mul(out, vapf) + t);
        }
        self.rev_last[ch] = mul(out, evol[ch]);
        if self.rev_right {
            let base = self.reg(0x1A2) as u32 * 8;
            self.rev_addr = ((self.rev_addr + 2) & 0x7FFFE).max(base);
        }
        self.rev_right = !self.rev_right;
        // Up: each side's 22.05 kHz output goes in on its own sample, zeros between.
        for side in 0..2 {
            self.rev_out[side].push(if side == ch { self.rev_last[side] } else { 0 });
        }
        [sat(self.rev_out[0].out() * 2), sat(self.rev_out[1].out() * 2)]
    }

    /// Takes the frames made since the last call.
    pub fn drain(&mut self, out: &mut Vec<[i16; 2]>) {
        out.append(&mut self.out);
    }

    /// Clears buffered output (a state load starts a new timeline).
    pub fn clear_output(&mut self) {
        self.out.clear();
    }

    /// Whether the IRQ is enabled and its flag set (for tests).
    pub fn irq_flag(&self) -> bool {
        self.stat_irq && self.irq_enabled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spu() -> (Spu, CdAudio, Irq) {
        (Spu::new(), CdAudio::new(), Irq::default())
    }

    fn put_block(s: &mut Spu, at: usize, header: u8, flags: u8, nibbles: u8) {
        s.ram[at] = header;
        s.ram[at + 1] = flags;
        s.ram[at + 2..at + 16].fill(nibbles);
    }

    #[test]
    fn manual_and_dma_writes_land_in_sound_ram() {
        let (mut s, _, mut irq) = spu();
        s.write16(0x1A6, 0x200, &mut irq); // 1000h
        s.write16(0x1A8, 0x1234, &mut irq);
        s.write16(0x1A8, 0x5678, &mut irq);
        assert_eq!(&s.ram[0x1000..0x1004], &[0, 0, 0, 0], "held in the FIFO");
        s.write16(0x1AA, 0x0010, &mut irq);
        assert_eq!(&s.ram[0x1000..0x1004], &[0x34, 0x12, 0x78, 0x56]);
        assert_eq!(s.read16(0x1AE) & 0x3F, 0x10, "STATX mirrors ATTR's mode");
        s.write16(0x1AA, 0x0020, &mut irq);
        assert!(s.dreq());
        s.write16(0x1A6, 0x400, &mut irq);
        s.dma_write(0xAABB_CCDD, &mut irq);
        assert_eq!(&s.ram[0x2000..0x2004], &[0xDD, 0xCC, 0xBB, 0xAA]);
        s.write16(0x1AA, 0x0030, &mut irq);
        s.write16(0x1A6, 0x400, &mut irq);
        assert_eq!(s.dma_read(&mut irq), 0xAABB_CCDD);
    }

    #[test]
    fn a_transfer_to_the_irq_address_raises_the_interrupt() {
        let (mut s, _, mut irq) = spu();
        s.write16(0x1A4, 0x201, &mut irq); // 1008h
        s.write16(0x1AA, 0x8060, &mut irq); // enabled, IRQ on, DMA write
        s.write16(0x1A6, 0x200, &mut irq);
        s.dma_write(0, &mut irq);
        assert_eq!(irq.stat & 1 << irq::SPU, 0);
        s.dma_write(0, &mut irq);
        s.dma_write(0, &mut irq);
        assert_ne!(irq.stat & 1 << irq::SPU, 0);
        assert_ne!(s.read16(0x1AE) & 0x40, 0);
        s.write16(0x1AA, 0x8020, &mut irq);
        assert_eq!(s.read16(0x1AE) & 0x40, 0, "acknowledged by clearing ATTR bit 6");
    }

    #[test]
    fn a_keyed_on_voice_plays_attacks_and_reaches_loop_end() {
        let (mut s, mut cd, mut irq) = spu();
        // A one-block looping sample: shift 0, filter 0, nibbles 7 (7000h).
        put_block(&mut s, 0x1000, 0x00, 0x07, 0x77);
        s.write16(0x0006, 0x200, &mut irq); // SSA
        s.write16(0x0004, 0x1000, &mut irq); // 44.1 kHz
        s.write16(0x0000, 0x3FFF, &mut irq);
        s.write16(0x0002, 0x3FFF, &mut irq);
        s.write16(0x0008, 0x000F, &mut irq); // fastest linear attack, sustain level max
        s.write16(0x000A, 0x0000, &mut irq);
        s.write16(0x0180, 0x3FFF, &mut irq);
        s.write16(0x0182, 0x3FFF, &mut irq);
        s.write16(0x01AA, 0xC000, &mut irq);
        s.write16(0x0188, 1, &mut irq);
        assert_eq!(s.read16(0x19C) & 1, 0);
        s.run(CYCLES_PER_SAMPLE * 200, &mut cd, &mut irq);
        assert_eq!(s.read16(0x0C), 0x7FFF, "attack reached the top");
        assert_eq!(s.read16(0x19C) & 1, 1, "ENDX set at the loop end");
        let f = *s.out.last().unwrap();
        assert!(f[0] > 0x5000 && f[0] == f[1], "{f:?}");
        // Key off: release (rate 0) falls to zero.
        s.write16(0x018C, 1, &mut irq);
        s.run(CYCLES_PER_SAMPLE * 2000, &mut cd, &mut irq);
        assert_eq!(s.read16(0x0C), 0);
        assert_eq!(*s.out.last().unwrap(), [0, 0]);
    }

    #[test]
    fn end_without_repeat_mutes_the_voice() {
        let (mut s, mut cd, mut irq) = spu();
        put_block(&mut s, 0x1000, 0x00, 0x01, 0x77);
        put_block(&mut s, 0x1010, 0x00, 0x07, 0x00);
        s.write16(0x000E, 0x202, &mut irq);
        s.write16(0x0006, 0x200, &mut irq);
        s.write16(0x0004, 0x1000, &mut irq);
        s.write16(0x0008, 0x000F, &mut irq);
        s.write16(0x0188, 1, &mut irq);
        s.run(CYCLES_PER_SAMPLE * 20, &mut cd, &mut irq);
        assert_ne!(s.read16(0x0C), 0);
        s.run(CYCLES_PER_SAMPLE * 40, &mut cd, &mut irq);
        assert_eq!(s.read16(0x0C), 0, "End+Mute: envelope to zero");
        assert_eq!(s.read16(0x0E), 0x202, "jumped to the repeat address");
    }

    #[test]
    fn a_voice_reading_the_irq_address_raises_the_interrupt() {
        let (mut s, mut cd, mut irq) = spu();
        put_block(&mut s, 0x1000, 0x00, 0x00, 0x00);
        put_block(&mut s, 0x1010, 0x00, 0x03, 0x00);
        s.write16(0x000E, 0x200, &mut irq);
        s.write16(0x0006, 0x200, &mut irq);
        s.write16(0x0004, 0x1000, &mut irq);
        s.write16(0x01A4, 0x202, &mut irq);
        s.write16(0x01AA, 0x8040, &mut irq);
        s.write16(0x0188, 1, &mut irq);
        s.run(CYCLES_PER_SAMPLE * 27, &mut cd, &mut irq);
        assert_eq!(irq.stat & 1 << irq::SPU, 0);
        s.run(CYCLES_PER_SAMPLE * 29, &mut cd, &mut irq);
        assert_ne!(irq.stat & 1 << irq::SPU, 0);
    }

    #[test]
    fn cd_audio_mixes_through_its_volume_and_capture() {
        let (mut s, mut cd, mut irq) = spu();
        let mut raw = vec![0u8; 2352];
        for f in raw.chunks_mut(4) {
            f.copy_from_slice(&[0x00, 0x20, 0x00, 0xE0]);
        }
        cd.cdda(Some(&raw));
        s.write16(0x1B0, 0x7FFF, &mut irq);
        s.write16(0x1B2, 0x4000, &mut irq);
        s.write16(0x180, 0x3FFF, &mut irq);
        s.write16(0x182, 0x3FFF, &mut irq);
        s.write16(0x1AA, 0x0001, &mut irq); // CD on; SPU muted: CD still plays
        s.run(CYCLES_PER_SAMPLE * 4, &mut cd, &mut irq);
        assert_eq!(s.out[3], [0x1FFE, -0x1000]);
        assert_eq!(&s.ram[0..2], &[0x00, 0x20], "captured before the volume");
        assert_eq!(&s.ram[0x400..0x402], &[0x00, 0xE0]);
    }

    #[test]
    fn the_gauss_table_is_normalised() {
        for i in 0..256 {
            let s = GAUSS[i] as i32 + GAUSS[0xFF - i] as i32 + GAUSS[0x100 + i] as i32 + GAUSS[0x1FF - i] as i32;
            assert!((0x7F7F..=0x7F81).contains(&s));
        }
    }

    #[test]
    fn exponential_decrease_slows_as_it_falls() {
        let r = Rate { exp: true, dec: true, neg: false, shift: 0, step: 0, frozen: false };
        let (mut l, mut c) = (0x7FFF, 0);
        envelope(&mut l, &mut c, r);
        let big = 0x7FFF - l;
        let (mut l2, mut c2) = (0x1000, 0);
        envelope(&mut l2, &mut c2, r);
        assert!(0x1000 - l2 < big);
    }
}
