//! COP2, the GTE (psx-spx "Geometry Transformation Engine"): the 64 registers with their read
//! and write rules (sign/zero extension, the SXYP and IRGB/ORGB mirrors, LZCR, the FLAG mask),
//! the saturation and FLAG rules, every command, and the UNR division with its table.
//!
//! Sums run in 64 bits; each MAC1-3 accumulation step is checked against 44 bits (FLAG bits
//! 30-25) and wrapped to them, MAC0 against 32 bits (bits 16-15).

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Gte {
    pub data: [u32; 32],
    pub control: [u32; 32],
}

/// psx-spx "GTE Division Inaccuracy": unr_table[000h..100h].
#[rustfmt::skip]
pub const UNR_TABLE: [u8; 257] = [
    0xFF, 0xFD, 0xFB, 0xF9, 0xF7, 0xF5, 0xF3, 0xF1, 0xEF, 0xEE, 0xEC, 0xEA, 0xE8, 0xE6, 0xE4, 0xE3,
    0xE1, 0xDF, 0xDD, 0xDC, 0xDA, 0xD8, 0xD6, 0xD5, 0xD3, 0xD1, 0xD0, 0xCE, 0xCD, 0xCB, 0xC9, 0xC8,
    0xC6, 0xC5, 0xC3, 0xC1, 0xC0, 0xBE, 0xBD, 0xBB, 0xBA, 0xB8, 0xB7, 0xB5, 0xB4, 0xB2, 0xB1, 0xB0,
    0xAE, 0xAD, 0xAB, 0xAA, 0xA9, 0xA7, 0xA6, 0xA4, 0xA3, 0xA2, 0xA0, 0x9F, 0x9E, 0x9C, 0x9B, 0x9A,
    0x99, 0x97, 0x96, 0x95, 0x94, 0x92, 0x91, 0x90, 0x8F, 0x8D, 0x8C, 0x8B, 0x8A, 0x89, 0x87, 0x86,
    0x85, 0x84, 0x83, 0x82, 0x81, 0x7F, 0x7E, 0x7D, 0x7C, 0x7B, 0x7A, 0x79, 0x78, 0x77, 0x75, 0x74,
    0x73, 0x72, 0x71, 0x70, 0x6F, 0x6E, 0x6D, 0x6C, 0x6B, 0x6A, 0x69, 0x68, 0x67, 0x66, 0x65, 0x64,
    0x63, 0x62, 0x61, 0x60, 0x5F, 0x5E, 0x5D, 0x5D, 0x5C, 0x5B, 0x5A, 0x59, 0x58, 0x57, 0x56, 0x55,
    0x54, 0x53, 0x53, 0x52, 0x51, 0x50, 0x4F, 0x4E, 0x4D, 0x4D, 0x4C, 0x4B, 0x4A, 0x49, 0x48, 0x48,
    0x47, 0x46, 0x45, 0x44, 0x43, 0x43, 0x42, 0x41, 0x40, 0x3F, 0x3F, 0x3E, 0x3D, 0x3C, 0x3C, 0x3B,
    0x3A, 0x39, 0x39, 0x38, 0x37, 0x36, 0x36, 0x35, 0x34, 0x33, 0x33, 0x32, 0x31, 0x31, 0x30, 0x2F,
    0x2E, 0x2E, 0x2D, 0x2C, 0x2C, 0x2B, 0x2A, 0x2A, 0x29, 0x28, 0x28, 0x27, 0x26, 0x26, 0x25, 0x24,
    0x24, 0x23, 0x22, 0x22, 0x21, 0x20, 0x20, 0x1F, 0x1E, 0x1E, 0x1D, 0x1D, 0x1C, 0x1B, 0x1B, 0x1A,
    0x19, 0x19, 0x18, 0x18, 0x17, 0x16, 0x16, 0x15, 0x15, 0x14, 0x14, 0x13, 0x12, 0x12, 0x11, 0x11,
    0x10, 0x0F, 0x0F, 0x0E, 0x0E, 0x0D, 0x0D, 0x0C, 0x0C, 0x0B, 0x0A, 0x0A, 0x09, 0x09, 0x08, 0x08,
    0x07, 0x07, 0x06, 0x06, 0x05, 0x05, 0x04, 0x04, 0x03, 0x03, 0x02, 0x02, 0x01, 0x01, 0x00, 0x00,
    0x00,
];

