//! The CD-ROM controller's sound output (psx-spx "CDROM XA Audio ADPCM Compression", "CD Audio
//! Commands", ATV0-ATV3/ADPCTL): CD-DA sectors and decoded XA-ADPCM sectors become 44.1 kHz
//! stereo frames, through the ATV volume matrix and the mutes, into a FIFO the SPU takes one frame
//! from per sample ([`CdAudio::pop`]).
//!
//! XA-ADPCM: 18 portions of 128 bytes per sector, 4-bit or 8-bit, mono or stereo, 37800 Hz or
//! 18900 Hz, decoded with the four XA filters and resampled to 44100 Hz by psx-spx's 25-point
//! zigzag interpolation (seven 29-tap tables, one output after each of seven inputs out of every
//! six). 18900 Hz sectors go through the same resampler with each sample fed twice: psx-spx says
//! only that 18900 Hz uses "lower-pitch zigzag"; the duplication is Fig's (COMPAT).

use std::collections::VecDeque;

/// XA's filter coefficients (psx-spx "Pos/neg Tables"; XA uses the first four).
pub const POS: [i32; 5] = [0, 60, 115, 98, 122];
pub const NEG: [i32; 5] = [0, 0, -52, -55, -60];

/// psx-spx's zigzag tables, `ZIGZAG[t][i - 1]` for Table t+1 at index i (1..29).
#[rustfmt::skip]
const ZIGZAG: [[i32; 29]; 7] = [
    [0, 0, 0, 0, 0, -0x0002, 0x000A, -0x0022, 0x0041, -0x0054, 0x0034, 0x0009, -0x010A, 0x0400, -0x0A78,
     0x234C, 0x6794, -0x1780, 0x0BCD, -0x0623, 0x0350, -0x016D, 0x006B, 0x000A, -0x0010, 0x0011, -0x0008, 0x0003, -0x0001],
    [0, 0, 0, -0x0002, 0, 0x0003, -0x0013, 0x003C, -0x004B, 0x00A2, -0x00E3, 0x0132, -0x0043, -0x0267, 0x0C9D,
     0x74BB, -0x11B4, 0x09B8, -0x05BF, 0x0372, -0x01A8, 0x00A6, -0x001B, 0x0005, 0x0006, -0x0008, 0x0003, -0x0001, 0],
    [0, 0, -0x0001, 0x0003, -0x0002, -0x0005, 0x001F, -0x004A, 0x00B3, -0x0192, 0x02B1, -0x039E, 0x04F8, -0x05A6, 0x7939,
     -0x05A6, 0x04F8, -0x039E, 0x02B1, -0x0192, 0x00B3, -0x004A, 0x001F, -0x0005, -0x0002, 0x0003, -0x0001, 0, 0],
    [0, -0x0001, 0x0003, -0x0008, 0x0006, 0x0005, -0x001B, 0x00A6, -0x01A8, 0x0372, -0x05BF, 0x09B8, -0x11B4, 0x74BB, 0x0C9D,
     -0x0267, -0x0043, 0x0132, -0x00E3, 0x00A2, -0x004B, 0x003C, -0x0013, 0x0003, 0, -0x0002, 0, 0, 0],
    [-0x0001, 0x0003, -0x0008, 0x0011, -0x0010, 0x000A, 0x006B, -0x016D, 0x0350, -0x0623, 0x0BCD, -0x1780, 0x6794, 0x234C, -0x0A78,
     0x0400, -0x010A, 0x0009, 0x0034, -0x0054, 0x0041, -0x0022, 0x000A, -0x0001, 0, 0x0001, 0, 0, 0],
    [0x0002, -0x0008, 0x0010, -0x0023, 0x002B, 0x001A, -0x00EB, 0x027B, -0x0548, 0x0AFA, -0x16FA, 0x53E0, 0x3C07, -0x1249, 0x080E,
     -0x0347, 0x015B, -0x0044, -0x0017, 0x0046, -0x0023, 0x0011, -0x0005, 0, 0, 0, 0, 0, 0],
    [-0x0005, 0x0011, -0x0023, 0x0046, -0x0017, -0x0044, 0x015B, -0x0347, 0x080E, -0x1249, 0x3C07, 0x53E0, -0x16FA, 0x0AFA, -0x0548,
     0x027B, -0x00EB, 0x001A, 0x002B, -0x0023, 0x0010, -0x0008, 0x0002, 0, 0, 0, 0, 0, 0],
];

/// At most this many frames wait in the FIFO (a little over four XA sectors' worth); a stall on
/// the SPU side drops the oldest.
const FIFO_CAP: usize = 4 * 2352 + 1024;

#[inline]
fn clamp16(v: i32) -> i16 {
    v.clamp(-0x8000, 0x7FFF) as i16
}

/// The zigzag resampler for one channel.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
struct Zigzag {
    ring: [i16; 32],
}

