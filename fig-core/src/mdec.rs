//! The macroblock decoder (psx-spx "Macroblock Decoder (MDEC)"): the command/parameter port at
//! 1F801820h, the status and control port at 1F801824h, the RLE + inverse-quantisation decode,
//! the IDCT through the uploaded scale matrix, YUV to RGB, and the 4/8/15/24-bit outputs.
//!
//! Each block is decoded (its pixels computed) as soon as its last halfword arrives, but the
//! decoder takes time: a macroblock's output appears (status bit 31, DREQ1, DMA1, reads) only
//! `BLOCK_CYCLES` per block after its data is complete and the macroblock before it has been
//! read out. The output holds one macroblock: psx-spx "MDEC I/O Ports" (DREQ1 "gets set when a
//! block is available") and ps1-tests mdec/step-by-step-log, where the input FIFO fills and the
//! decoder stops while decoded data waits unread. A colour macroblock comes out whole once its
//! Y4 block is decoded. Reads by the CPU (1F801820h) see the hardware's 8x8 block order; DMA1
//! reads see the macroblock's rows (psx-spx: "DMA1 ... is doing the re-ordering automatically").

use std::collections::VecDeque;

/// CPU cycles the MDEC takes to decode one 8x8 block (RLE, IQ, IDCT and, for Y blocks, the
/// colour conversion). psx-spx "DMA Transfer Rates": "MDEC decompression time is still
/// unknown". It is not zero: movie players start DMA1 for the next slice into the RAM buffer
/// that DMA2 is still uploading to VRAM (FF7: one slice buffer, the next DMA1 ~1,000 cycles after
/// a DMA2 of 2,688 words), so the decode must be slower than the GPU's upload, or the next slice
/// overwrites the buffer mid-upload and the movie tears (COMPAT "MDEC timing"). Bounds: FF7
/// tears at 25 and is clean from 50 (every compat hash the same from 50 to 600); a 320x240
/// movie at 30 fps needs 9,000 macroblocks a second, at most 3,760 cycles a macroblock (626 a
/// block). 256 is inside both, a colour macroblock in 1,536 cycles: an estimate until the
/// hardware is measured.
pub const BLOCK_CYCLES: u64 = 256;

/// The MDEC gate's floors (fig-test/tests/mdec.rs), the first non-exact gate (ruled
/// 2026-10-07): the decode is measured against the hardware results and must not
/// fall below these. **Raise them whenever the decode improves; never lower them without a
/// documented reason.**
pub mod gate {
    /// mdec/8bit: decoded bytes (of 64) equal to the hardware's; every other byte within 1.
    pub const BIT8_EXACT_BYTES: usize = 54;
    /// mdec/8bit: VRAM pixels allowed to differ (each by one 5-bit step at most).
    pub const BIT8_VRAM_DIFFERING: usize = 2;
    /// mdec/frame 15-bit: pixels exact, in basis points (1/100 %), the DMA build over the
    /// whole 320x240 and the PIO build over x < 304; every other pixel within one step in each
    /// channel.
    pub const FRAME15_DMA_EXACT_BP: u32 = 8795;
    pub const FRAME15_PIO_EXACT_BP: u32 = 8786;
    /// mdec/frame 24-bit: shares of bytes in basis points (exact; within 1; within 3) and the
    /// worst byte difference.
    pub const FRAME24_EXACT_BP: u32 = 6896;
    pub const FRAME24_WITHIN1_BP: u32 = 9506;
    pub const FRAME24_WITHIN3_BP: u32 = 9999;
    pub const FRAME24_WORST: i32 = 7;
}

/// psx-spx "zigzag": the zig-zag index of each raster position.
const ZIGZAG: [u8; 64] = [
    0, 1, 5, 6, 14, 15, 27, 28, //
    2, 4, 7, 13, 16, 26, 29, 42, //
    3, 8, 12, 17, 25, 30, 41, 43, //
    9, 11, 18, 24, 31, 40, 44, 53, //
    10, 19, 23, 32, 39, 45, 52, 54, //
    20, 22, 33, 38, 46, 51, 55, 60, //
    21, 34, 37, 47, 50, 56, 59, 61, //
    35, 36, 48, 49, 57, 58, 62, 63,
];