// FLAG bits.
const F_MAC_POS: [u32; 3] = [1 << 30, 1 << 29, 1 << 28];
const F_MAC_NEG: [u32; 3] = [1 << 27, 1 << 26, 1 << 25];
const F_IR: [u32; 3] = [1 << 24, 1 << 23, 1 << 22];
const F_COLOR: [u32; 3] = [1 << 21, 1 << 20, 1 << 19];
const F_SZ: u32 = 1 << 18;
const F_DIV: u32 = 1 << 17;
const F_MAC0_POS: u32 = 1 << 16;
const F_MAC0_NEG: u32 = 1 << 15;
const F_SX: u32 = 1 << 14;
const F_SY: u32 = 1 << 13;
const F_IR0: u32 = 1 << 12;
/// The bits FLAG bit 31 ORs together (30-23 and 18-13).
const F_ERROR: u32 = 0x7F87_E000;

/// The H/SZ3 division (psx-spx "GTE Division Inaccuracy"): the quotient, saturated to 1FFFFh,
/// and whether it overflowed (H >= SZ3*2).
pub fn divide(h: u16, sz3: u16) -> (u32, bool) {
    if (h as u32) < (sz3 as u32) * 2 {
        let z = sz3.leading_zeros();
        let n = (h as u64) << z;
        let d = (sz3 as u64) << z;
        let u = UNR_TABLE[((d - 0x7FC0) >> 7) as usize] as u64 + 0x101;
        let d = (0x200_0080 - d * u) >> 8;
        let d = (0x80 + d * u) >> 8;
        (((n * d + 0x8000) >> 16).min(0x1FFFF) as u32, false)
    } else {
        (0x1FFFF, true)
    }
}

fn lo(v: u32) -> i64 {
    v as i16 as i64
}
fn hi(v: u32) -> i64 {
    (v >> 16) as i16 as i64
}

/// Which matrix/vector a step uses.
#[derive(Clone, Copy)]
enum Mx {
    Rotation,
    Light,
    Color,
    Garbage,
}

impl Gte {
    // ---- register access ------------------------------------------------------------------

    pub fn read_data(&self, r: usize) -> u32 {
        let d = &self.data;
        match r {
            1 | 3 | 5 | 8..=11 => d[r] as i16 as i32 as u32,
            7 | 16..=19 => d[r] & 0xFFFF,
            15 => d[14],
            28 | 29 => {
                let c = |v: u32| ((v as i16 as i32) >> 7).clamp(0, 0x1F) as u32;
                c(d[9]) | c(d[10]) << 5 | c(d[11]) << 10
            }
            31 => {
                let v = d[30];
                if (v as i32) < 0 { v.leading_ones() } else { v.leading_zeros() }
            }
            _ => d[r],
        }
    }

    pub fn write_data(&mut self, r: usize, v: u32) {
        let d = &mut self.data;
        match r {
            15 => {
                d[12] = d[13];
                d[13] = d[14];
                d[14] = v;
            }
            28 => {
                d[9] = (v & 0x1F) << 7;
                d[10] = ((v >> 5) & 0x1F) << 7;
                d[11] = ((v >> 10) & 0x1F) << 7;
            }
            29 | 31 => {}
            _ => d[r] = v,
        }
    }

    pub fn read_control(&self, r: usize) -> u32 {
        match r {
            4 | 12 | 20 | 26 | 27 | 29 | 30 => self.control[r] as i16 as i32 as u32,
            _ => self.control[r],
        }
    }