impl Zigzag {
    fn out(&self, p: usize, table: &[i32; 29]) -> i16 {
        let mut sum = 0;
        for (i, &t) in table.iter().enumerate() {
            sum += self.ring[(p.wrapping_sub(i + 1)) & 31] as i32 * t;
        }
        // psx-spx divides each product by 8000h; one division of the sum keeps the low bits
        // its per-term truncation loses on quiet passages (its formula is "nearly correct").
        clamp16(sum >> 15)
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct CdAudio {
    fifo: VecDeque<[i16; 2]>,
    /// XA decoder history (old, older) per channel.
    hist: [[i32; 2]; 2],
    zig: [Zigzag; 2],
    pos: usize,
    sixstep: u32,
    /// ATV0-ATV3 as applied (L->L, L->R, R->R, R->L), and as written before CHNGATV.
    atv: [u8; 4],
    atv_next: [u8; 4],
    /// ADPCTL bit 0: XA output muted.
    pub xa_mute: bool,
    /// The Mute command (CD-DA and XA output forced to zero; decoding goes on).
    pub muted: bool,
}

impl Default for CdAudio {
    fn default() -> CdAudio {
        CdAudio::new()
    }
}

impl CdAudio {
    pub fn new() -> CdAudio {
        CdAudio {
            fifo: VecDeque::with_capacity(FIFO_CAP),
            hist: [[0; 2]; 2],
            zig: [Zigzag { ring: [0; 32] }, Zigzag { ring: [0; 32] }],
            pos: 0,
            sixstep: 6,
            atv: [0x80, 0, 0x80, 0],
            atv_next: [0x80, 0, 0x80, 0],
            xa_mute: false,
            muted: false,
        }
    }

    /// The next frame for the SPU (silence when nothing is playing).
    #[inline]
    pub fn pop(&mut self) -> [i16; 2] {
        self.fifo.pop_front().unwrap_or([0, 0])
    }

    /// Frames waiting.
    pub fn queued(&self) -> usize {
        self.fifo.len()
    }

    /// Drops everything waiting (a seek, a stop).
    pub fn flush(&mut self) {
        self.fifo.clear();
    }

    /// An ATVn register write (n = 0..3), applied on [`CdAudio::adpctl`] with CHNGATV.
    pub fn set_atv(&mut self, n: usize, v: u8) {
        self.atv_next[n] = v;
    }

    /// ADPCTL: bit 0 mutes XA, bit 5 applies the ATV values written.
    pub fn adpctl(&mut self, v: u8) {
        self.xa_mute = v & 1 != 0;
        if v & 0x20 != 0 {
            self.atv = self.atv_next;
        }
    }

    fn push(&mut self, l: i16, r: i16, xa: bool) {
        let [ll, lr, rr, rl] = self.atv.map(|v| v as i32);
        let (l, r) = (l as i32, r as i32);
        let frame =
            if self.muted || (xa && self.xa_mute) { [0, 0] } else { [clamp16((l * ll + r * rl) >> 7), clamp16((r * rr + l * lr) >> 7)] };
        if self.fifo.len() >= FIFO_CAP {
            self.fifo.pop_front();
        }
        self.fifo.push_back(frame);
    }

    /// A CD-DA sector (2352 bytes of 16-bit little-endian L/R frames), or silence of the same
    /// length for a data sector under Play.
    pub fn cdda(&mut self, raw: Option<&[u8]>) {
        for i in 0..588 {
            let (l, r) = match raw {
                Some(b) => (i16::from_le_bytes([b[i * 4], b[i * 4 + 1]]), i16::from_le_bytes([b[i * 4 + 2], b[i * 4 + 3]])),
                None => (0, 0),
            };
            self.push(l, r, false);
        }
    }

    /// One 37800 Hz sample pair into the resampler; seven 44100 Hz frames out per six in.
    fn resample(&mut self, l: i16, r: i16) {
        let p = self.pos & 31;
        self.zig[0].ring[p] = l;
        self.zig[1].ring[p] = r;
        self.pos = self.pos.wrapping_add(1);
        self.sixstep -= 1;
        if self.sixstep == 0 {
            self.sixstep = 6;
            for t in &ZIGZAG {
                let (a, b) = (self.zig[0].out(self.pos, t), self.zig[1].out(self.pos, t));
                self.push(a, b, true);
            }
        }
    }

    /// An XA-ADPCM sector (the whole raw 2352 bytes; the coding info is subheader byte 3).
    pub fn xa(&mut self, raw: &[u8]) {
        let ci = raw[19];
        let stereo = ci & 3 == 1;
        let half_rate = (ci >> 2) & 3 == 1;
        let eight_bit = (ci >> 4) & 3 == 1;
        let mut out = [[0i16; 28 * 8]; 2];
        for portion in 0..18 {
            let src = &raw[24 + portion * 128..24 + (portion + 1) * 128];
            let n = if stereo {
                if eight_bit {
                    for blk in 0..2 {
                        self.decode(src, blk * 2, true, 0, &mut out[0][blk * 28..]);
                        self.decode(src, blk * 2 + 1, true, 1, &mut out[1][blk * 28..]);
                    }
                    56
                } else {
                    for blk in 0..4 {
                        self.decode(src, blk * 2, false, 0, &mut out[0][blk * 28..]);
                        self.decode(src, blk * 2 + 1, false, 1, &mut out[1][blk * 28..]);
                    }
                    112
                }
            } else {
                let blocks = if eight_bit { 4 } else { 8 };
                for blk in 0..blocks {
                    self.decode(src, blk, eight_bit, 0, &mut out[0][blk * 28..]);
                }
                blocks * 28
            };
            let [left, right] = &out;
            for (i, &l) in left[..n].iter().enumerate() {
                let r = if stereo { right[i] } else { l };
                self.resample(l, r);
                if half_rate {
                    self.resample(l, r);
                }
            }
        }
    }

    /// psx-spx decode_28_nibbles for block `blk` of a portion (`blk` counts the header bytes at
    /// 04h..0Bh; a 4-bit block's nibbles are byte blk/2 of each data word, low nibble for even).
    fn decode(&mut self, src: &[u8], blk: usize, eight_bit: bool, ch: usize, dst: &mut [i16]) {
        let h = src[4 + blk];
        let mut shift = (h & 15) as u32;
        if shift > 12 {
            shift = 9;
        }
        let filter = ((h >> 4) & 3) as usize;
        let (f0, f1) = (POS[filter], NEG[filter]);
        let [mut old, mut older] = self.hist[ch];
        for (j, d) in dst.iter_mut().take(28).enumerate() {
            let t = if eight_bit {
                ((src[16 + blk + j * 4] as i8 as i32) << 8) >> shift
            } else {
                let byte = src[16 + blk / 2 + j * 4];
                let nib = if blk & 1 == 0 { byte & 15 } else { byte >> 4 };
                (((nib as i32) << 28) >> 16) >> shift
            };
            let s = (t + ((old * f0 + older * f1 + 32) >> 6)).clamp(-0x8000, 0x7FFF);
            *d = s as i16;
            older = old;
            old = s;
        }
        self.hist[ch] = [old, older];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zigzag_tables_are_psx_spx_s() {
        // psx-spx's tables pass DC at 73E5h-741Dh of 8000h (a gain of about 0.906, varying by
        // phase): checked here so a mistyped entry shows.
        let sums: Vec<i32> = ZIGZAG.iter().map(|t| t.iter().sum()).collect();
        assert_eq!(sums, [0x73EB, 0x741D, 0x73E5, 0x741D, 0x73ED, 0x7408, 0x7408]);
    }

    #[test]
    fn atv_matrix_and_mutes() {
        let mut a = CdAudio::new();
        let mut raw = vec![0u8; 2352];
        raw[0..4].copy_from_slice(&[0x00, 0x10, 0x00, 0xF0]); // L 1000h, R F000h
        a.cdda(Some(&raw));
        assert_eq!(a.pop(), [0x1000, -0x1000]);
        a.flush();
        // Mono: all four at 40h.
        for n in 0..4 {
            a.set_atv(n, 0x40);
        }
        a.cdda(Some(&raw));
        assert_eq!(a.pop(), [0x1000, -0x1000], "not applied before CHNGATV");
        a.flush();
        a.adpctl(0x20);
        a.cdda(Some(&raw));
        assert_eq!(a.pop(), [0, 0]);
        a.flush();
        a.muted = true;
        raw[0..4].copy_from_slice(&[0x00, 0x10, 0x00, 0x10]);
        a.cdda(Some(&raw));
        assert_eq!(a.pop(), [0, 0]);
    }

    #[test]
    fn an_xa_sector_makes_2352_frames_at_37800_stereo() {
        // 37800 Hz stereo 4-bit: 18 x 4 x 28 = 2016 pairs, x 7/6 = 2352 frames.
        let mut a = CdAudio::new();
        let mut raw = vec![0u8; 2352];
        raw[19] = 1;
        a.xa(&raw);
        assert_eq!(a.queued(), 2352);
        // 18900 Hz mono 4-bit: 18 x 8 x 28 = 4032 samples, doubled, x 7/6 = 9408.
        let mut b = CdAudio::new();
        raw[19] = 4;
        b.xa(&raw);
        assert_eq!(b.queued(), 9408.min(FIFO_CAP));
    }

    #[test]
    fn xa_decodes_a_constant_through_filter_0() {
        // Shift 12-8=4... header 08h: shift 8, filter 0; nibble 1 => (1 << 12) >> 8 = 16.
        let mut a = CdAudio::new();
        let mut raw = vec![0u8; 2352];
        for p in 0..18 {
            let s = 24 + p * 128;
            raw[s + 4..s + 12].fill(0x08);
            for j in 0..28 {
                raw[s + 16 + j * 4..s + 20 + j * 4].fill(0x11);
            }
        }
        a.xa(&raw);
        let frames: Vec<_> = (0..a.queued()).map(|_| a.pop()).collect();
        // Past the resampler's warm-up the DC level comes through at the tables' gain.
        for f in &frames[100..] {
            assert!(f[0] == 14 && f[0] == f[1], "{f:?}");
        }
    }
}