/// psx-spx "zagzig": the raster position of each zig-zag index.
const ZAGZIG: [u8; 64] = {
    let mut t = [0u8; 64];
    let mut i = 0;
    while i < 64 {
        t[ZIGZAG[i] as usize] = i as u8;
        i += 1;
    }
    t
};

/// Output depth (command bits 28-27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum Depth {
    Bit4,
    Bit8,
    Bit24,
    Bit15,
}

impl Depth {
    fn from(cmd: u32) -> Depth {
        match (cmd >> 27) & 3 {
            0 => Depth::Bit4,
            1 => Depth::Bit8,
            2 => Depth::Bit24,
            _ => Depth::Bit15,
        }
    }

    fn colour(self) -> bool {
        matches!(self, Depth::Bit24 | Depth::Bit15)
    }
}

/// A decoded macroblock waiting in the output (see `Mdec::ready`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
struct Macroblock {
    /// When its last block's data arrived.
    at: u64,
    words: usize,
    blocks: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum Command {
    /// Nothing in progress (or MDEC(0) / MDEC(4-7), which take no parameters).
    Idle,
    Decode,
    QuantTables {
        colour: bool,
    },
    ScaleTable,
}

#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Mdec {
    /// The command word's bits 28-25, reflected into status bits 26-23.
    flags: u32,
    depth: Depth,
    signed: bool,
    bit15: bool,
    command: Command,
    /// Status bits 15-0: parameter words still expected, minus 1 (FFFFh: none).
    remaining: u16,
    /// Parameters of a table command, as they arrive.
    params: Vec<u32>,
    dreq_in: bool,
    dreq_out: bool,
    iq_y: Vec<u8>,
    iq_uv: Vec<u8>,
    /// MDEC(3)'s matrix, as signed 16-bit values (the hardware uses their upper 13 bits).
    scale: Vec<i16>,
    /// Compressed halfwords not yet decoded.
    input: VecDeque<u16>,
    /// The macroblock in progress: Cr, Cb, then the pixels made so far (raster order, 16x16).
    cr: Vec<i16>,
    cb: Vec<i16>,
    /// The block decoding next: 0-3 Y1-Y4, 4 Cr (or monochrome Y), 5 Cb.
    block: u8,
    /// The macroblock's pixels as R, G, B in 1/1024ths (the fraction kept for the output's
    /// rounding), after the 9-bit clip and the 8-bit saturation.
    rgb: Vec<[i32; 3]>,
    /// Decoded output, in macroblock raster order, a macroblock at a time (including macroblocks
    /// still being decoded: see `ready`).
    out: VecDeque<u32>,
    /// Words already read from the front macroblock of `out` (for the CPU's block order).
    out_pos: usize,
    /// Each macroblock in `out`, in order: when its data was complete, its size in words and
    /// its blocks (for the decode time).
    ready: VecDeque<Macroblock>,
    /// When the decoder last handed over a macroblock (its output was read out): the next one
    /// decodes from then, as the output holds a single macroblock.
    freed: u64,
    /// The time of the latest write or read (`System` passes it with each access).
    now: u64,
}

impl Default for Mdec {
    fn default() -> Mdec {
        Mdec::new()
    }
}

fn signed10(v: u16) -> i32 {
    ((v as i32) << 22) >> 22
}

impl Mdec {
    pub fn new() -> Mdec {
        Mdec {
            flags: 0,
            depth: Depth::Bit4,
            signed: false,
            bit15: false,
            command: Command::Idle,
            remaining: 0,
            params: Vec::new(),
            dreq_in: false,
            dreq_out: false,
            iq_y: vec![0; 64],
            iq_uv: vec![0; 64],
            scale: vec![0; 64],
            input: VecDeque::new(),
            cr: vec![0; 64],
            cb: vec![0; 64],
            block: 4,
            rgb: vec![[0; 3]; 256],
            out: VecDeque::new(),
            out_pos: 0,
            ready: VecDeque::new(),
            freed: 0,
            now: 0,
        }
    }