    pub fn write_control(&mut self, r: usize, v: u32) {
        self.control[r] = if r == 31 {
            let v = v & 0x7FFF_F000;
            if v & F_ERROR != 0 { v | 0x8000_0000 } else { v }
        } else {
            v
        };
    }

    // ---- saturation and flags -------------------------------------------------------------

    fn flag(&mut self, bits: u32) {
        self.control[31] |= bits;
    }

    /// One accumulation step of MAC1-3 (`i` = 0..2): checked against 44 bits and wrapped.
    fn mac44(&mut self, i: usize, v: i64) -> i64 {
        if v >= 1 << 43 {
            self.flag(F_MAC_POS[i]);
        } else if v < -(1 << 43) {
            self.flag(F_MAC_NEG[i]);
        }
        (v << 20) >> 20
    }

    fn mac0(&mut self, v: i64) -> i64 {
        if v > i32::MAX as i64 {
            self.flag(F_MAC0_POS);
        } else if v < i32::MIN as i64 {
            self.flag(F_MAC0_NEG);
        }
        self.data[24] = v as u32;
        v
    }

    /// IR1-3 from `v` (`i` = 0..2), saturated per `lm`. The saturation sees the 32-bit MAC
    /// register value, not the wider sum (gte/test-all).
    fn set_ir(&mut self, i: usize, v: i64, lm: bool) {
        let v = v as i32 as i64;
        let min = if lm { 0 } else { -0x8000 };
        if v < min || v > 0x7FFF {
            self.flag(F_IR[i]);
        }
        self.data[9 + i] = v.clamp(min, 0x7FFF) as i32 as u32;
    }

    fn set_mac(&mut self, i: usize, v: i64) {
        self.data[25 + i] = v as u32;
    }

    fn mac(&self, i: usize) -> i64 {
        self.data[25 + i] as i32 as i64
    }

    fn ir(&self, i: usize) -> i64 {
        self.data[9 + i] as i16 as i64
    }

    fn ir0(&self) -> i64 {
        self.data[8] as i16 as i64
    }

    fn push_sz(&mut self, v: i64) {
        if !(0..=0xFFFF).contains(&v) {
            self.flag(F_SZ);
        }
        self.data[16] = self.data[17];
        self.data[17] = self.data[18];
        self.data[18] = self.data[19];
        self.data[19] = v.clamp(0, 0xFFFF) as u32;
    }

    fn push_color(&mut self, m: [i64; 3]) {
        let mut c = [0u32; 3];
        for i in 0..3 {
            let v = m[i] >> 4;
            if !(0..=0xFF).contains(&v) {
                self.flag(F_COLOR[i]);
            }
            c[i] = v.clamp(0, 0xFF) as u32;
        }
        let code = self.data[6] & 0xFF00_0000;
        self.data[20] = self.data[21];
        self.data[21] = self.data[22];
        self.data[22] = c[0] | c[1] << 8 | c[2] << 16 | code;
    }

    // ---- operands ---------------------------------------------------------------------------

    /// Matrix element (row, col) of a matrix stored from control register `base`.
    fn element(&self, base: usize, row: usize, col: usize) -> i64 {
        let k = row * 3 + col;
        let w = self.control[base + k / 2];
        if k.is_multiple_of(2) { lo(w) } else { hi(w) }
    }

    fn matrix(&self, mx: Mx) -> [[i64; 3]; 3] {
        let base = match mx {
            Mx::Rotation => 0,
            Mx::Light => 8,
            Mx::Color => 16,
            Mx::Garbage => {
                // psx-spx: -R*10h, +R*10h, IR0, RT13 x3, RT22 x3.
                let r = (self.data[6] & 0xFF) as i64 * 0x10;
                let (rt13, rt22) = (self.element(0, 0, 2), self.element(0, 1, 1));
                return [[-r, r, self.ir0()], [rt13; 3], [rt22; 3]];
            }
        };
        let mut m = [[0; 3]; 3];
        for (row, mr) in m.iter_mut().enumerate() {
            for (col, e) in mr.iter_mut().enumerate() {
                *e = self.element(base, row, col);
            }
        }
        m
    }