    /// Sets the time for the accesses that follow (CPU cycles since power-on).
    pub fn at(&mut self, now: u64) -> &mut Mdec {
        self.now = now;
        self
    }

    /// Whether the front macroblock of the output is decoded and readable.
    fn available(&self) -> bool {
        self.front_ready().is_some_and(|t| t <= self.now)
    }

    /// When the front macroblock is decoded: its blocks take `BLOCK_CYCLES` each, from when its
    /// data is complete or the macroblock before it has been read out, whichever is later.
    fn front_ready(&self) -> Option<u64> {
        let m = self.ready.front()?;
        Some(m.at.max(self.freed) + m.blocks as u64 * BLOCK_CYCLES)
    }

    /// When DREQ1 is next raised for output that is decoded or decoding (now, if it is up
    /// already): None while data-out requests are off or no output is coming.
    pub fn next_dreq1(&self) -> Option<u64> {
        let t = self.front_ready()?;
        self.dreq_out.then_some(t.max(self.now))
    }

    fn receiving(&self) -> bool {
        self.command != Command::Idle
    }

    /// 1F801824h read.
    pub fn status(&self) -> u32 {
        // Busy while a command takes parameters, a block decodes or output waits.
        let mut s = (!self.available() as u32) << 31;
        s |= ((self.receiving() || !self.out.is_empty()) as u32) << 29;
        s |= (self.dreq_in && self.receiving()) as u32 * (1 << 28);
        s |= (self.dreq_out && self.available()) as u32 * (1 << 27);
        s |= self.flags << 23;
        s |= (self.current_block() as u32) << 16;
        s | self.remaining as u32
    }

    /// Status bits 18-16: the block being read out while there is output, else the block
    /// being decoded.
    fn current_block(&self) -> u8 {
        if let (true, Some(m)) = (self.available() && self.depth.colour(), self.ready.front()) {
            (self.out_pos * 4 / m.words.max(1)) as u8
        } else if self.depth.colour() {
            self.block
        } else {
            4
        }
    }

    /// 1F801824h write.
    pub fn control(&mut self, v: u32) {
        if v & (1 << 31) != 0 {
            // Abort; the tables stay (psx-spx: "the Reset bit does NOT clear the scale matrix
            // nor the quant tables").
            self.command = Command::Idle;
            self.remaining = 0;
            self.flags = 0;
            self.depth = Depth::Bit4;
            self.signed = false;
            self.bit15 = false;
            self.params.clear();
            self.input.clear();
            self.out.clear();
            self.out_pos = 0;
            self.ready.clear();
            self.freed = self.now;
            self.block = 4;
        }
        self.dreq_in = v & (1 << 30) != 0;
        self.dreq_out = v & (1 << 29) != 0;
    }

    /// Data-in request: a command is waiting for parameters (and DMA0 is enabled).
    pub fn dreq0(&self) -> bool {
        self.dreq_in && self.receiving()
    }

    /// Data-out request: output is waiting (and DMA1 is enabled).
    pub fn dreq1(&self) -> bool {
        self.dreq_out && self.available()
    }

    /// 1F801820h write (and DMA0): a command word, or the next parameter.
    pub fn write(&mut self, v: u32) {
        if !self.receiving() {
            self.start(v);
            return;
        }
        self.remaining = self.remaining.wrapping_sub(1);
        let last = self.remaining == 0xFFFF;
        match self.command {
            Command::Decode => {
                self.input.push_back(v as u16);
                self.input.push_back((v >> 16) as u16);
                self.decode();
            }
            Command::QuantTables { colour } => {
                self.params.push(v);
                if last {
                    for (i, b) in self.params.iter().flat_map(|w| w.to_le_bytes()).enumerate() {
                        match i {
                            0..=63 => self.iq_y[i] = b,
                            64..=127 if colour => self.iq_uv[i - 64] = b,
                            _ => {}
                        }
                    }
                }
            }
            Command::ScaleTable => {
                self.params.push(v);
                if last {
                    for (i, w) in self.params.iter().enumerate() {
                        self.scale[2 * i] = *w as i16;
                        self.scale[2 * i + 1] = (*w >> 16) as i16;
                    }
                }
            }
            Command::Idle => unreachable!(),
        }
        if last {
            self.command = Command::Idle;
            self.params.clear();
            self.input.clear();
        }
    }

    fn start(&mut self, v: u32) {
        self.flags = (v >> 25) & 0xF;
        let words = match v >> 29 {
            1 => {
                self.depth = Depth::from(v);
                self.signed = v & (1 << 26) != 0;
                self.bit15 = v & (1 << 25) != 0;
                self.command = Command::Decode;
                self.block = if self.depth.colour() { 4 } else { 0 };
                self.input.clear();
                v & 0xFFFF
            }
            2 => {
                let colour = v & 1 != 0;
                self.command = Command::QuantTables { colour };
                if colour { 32 } else { 16 }
            }
            3 => {
                self.command = Command::ScaleTable;
                32
            }
            _ => {
                // MDEC(0) and (4-7): bits 0-15 are reflected without the minus 1, nothing
                // expected (psx-spx "MDEC(0)").
                self.command = Command::Idle;
                self.remaining = v as u16;
                return;
            }
        };
        if words == 0 {
            self.command = Command::Idle;
        }
        self.remaining = (words as u16).wrapping_sub(1);
    }

    // ---- decoding --------------------------------------------------------------------------

    /// Decodes every block whose data has fully arrived. Allocation-free (M8): blocks, the IDCT's
    /// passes and the output bytes live on the stack.
    fn decode(&mut self) {
        loop {
            let colour = self.depth.colour();
            let iq = if colour && self.block >= 4 { &self.iq_uv } else { &self.iq_y };
            let qt: [u8; 64] = iq[..64].try_into().unwrap();
            let Some(mut blk) = self.rl_decode(&qt) else { return };
            self.idct(&mut blk);
            if !colour {
                self.emit_mono(&blk);
                continue;
            }
            match self.block {
                4 => {
                    self.cr.copy_from_slice(&blk);
                    self.block = 5;
                }
                5 => {
                    self.cb.copy_from_slice(&blk);
                    self.block = 0;
                }
                b => {
                    self.yuv_to_rgb(&blk, (b as usize & 1) * 8, (b as usize >> 1) * 8);
                    if b == 3 {
                        self.emit_colour();
                        self.block = 4;
                    } else {
                        self.block = b + 1;
                    }
                }
            }
        }
    }

    /// psx-spx "rl_decode_block": one block from the input, or None (and nothing consumed)
    /// until its end code has arrived. The block comes back in raster order.
    fn rl_decode(&mut self, qt: &[u8]) -> Option<[i16; 64]> {
        // Find the block's extent first, so a partial block waits for more data.
        let mut i = 0;
        while self.input.get(i) == Some(&0xFE00) {
            i += 1;
        }
        let start = i;
        let first = *self.input.get(i)?;
        i += 1;
        // A block ends at its end code, or once blk[63] is written ("EOB isn't required if the
        // block was already fully defined").
        let mut k = 0usize;
        while k < 63 {
            let n = *self.input.get(i)?;
            i += 1;
            k += ((n >> 10) & 0x3F) as usize + 1;
        }
        let mut blk = [0i16; 64];
        let q_scale = ((first >> 10) & 0x3F) as i32;
        let mut val = if q_scale == 0 { signed10(first) * 2 } else { signed10(first) * qt[0] as i32 };
        let mut k = 0usize;
        let mut j = start + 1;
        loop {
            let v = val.clamp(-0x400, 0x3FF) as i16;
            if q_scale > 0 {
                blk[ZAGZIG[k] as usize] = v;
            } else {
                blk[k] = v;
            }
            if k == 63 || j == i {
                break;
            }
            let n = self.input[j];
            j += 1;
            k += ((n >> 10) & 0x3F) as usize + 1;
            if k > 63 {
                break;
            }
            val = if q_scale == 0 { signed10(n) * 2 } else { (signed10(n) * qt[k] as i32 * q_scale + 4) >> 3 };
        }
        self.input.drain(..i);
        Some(blk)
    }