    fn vector(&self, n: usize) -> [i64; 3] {
        if n == 3 {
            return [self.ir(0), self.ir(1), self.ir(2)];
        }
        [lo(self.data[n * 2]), hi(self.data[n * 2]), lo(self.data[n * 2 + 1])]
    }

    fn translation(&self, base: usize) -> [i64; 3] {
        [0, 1, 2].map(|i| self.control[base + i] as i32 as i64)
    }

    // ---- shared steps -------------------------------------------------------------------------

    /// MAC = (T*1000h + M*V) SAR sh, IR = MAC: the MVMVA step. Returns the unshifted sums.
    fn transform(&mut self, m: [[i64; 3]; 3], v: [i64; 3], t: [i64; 3], sh: u32, lm: bool) -> [i64; 3] {
        let mut sums = [0; 3];
        for i in 0..3 {
            let mut s = self.mac44(i, t[i] << 12);
            for j in 0..3 {
                s = self.mac44(i, s + m[i][j] * v[j]);
            }
            sums[i] = s;
            self.set_mac(i, s >> sh);
            self.set_ir(i, s >> sh, lm);
        }
        sums
    }

    /// MVMVA with the far colour vector: the hardware adds only the last two products, though
    /// the flags follow the first part (psx-spx "MVMVA").
    fn transform_fc(&mut self, m: [[i64; 3]; 3], v: [i64; 3], sh: u32, lm: bool) {
        let fc = self.translation(21);
        for i in 0..3 {
            let first = self.mac44(i, (fc[i] << 12) + m[i][0] * v[0]);
            self.set_ir(i, first >> sh, false);
            let s = self.mac44(i, m[i][1] * v[1]);
            let s = self.mac44(i, s + m[i][2] * v[2]);
            self.set_mac(i, s >> sh);
            self.set_ir(i, s >> sh, lm);
        }
    }

    /// [MAC1,MAC2,MAC3] = [R*IR1,G*IR2,B*IR3] SHL 4 (unshifted, for the next step).
    fn color_times_ir(&mut self, rgb: u32) -> [i64; 3] {
        let mut m = [0; 3];
        for (i, mi) in m.iter_mut().enumerate() {
            let c = ((rgb >> (8 * i)) & 0xFF) as i64;
            *mi = self.mac44(i, (c * self.ir(i)) << 4);
        }
        m
    }

    /// MAC+(FC-MAC)*IR0 on unshifted MAC values.
    fn interpolate(&mut self, m: [i64; 3], sh: u32) -> [i64; 3] {
        let fc = self.translation(21);
        let mut out = [0; 3];
        for i in 0..3 {
            let d = self.mac44(i, (fc[i] << 12) - m[i]);
            self.set_ir(i, d >> sh, false);
            out[i] = self.mac44(i, self.ir(i) * self.ir0() + m[i]);
        }
        out
    }

    /// [MAC] = [MAC] SAR sh, Color FIFO = MAC/16, [IR] = [MAC].
    fn finish_color(&mut self, m: [i64; 3], sh: u32, lm: bool) {
        let mut s = [0; 3];
        for i in 0..3 {
            s[i] = m[i] >> sh;
            self.set_mac(i, s[i]);
        }
        self.push_color([0, 1, 2].map(|i| self.mac(i)));
        for (i, &v) in s.iter().enumerate() {
            self.set_ir(i, v, lm);
        }
    }

    // ---- commands -----------------------------------------------------------------------------