    /// psx-spx "real_idct_core": two passes of dst = src x scale, through the matrix's upper
    /// 13 bits. psx-spx's rounding ("(sum+0fffh)/2000h ... or so?") is open; the shifts here
    /// (the first pass truncated to 2 extra fractional bits, the second rounded) are the best of
    /// a search against ps1-tests mdec/8bit's hardware bytes: 54 of 64 exact, the rest within 1
    /// (CLEAN-ROOM "observed rules"; COMPAT).
    fn idct(&self, blk: &mut [i16]) {
        let mut src = [0i32; 64];
        for (s, &v) in src.iter_mut().zip(blk.iter()) {
            *s = v as i32;
        }
        let mut dst = [0i32; 64];
        for (shift, round) in [(11, 0), (15, 0x4000)] {
            for x in 0..8 {
                for y in 0..8 {
                    let mut sum: i64 = 0;
                    for z in 0..8 {
                        sum += src[y + z * 8] as i64 * (self.scale[x + z * 8] >> 3) as i64;
                    }
                    dst[x + y * 8] = ((sum + round) >> shift) as i32;
                }
            }
            std::mem::swap(&mut src, &mut dst);
        }
        for (b, v) in blk.iter_mut().zip(&src) {
            *b = (*v).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    }

    /// psx-spx "yuv_to_rgb": one Y block and its quarter of Cr/Cb into the macroblock.
    fn yuv_to_rgb(&mut self, y: &[i16], xx: usize, yy: usize) {
        for py in 0..8 {
            for px in 0..8 {
                let c = (px + xx) / 2 + (py + yy) / 2 * 8;
                let (r, b) = (self.cr[c] as i32, self.cb[c] as i32);
                let g = -352 * b - 731 * r;
                let r = 1436 * r;
                let b = 1815 * b;
                let l = (y[px + py * 8] as i32) << 10;
                // "clip to signed 9bit" on the integer part, then saturate to signed 8 bits.
                let clip = |v: i32| {
                    let int = (((v >> 10) & 0x1FF) << 23) >> 23;
                    (int << 10 | (v & 0x3FF)).clamp(-128 << 10, 127 << 10)
                };
                self.rgb[(px + xx) + (py + yy) * 16] = [clip(l + r), clip(l + g), clip(l + b)];
            }
        }
    }

    fn unsign(&self, v: i16) -> u8 {
        if self.signed { v as u8 } else { (v as u8) ^ 0x80 }
    }

    fn emit_colour(&mut self) {
        let mut bytes = [0u8; 768];
        let mut n = 0;
        // Each output depth rounds once from the kept fraction (ps1-tests mdec/frame against
        // the hardware dumps: truncating either depth leaves it biased low).
        let offset = if self.signed { 0 } else { 128 << 10 };
        for p in 0..256 {
            let px = self.rgb[p].map(|c| c + offset);
            if self.depth == Depth::Bit24 {
                bytes[n..n + 3].copy_from_slice(&px.map(|c| ((c + 512) >> 10).clamp(-128, 255) as u8));
                n += 3;
            } else {
                let five = |c: i32| ((c + (4 << 10)) >> 13).clamp(-16, 31) as u16 & 0x1F;
                let h = five(px[0]) | five(px[1]) << 5 | five(px[2]) << 10 | (self.bit15 as u16) << 15;
                bytes[n..n + 2].copy_from_slice(&h.to_le_bytes());
                n += 2;
            }
        }
        self.push_words(&bytes[..n]);
    }

    /// psx-spx "y_to_mono".
    fn emit_mono(&mut self, y: &[i16]) {
        let mut vals = [0u8; 64];
        for (o, &v) in vals.iter_mut().zip(y) {
            *o = self.unsign((((v as i32 & 0x1FF) << 23) >> 23).clamp(-128, 127) as i16);
        }
        if self.depth == Depth::Bit8 {
            self.push_words(&vals);
        } else {
            // Two pixels a byte, the left one in the low nibble; each the 8-bit value rounded to
            // 4 bits and saturated (ps1-tests mdec/4bit against mdec/8bit, same block: C9h
            // comes out as Dh, FCh as Fh).
            let n = |v: u8| ((v as u16 + 8) >> 4).min(15) as u8;
            let mut bytes = [0u8; 32];
            for (b, p) in bytes.iter_mut().zip(vals.chunks(2)) {
                *b = n(p[0]) | n(p[1]) << 4;
            }
            self.push_words(&bytes);
        }
    }

    /// Queues a finished macroblock, readable once its last block's decode time has passed.
    fn push_words(&mut self, bytes: &[u8]) {
        if self.out.is_empty() {
            self.out_pos = 0;
        }
        let blocks = if self.depth.colour() { 6 } else { 1 };
        self.ready.push_back(Macroblock { at: self.now, words: bytes.len() / 4, blocks });
        self.out.extend(bytes.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())));
    }

    // ---- output ----------------------------------------------------------------------------

    /// Takes the next output word in macroblock raster order (DMA1), or garbage (0) if no
    /// decoded output is ready.
    pub fn read_dma(&mut self) -> u32 {
        self.take(|i, _| i)
    }

    /// 1F801820h read: the next output word in 8x8 block order (psx-spx: "the data is always
    /// output as a 8x8 pixel bitmap").
    pub fn read(&mut self) -> u32 {
        let depth = self.depth;
        self.take(move |i, _| match depth {
            // 4 words a block row (8 pixels), 8 a macroblock row.
            Depth::Bit15 => {
                let (b, r, c) = (i / 32, (i % 32) / 4, i % 4);
                ((b / 2) * 8 + r) * 8 + (b % 2) * 4 + c
            }
            // 6 words a block row, 12 a macroblock row.
            Depth::Bit24 => {
                let (b, r, c) = (i / 48, (i % 48) / 6, i % 6);
                ((b / 2) * 8 + r) * 12 + (b % 2) * 6 + c
            }
            _ => i,
        })
    }

    /// Reads word `map(pos)` of the front macroblock; when the macroblock is used up, drops it.
    fn take(&mut self, map: impl Fn(usize, usize) -> usize) -> u32 {
        if !self.available() {
            return 0;
        }
        let n = self.ready[0].words.min(self.out.len());
        let w = self.out[map(self.out_pos, n).min(n - 1)];
        self.out_pos += 1;
        if self.out_pos >= n {
            self.out.drain(..n);
            self.ready.pop_front();
            self.freed = self.now;
            self.out_pos = 0;
        }
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// psx-spx "set_scale_table": the standard matrix.
    const SCALE: [u16; 64] = [
        0x5A82, 0x5A82, 0x5A82, 0x5A82, 0x5A82, 0x5A82, 0x5A82, 0x5A82, //
        0x7D8A, 0x6A6D, 0x471C, 0x18F8, 0xE707, 0xB8E3, 0x9592, 0x8275, //
        0x7641, 0x30FB, 0xCF04, 0x89BE, 0x89BE, 0xCF04, 0x30FB, 0x7641, //
        0x6A6D, 0xE707, 0x8275, 0xB8E3, 0x471C, 0x7D8A, 0x18F8, 0x9592, //
        0x5A82, 0xA57D, 0xA57D, 0x5A82, 0x5A82, 0xA57D, 0xA57D, 0x5A82, //
        0x471C, 0x8275, 0x18F8, 0x6A6D, 0x9592, 0xE707, 0x7D8A, 0xB8E3, //
        0x30FB, 0x89BE, 0x7641, 0xCF04, 0xCF04, 0x7641, 0x89BE, 0x30FB, //
        0x18F8, 0xB8E3, 0x6A6D, 0x8275, 0x7D8A, 0x9592, 0x471C, 0xE707,
    ];

    fn ready() -> Mdec {
        let mut m = Mdec::new();
        m.write(3 << 29);
        for i in 0..32 {
            m.write(SCALE[2 * i] as u32 | (SCALE[2 * i + 1] as u32) << 16);
        }
        m.write(2 << 29 | 1);
        for _ in 0..32 {
            m.write(0x0101_0101);
        }
        m
    }

    #[test]
    fn tables_status_and_reset() {
        let mut m = Mdec::new();
        m.control(1 << 31);
        assert_eq!(m.status(), 0x8004_0000, "psx-spx reset value");
        m.write(3 << 29);
        assert_eq!(m.status() & 0x2000_FFFF, 0x2000_001F, "busy, 32 words to come");
        for i in 0..32 {
            m.write(SCALE[2 * i] as u32 | (SCALE[2 * i + 1] as u32) << 16);
        }
        assert_eq!(m.status() & 0x2000_FFFF, 0x0000_FFFF, "done");
        assert_eq!(m.scale[8], 0x7D8A_u16 as i16);
        m.write(0x0000_1234);
        assert_eq!(m.status() & 0xFFFF, 0x1234, "MDEC(0) reflects bits 0-15 without the minus 1");
    }

    #[test]
    fn a_flat_block_decodes_to_its_dc() {
        let mut m = ready();
        m.control(3 << 29);
        // One 8x8 monochrome block, 8-bit unsigned: DC only (q 1), then the end code.
        m.write(1 << 29 | 1 << 27 | 1);
        m.write(0xFE00 << 16 | (1 << 10 | 0x010));
        assert!(!m.dreq1(), "still decoding");
        m.at(BLOCK_CYCLES);
        assert!(m.dreq1());
        let words: Vec<u32> = (0..16).map(|_| m.read_dma()).collect();
        let first = words[0] as u8;
        assert!(words.iter().all(|w| w.to_le_bytes().iter().all(|&b| b == first)), "{words:08x?}");
        assert_eq!(first, 0x80 + 2, "DC 16 x qt 1: a flat block 16/8 above mid-grey");
        assert!(m.out.is_empty());
    }

    /// The decode takes BLOCK_CYCLES a block, and the output holds one macroblock: the next one
    /// decodes only once the one before it has been read out (step-by-step-log: the decoder
    /// stops while decoded data waits).
    #[test]
    fn output_waits_for_the_decode_and_for_the_reader() {
        let mut m = ready();
        m.control(3 << 29);
        // Two colour macroblocks, 15-bit, every block DC only: 12 blocks of 2 halfwords.
        m.write(1 << 29 | 3 << 27 | 12);
        for _ in 0..12 {
            m.write(0xFE00 << 16 | (1 << 10 | 0x010));
        }
        assert_eq!(m.status() >> 31, 1, "nothing readable at once");
        assert_eq!(m.next_dreq1(), Some(6 * BLOCK_CYCLES));
        m.at(6 * BLOCK_CYCLES - 1);
        assert!(!m.dreq1());
        m.at(6 * BLOCK_CYCLES);
        assert!(m.dreq1());
        assert_eq!(m.status() >> 31, 0);
        // Long after: the second macroblock has not started, as the first is still unread.
        m.at(100 * BLOCK_CYCLES);
        for _ in 0..128 {
            m.read_dma();
        }
        assert!(!m.dreq1(), "the second macroblock decodes from the read-out on");
        assert_eq!(m.next_dreq1(), Some(106 * BLOCK_CYCLES));
        m.at(106 * BLOCK_CYCLES);
        assert!(m.dreq1());
        assert_eq!(m.status() & (1 << 29), 1 << 29, "busy while output waits");
    }
}