    fn rtp(&mut self, v: usize, sf: bool, lm: bool, last: bool) {
        let sh = if sf { 12 } else { 0 };
        let m = self.matrix(Mx::Rotation);
        let t = self.translation(5);
        let vec = self.vector(v);
        let mut sums = [0; 3];
        for i in 0..3 {
            let mut s = self.mac44(i, t[i] << 12);
            for j in 0..3 {
                s = self.mac44(i, s + m[i][j] * vec[j]);
            }
            sums[i] = s;
            self.set_mac(i, s >> sh);
        }
        self.set_ir(0, sums[0] >> sh, lm);
        self.set_ir(1, sums[1] >> sh, lm);
        // IR3: the flag as if lm=0, from MAC3 SAR 12 when sf=0; the value per lm, unflagged.
        let check = sums[2] >> 12;
        if !(-0x8000..=0x7FFF).contains(&check) {
            self.flag(F_IR[2]);
        }
        let min = if lm { 0 } else { -0x8000 };
        self.data[11] = ((sums[2] >> sh) as i32 as i64).clamp(min, 0x7FFF) as i32 as u32;
        self.push_sz(sums[2] >> 12);
        let (n, over) = divide(self.control[26] as u16, self.data[19] as u16);
        if over {
            self.flag(F_DIV);
        }
        let n = n as i64;
        let ofx = self.control[24] as i32 as i64;
        let ofy = self.control[25] as i32 as i64;
        let x = self.mac0(n * self.ir(0) + ofx) >> 16;
        let y = self.mac0(n * self.ir(1) + ofy) >> 16;
        if !(-0x400..=0x3FF).contains(&x) {
            self.flag(F_SX);
        }
        if !(-0x400..=0x3FF).contains(&y) {
            self.flag(F_SY);
        }
        let (x, y) = (x.clamp(-0x400, 0x3FF), y.clamp(-0x400, 0x3FF));
        self.data[12] = self.data[13];
        self.data[13] = self.data[14];
        self.data[14] = (x as u32 & 0xFFFF) | (y as u32) << 16;
        if last {
            let dqa = self.control[27] as i16 as i64;
            let dqb = self.control[28] as i32 as i64;
            let v = self.mac0(n * dqa + dqb) >> 12;
            if !(0..=0x1000).contains(&v) {
                self.flag(F_IR0);
            }
            self.data[8] = v.clamp(0, 0x1000) as u32;
        }
    }

    /// One normal-colour pass on vector `v`: LLM*V, then BK + LCM*IR; then, per variant, the
    /// colour product (cc), the depth cue (dq), and the FIFO.
    fn nc(&mut self, v: usize, sh: u32, lm: bool, cc: bool, dq: bool) {
        let llm = self.matrix(Mx::Light);
        let vec = self.vector(v);
        self.transform(llm, vec, [0; 3], sh, lm);
        self.color_matrix(sh, lm);
        if cc || dq {
            let rgb = self.data[6];
            let m = self.color_times_ir(rgb);
            let m = if dq { self.interpolate(m, sh) } else { m };
            self.finish_color(m, sh, lm);
        } else {
            self.push_color([0, 1, 2].map(|i| self.mac(i)));
        }
    }

    /// [IR] = [MAC] = (BK*1000h + LCM*IR) SAR sh.
    fn color_matrix(&mut self, sh: u32, lm: bool) {
        let lcm = self.matrix(Mx::Color);
        let ir = self.vector(3);
        let bk = self.translation(13);
        self.transform(lcm, ir, bk, sh, lm);
    }

    /// Depth cueing of colour `rgb`: [R,G,B] SHL 16, interpolated towards FC.
    fn dpc(&mut self, rgb: u32, sh: u32, lm: bool) {
        let mut m = [0; 3];
        for (i, mi) in m.iter_mut().enumerate() {
            *mi = (((rgb >> (8 * i)) & 0xFF) as i64) << 16;
        }
        let m = self.interpolate(m, sh);
        self.finish_color(m, sh, lm);
    }

    /// A GTE command (imm25).
    pub fn command(&mut self, cmd: u32) {
        let sf = cmd & (1 << 19) != 0;
        let sh = if sf { 12 } else { 0 };
        let lm = cmd & (1 << 10) != 0;
        self.control[31] = 0;
        match cmd & 0x3F {
            0x01 => self.rtp(0, sf, lm, true),
            0x30 => {
                self.rtp(0, sf, lm, false);
                self.rtp(1, sf, lm, false);
                self.rtp(2, sf, lm, true);
            }
            0x06 => {
                let s = |r: u32| (lo(r), hi(r));
                let (x0, y0) = s(self.data[12]);
                let (x1, y1) = s(self.data[13]);
                let (x2, y2) = s(self.data[14]);
                self.mac0(x0 * y1 + x1 * y2 + x2 * y0 - x0 * y2 - x1 * y0 - x2 * y1);
            }
            0x0C => {
                let d = [self.element(0, 0, 0), self.element(0, 1, 1), self.element(0, 2, 2)];
                let ir = self.vector(3);
                let r = [ir[2] * d[1] - ir[1] * d[2], ir[0] * d[2] - ir[2] * d[0], ir[1] * d[0] - ir[0] * d[1]];
                for (i, &v) in r.iter().enumerate() {
                    let v = self.mac44(i, v);
                    self.set_mac(i, v >> sh);
                    self.set_ir(i, v >> sh, lm);
                }
            }
            0x10 => {
                let rgb = self.data[6];
                self.dpc(rgb, sh, lm);
            }
            0x2A => {
                for _ in 0..3 {
                    let rgb = self.data[20];
                    self.dpc(rgb, sh, lm);
                }
            }
            0x11 => {
                let mut m = [0; 3];
                for (i, mi) in m.iter_mut().enumerate() {
                    *mi = self.ir(i) << 12;
                }
                let m = self.interpolate(m, sh);
                self.finish_color(m, sh, lm);
            }
            0x29 => {
                let rgb = self.data[6];
                let m = self.color_times_ir(rgb);
                let m = self.interpolate(m, sh);
                self.finish_color(m, sh, lm);
            }
            0x12 => {
                let mx = [Mx::Rotation, Mx::Light, Mx::Color, Mx::Garbage][((cmd >> 17) & 3) as usize];
                let m = self.matrix(mx);
                let v = self.vector(((cmd >> 15) & 3) as usize);
                match (cmd >> 13) & 3 {
                    0 => {
                        let t = self.translation(5);
                        self.transform(m, v, t, sh, lm);
                    }
                    1 => {
                        let t = self.translation(13);
                        self.transform(m, v, t, sh, lm);
                    }
                    2 => self.transform_fc(m, v, sh, lm),
                    _ => {
                        self.transform(m, v, [0; 3], sh, lm);
                    }
                }
            }
            0x13 => self.nc(0, sh, lm, true, true),
            0x16 => {
                for v in 0..3 {
                    self.nc(v, sh, lm, true, true);
                }
            }
            0x1B => self.nc(0, sh, lm, true, false),
            0x3F => {
                for v in 0..3 {
                    self.nc(v, sh, lm, true, false);
                }
            }
            0x1E => self.nc(0, sh, lm, false, false),
            0x20 => {
                for v in 0..3 {
                    self.nc(v, sh, lm, false, false);
                }
            }
            0x1C | 0x14 => {
                self.color_matrix(sh, lm);
                let rgb = self.data[6];
                let m = self.color_times_ir(rgb);
                let m = if cmd & 0x3F == 0x14 { self.interpolate(m, sh) } else { m };
                self.finish_color(m, sh, lm);
            }
            0x28 => {
                for i in 0..3 {
                    let v = self.ir(i) * self.ir(i);
                    self.set_mac(i, v >> sh);
                    self.set_ir(i, v >> sh, lm);
                }
            }
            0x2D | 0x2E => {
                let (zsf, sum) = if cmd & 0x3F == 0x2D {
                    (self.control[29], (17..20).map(|r| self.data[r] as i64 & 0xFFFF).sum::<i64>())
                } else {
                    (self.control[30], (16..20).map(|r| self.data[r] as i64 & 0xFFFF).sum::<i64>())
                };
                let v = self.mac0(zsf as i16 as i64 * sum) >> 12;
                if !(0..=0xFFFF).contains(&v) {
                    self.flag(F_SZ);
                }
                self.data[7] = v.clamp(0, 0xFFFF) as u32;
            }
            0x3D | 0x3E => {
                let ir0 = self.ir0();
                let mut m = [0; 3];
                for (i, mi) in m.iter_mut().enumerate() {
                    let base = if cmd & 0x3F == 0x3E { self.mac(i) << sh } else { 0 };
                    *mi = self.mac44(i, self.ir(i) * ir0 + base);
                }
                self.finish_color(m, sh, lm);
            }
            _ => {}
        }
        if self.control[31] & F_ERROR != 0 {
            self.control[31] |= 0x8000_0000;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unr_table_matches_its_formula() {
        // psx-spx: unr_table[i] = max(0, (40000h/(i+100h)+1)/2 - 101h).
        for (i, &v) in UNR_TABLE.iter().enumerate() {
            let f = ((0x40000 / (i as i32 + 0x100) + 1) / 2 - 0x101).max(0);
            assert_eq!(v as i32, f, "entry {i:#x}");
        }
        let sum: u32 = UNR_TABLE.iter().map(|&v| v as u32).sum();
        let rot = UNR_TABLE.iter().fold(0u8, |a, &v| a.rotate_left(1) ^ v);
        assert_eq!((sum, rot), (0x6262, 0x62), "table checksum");
    }

    #[test]
    fn division() {
        // The overflow rule: H >= SZ3*2 (and SZ3 = 0) saturate with the flag.
        assert_eq!(divide(0x100, 0x80), (0x1FFFF, true));
        assert_eq!(divide(0, 0), (0x1FFFF, true));
        // psx-spx's special cases: 0000h/0001h and 0001h/0001h use d = 20000h.
        assert_eq!(divide(0, 1), (0, false));
        assert_eq!(divide(1, 1), (0x10000, false));
        // FE3Fh/7F20h and F015h/780Bh reach 20000h and saturate without the flag.
        assert_eq!(divide(0xFE3F, 0x7F20), (0x1FFFF, false));
        assert_eq!(divide(0xF015, 0x780B), (0x1FFFF, false));
        // Close to the exact ((H*10000h + SZ3/2) / SZ3) elsewhere.
        for (h, z) in [(0x100u16, 0x200u16), (0x3E8, 0x1000), (0x155, 0x7FFF), (1000, 0x1234)] {
            let exact = ((h as u64 * 0x10000 + z as u64 / 2) / z as u64) as i64;
            let (n, over) = divide(h, z);
            assert!(!over && (n as i64 - exact).abs() <= 1, "{h:#x}/{z:#x}: {n:#x} vs {exact:#x}");
        }
    }

    #[test]
    fn register_rules() {
        let mut g = Gte::default();
        // 16-bit registers sign-expand on read; writes do not saturate (psx-spx's example).
        g.write_data(9, 0x1200_8900);
        assert_eq!(g.read_data(9), 0xFFFF_8900);
        g.write_data(16, 0xFFFF_9000);
        assert_eq!(g.read_data(16), 0x9000, "SZ zero-extends");
        // SXYP pushes the FIFO; reading it mirrors SXY2.
        g.write_data(14, 1);
        g.write_data(13, 2);
        g.write_data(15, 3);
        assert_eq!((g.read_data(12), g.read_data(13), g.read_data(14), g.read_data(15)), (2, 1, 3, 3));
        // IRGB expands to IR1-3; ORGB collapses with saturation (no flags).
        g.write_data(28, 0x7FFF);
        assert_eq!((g.read_data(9), g.read_data(10), g.read_data(11)), (0xF80, 0xF80, 0xF80));
        g.write_data(9, 0x8000);
        g.write_data(10, 0x7FFF);
        g.write_data(11, 0x0100);
        assert_eq!(g.read_data(29), 0x1F << 5 | 2 << 10);
        assert_eq!(g.read_data(28), g.read_data(29));
        // LZCR counts leading zeros, or ones for a negative LZCS: 1..32.
        for (v, n) in [(0u32, 32), (u32::MAX, 32), (1, 31), (0x8000_0000, 1), (0x0000_FFFF, 16), (0xFFF0_0000, 12)] {
            g.write_data(30, v);
            assert_eq!(g.read_data(31), n, "LZCS {v:#x}");
        }
        // H reads sign-expanded (the documented bug); full 32-bit controls do not.
        g.write_control(26, 0x8000);
        assert_eq!(g.read_control(26), 0xFFFF_8000);
        g.write_control(5, 0x1234_8000);
        assert_eq!(g.read_control(5), 0x1234_8000);
        // FLAG: writes masked to 7FFFF000h, bit 31 recomputed.
        g.write_control(31, 0xFFFF_FFFF);
        assert_eq!(g.read_control(31), 0xFFFF_F000);
        g.write_control(31, 0x0000_1000);
        assert_eq!(g.read_control(31), 0x0000_1000, "IR0 alone does not set bit 31");
        g.write_control(31, 0x0004_0000);
        assert_eq!(g.read_control(31), 0x8004_0000);
    }

    #[test]
    fn saturation_and_flags() {
        let mut g = Gte::default();
        // SQR: IR saturates to 7FFFh with the flag, MAC keeps the full value.
        g.write_data(9, 0x4000);
        g.write_data(10, 0xC000); // -4000h
        g.write_data(11, 0x0010);
        g.command(0x0A0_0428); // SQR sf=0
        assert_eq!(g.read_data(25), 0x1000_0000);
        assert_eq!(g.read_data(9), 0x7FFF);
        assert_eq!(g.read_data(11), 0x100);
        assert_eq!(g.read_control(31), 0x8000_0000 | F_IR[0] | F_IR[1]);
        // GPF with lm=1 clamps negatives to 0; sf=1 shifts; colours saturate to FFh.
        g.write_data(8, 0x1000); // IR0 = 1.0
        g.write_data(9, 0xF000); // -1000h
        g.write_data(10, 0x7FFF);
        g.write_data(11, 0x0100);
        g.command(0x198_043D); // GPF sf=1 lm=1
        assert_eq!(g.read_data(9), 0);
        assert_eq!(g.read_data(10), 0x7FFF);
        assert_eq!(g.read_data(22) & 0xFF_FFFF, 0x10 << 16 | 0xFF << 8);
        assert_eq!(g.read_control(31), 0x8000_0000 | F_IR[0] | F_COLOR[0] | F_COLOR[1]);
        // AVSZ3: OTZ saturates to FFFFh with flag 18.
        g.write_control(29, 0x7FFF);
        for r in 17..20 {
            g.write_data(r, 0xFFFF);
        }
        g.command(0x158_002D);
        assert_eq!(g.read_data(7), 0xFFFF);
        assert_eq!(g.read_control(31), 0x8000_0000 | F_SZ | F_MAC0_POS, "MAC0 = 7FFFh*2FFFDh overflows too");
        // MAC0 overflow: NCLIP with extreme coordinates.
        g.write_data(12, 0x8000_7FFF);
        g.write_data(13, 0x7FFF_8000);
        g.write_data(14, 0x7FFF_7FFF);
        g.command(0x140_0006);
        assert_ne!(g.read_control(31) & (F_MAC0_POS | F_MAC0_NEG), 0);
        // RTPS behind the camera: SZ3 = 0, the division saturates (flags 17 and 31).
        let mut g = Gte::default();
        g.write_control(26, 0x100);
        g.write_control(7, (-0x10i32) as u32); // TRZ
        g.command(0x018_0001);
        assert_eq!(g.read_data(19), 0);
        assert_ne!(g.read_control(31) & (F_DIV | F_SZ), 0);
        assert_eq!(g.read_control(31) >> 31, 1);
    }
}
