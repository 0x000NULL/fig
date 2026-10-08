//! The GPU (psx-spx "GPU"): 1 MB of VRAM (1024x512 16-bit pixels), GP0 commands, GP1 display
//! control, GPUSTAT, GPUREAD and the displayed picture.
//!
//! Every GP0 command is parsed with its exact word count (polylines until their terminator), so
//! the stream stays in step, and executes as soon as its last word arrives (so the FIFO always
//! reads empty): environment commands, the quick fill, the three VRAM transfers, and polygons,
//! lines and rectangles through the rasteriser (`raster.rs`).

mod raster;

pub const VRAM_W: usize = 1024;
pub const VRAM_H: usize = 512;

/// What the GP0 port is receiving.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum Gp0State {
    #[default]
    Command,
    /// Collecting `need` words of the command in `cmd`.
    Params { need: usize },
    /// A polyline: vertices until a terminator word.
    Polyline { gouraud: bool },
    /// CPU-to-VRAM data: halfwords left.
    Upload { left: u32 },
}

#[derive(Clone)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Gpu {
    pub vram: Vec<u16>,
    state: Gp0State,
    cmd: Vec<u32>,
    // CPU<->VRAM transfer rectangle and cursor.
    xfer_x: u16,
    xfer_y: u16,
    xfer_w: u16,
    xfer_h: u16,
    xfer_i: u32,
    /// VRAM-to-CPU halfwords left to read.
    read_left: u32,
    /// GPUREAD's latch.
    pub read_latch: u32,
    // GP0(E1h..E6h)
    pub texpage: u32,
    pub tex_window: u32,
    pub area_x1: u16,
    pub area_y1: u16,
    pub area_x2: u16,
    pub area_y2: u16,
    pub offset_x: i16,
    pub offset_y: i16,
    pub mask_set: bool,
    pub mask_check: bool,
    /// GP0(1Fh) / GP1(02h).
    pub irq: bool,
    /// The CLUT cache: entries, the VRAM position they came from, and how many were loaded.
    clut_cache: Vec<u16>,
    clut_cached: Option<(i32, i32)>,
    clut_loaded: usize,
    // GP1
    pub display_off: bool,
    pub dma_dir: u32,
    pub display_x: u16,
    pub display_y: u16,
    pub range_x1: u16,
    pub range_x2: u16,
    pub range_y1: u16,
    pub range_y2: u16,
    /// GP1(08h) bits 0-7.
    pub mode: u32,
    /// GP1(09h) bit 0: Y addressing past 511 allowed; without it GP0(E1h) bit 11 (TBY2, GPUSTAT
    /// bit 15) is written as 0. Not touched by GP1(00h).
    pub vram_2mb: bool,
    /// GPUSTAT bit 31 (and bit 13 in interlace), from the video timing.
    pub odd_line: bool,
    pub field: bool,
    /// Drawing time owed since the system last took it, in thousandths of a CPU cycle.
    pub draw_cost: u64,
}

/// Drawing time per pixel in thousandths of a CPU cycle, fitted to ps1-tests gpu/bandwidth on
/// hardware (320x240 primitives, 400 each): flat 0.535 (Rectangle 0.533, Polygon quad 0.541),
/// semi-transparent 0.81 (0.80, 0.816), textured 1.06 (a 4-bit sprite, semi-transparent or
/// not), and 2.80 for a 15-bit texture (the scaled quad). 8-bit textures are unmeasured and
/// cost as 4-bit. psx-spx: "GPU polygon rendering time is unknown".
pub(crate) fn draw_cost(textured: bool, depth: u32, semi: bool) -> u64 {
    match (textured, depth, semi) {
        (true, 2, _) => 2800,
        (true, _, _) => 1060,
        (false, _, true) => 810,
        (false, _, false) => 535,
    }
}

/// Fill (GP0(02h)) and VRAM-to-VRAM copy (GP0(80h)) time per pixel, the same units: 0.085 and
/// 1.34 (gpu/bandwidth's FillScreen and vramToVram).
const FILL_COST: u64 = 85;
const COPY_COST: u64 = 1340;

impl Default for Gpu {
    fn default() -> Gpu {
        let mut g = Gpu {
            vram: vec![0; VRAM_W * VRAM_H],
            state: Gp0State::Command,
            cmd: Vec::with_capacity(16),
            xfer_x: 0,
            xfer_y: 0,
            xfer_w: 0,
            xfer_h: 0,
            xfer_i: 0,
            read_left: 0,
            read_latch: 0,
            texpage: 0,
            tex_window: 0,
            area_x1: 0,
            area_y1: 0,
            area_x2: 0,
            area_y2: 0,
            offset_x: 0,
            offset_y: 0,
            mask_set: false,
            mask_check: false,
            irq: false,
            clut_cache: vec![0; 256],
            clut_cached: None,
            clut_loaded: 0,
            display_off: true,
            dma_dir: 0,
            display_x: 0,
            display_y: 0,
            range_x1: 0x200,
            range_x2: 0x200 + 256 * 10,
            range_y1: 0x10,
            range_y2: 0x10 + 240,
            mode: 0,
            vram_2mb: false,
            odd_line: false,
            draw_cost: 0,
            field: false,
        };
        g.gp1(0);
        g
    }
}

/// A 15-bit PlayStation colour (R in bits 0-4) as 8-bit RGB, each channel scaled by v*255/31.
#[inline]
pub fn rgb15(p: u16) -> [u8; 3] {
    let c = |v: u16| ((v as u32 & 31) * 255 / 31) as u8;
    [c(p), c(p >> 5), c(p >> 10)]
}

/// Words a GP0 command takes, its first included; `None` for polylines (until the terminator).
fn gp0_words(c: u32) -> Option<usize> {
    let op = c >> 24;
    Some(match op >> 5 {
        0 => match op {
            0x02 => 3,
            _ => 1,
        },
        1 => {
            let verts = if op & 0x08 != 0 { 4 } else { 3 };
            let per_vertex = 1 + (op & 0x04 != 0) as usize;
            let colours = if op & 0x10 != 0 { verts - 1 } else { 0 };
            1 + verts * per_vertex + colours
        }
        2 => {
            if op & 0x08 != 0 {
                return None;
            }
            if op & 0x10 != 0 { 4 } else { 3 }
        }
        3 => 2 + (op & 0x04 != 0) as usize + (op & 0x18 == 0) as usize,
        4 => 4,
        5 | 6 => 3,
        _ => 1,
    })
}

impl Gpu {
    // ---- display ---------------------------------------------------------------------------

    /// Horizontal resolution in pixels (GP1(08h) bits 0-1 and 6).
    pub fn hres(&self) -> u32 {
        if self.mode & 0x40 != 0 { 368 } else { [256, 320, 512, 640][(self.mode & 3) as usize] }
    }

    /// Video clocks per dot for the current resolution.
    pub fn dot_div(&self) -> u32 {
        if self.mode & 0x40 != 0 { 7 } else { [10, 8, 5, 4][(self.mode & 3) as usize] }
    }

    pub fn interlaced_480(&self) -> bool {
        self.mode & 0x24 == 0x24
    }

    pub fn is_24bit(&self) -> bool {
        self.mode & 0x10 != 0
    }

    pub fn pal(&self) -> bool {
        self.mode & 0x08 != 0
    }

    /// The displayed picture's size: the resolution's width, and the display range's lines
    /// (doubled in 480-line interlace), clamped to 1..=VRAM height.
    pub fn display_size(&self) -> (u32, u32) {
        let lines = self.range_y2.saturating_sub(self.range_y1) as u32;
        let h = if self.interlaced_480() { lines * 2 } else { lines };
        (self.hres(), h.clamp(1, VRAM_H as u32))
    }

    /// The displayed picture as packed RGBA8 rows (black while the display is off).
    pub fn display_rgba(&self, out: &mut Vec<u8>) {
        let (w, h) = self.display_size();
        out.clear();
        out.reserve((w * h * 4) as usize);
        for y in 0..h as usize {
            let row = (self.display_y as usize + y) % VRAM_H * VRAM_W;
            for x in 0..w as usize {
                if self.display_off {
                    out.extend_from_slice(&[0, 0, 0, 255]);
                    continue;
                }
                let [r, g, b] = if self.is_24bit() {
                    // Three bytes per pixel, from the display start's halfword address.
                    let byte = self.display_x as usize * 2 + x * 3;
                    let px = |i: usize| {
                        let hw = self.vram[row + (i / 2) % VRAM_W];
                        if i.is_multiple_of(2) { hw as u8 } else { (hw >> 8) as u8 }
                    };
                    [px(byte), px(byte + 1), px(byte + 2)]
                } else {
                    rgb15(self.vram[row + (self.display_x as usize + x) % VRAM_W])
                };
                out.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }

    // ---- status ----------------------------------------------------------------------------

    pub fn status(&self) -> u32 {
        let receiving = !matches!(self.state, Gp0State::Command);
        let read_ready = self.read_left > 0;
        let mut s = self.texpage & 0x7FF; // TBX TBY ABR TPF DTD DFE
        s |= (self.texpage & 0x800) << 4; // TBY2 -> bit 15
        s |= (self.mask_set as u32) << 11 | (self.mask_check as u32) << 12;
        // Bit 13: the interlace field, or always 1 when not interlaced.
        s |= ((self.mode & 0x20 == 0 || self.field) as u32) << 13;
        s |= (self.mode & 0x80) << 7; // REV -> 14
        s |= (self.mode & 0x40) << 10; // HDS2 -> 16
        s |= (self.mode & 0x3F) << 17; // HDS, VDS, NPB, LBS, IRS -> 17..22
        s |= (self.display_off as u32) << 23;
        s |= (self.irq as u32) << 24;
        let ready_cmd = !receiving;
        // WFEP: commands run as they complete, so the FIFO is always empty.
        let fifo_empty = true;
        // psx-spx "GPU Status Register": 25 follows the DMA direction (1 FIFO not full, 2 WFEP,
        // 3 RFFL).
        let dreq = match self.dma_dir {
            0 => false,
            1 => true,
            2 => fifo_empty,
            _ => read_ready,
        };
        s |= (dreq as u32) << 25;
        s |= (ready_cmd as u32) << 26;
        s |= (read_ready as u32) << 27;
        s |= (fifo_empty as u32) << 28;
        s |= self.dma_dir << 29;
        s |= (self.odd_line as u32) << 31;
        s
    }

    // ---- GP1 -------------------------------------------------------------------------------

    pub fn gp1(&mut self, v: u32) {
        let p = v & 0xFF_FFFF;
        match (v >> 24) & 0x3F {
            0x00 => {
                self.gp1(0x0100_0000);
                self.irq = false;
                self.display_off = true;
                self.dma_dir = 0;
                self.display_x = 0;
                self.display_y = 0;
                self.range_x1 = 0x200;
                self.range_x2 = 0x200 + 256 * 10;
                self.range_y1 = 0x10;
                self.range_y2 = 0x10 + 240;
                self.mode = 0;
                for e in 0xE1..=0xE6u32 {
                    self.gp0_env(e << 24);
                }
            }
            0x01 => {
                self.state = Gp0State::Command;
                self.cmd.clear();
                self.read_left = 0;
            }
            0x02 => self.irq = false,
            0x03 => self.display_off = p & 1 != 0,
            0x04 => self.dma_dir = p & 3,
            0x05 => {
                self.display_x = (p & 0x3FF) as u16;
                self.display_y = ((p >> 10) & 0x1FF) as u16;
            }
            0x06 => {
                self.range_x1 = (p & 0xFFF) as u16;
                self.range_x2 = ((p >> 12) & 0xFFF) as u16;
            }
            0x07 => {
                self.range_y1 = (p & 0x3FF) as u16;
                self.range_y2 = ((p >> 10) & 0x3FF) as u16;
            }
            0x08 => self.mode = p & 0xFF,
            0x09 => self.vram_2mb = p & 1 != 0,
            0x10..=0x1F => {
                self.read_latch = match p & 0x0F {
                    0x02 => self.tex_window,
                    0x03 => self.area_x1 as u32 | (self.area_y1 as u32) << 10,
                    0x04 => self.area_x2 as u32 | (self.area_y2 as u32) << 10,
                    0x05 => (self.offset_x as u32 & 0x7FF) | (self.offset_y as u32 & 0x7FF) << 11,
                    0x07 => 2,
                    0x08 => 0,
                    _ => self.read_latch,
                };
            }
            _ => {}
        }
    }

    // ---- GP0 -------------------------------------------------------------------------------

    pub fn gp0(&mut self, w: u32) {
        match self.state {
            Gp0State::Command => {
                self.cmd.clear();
                self.cmd.push(w);
                match gp0_words(w) {
                    Some(1) => self.execute(),
                    Some(n) => self.state = Gp0State::Params { need: n },
                    None => self.state = Gp0State::Polyline { gouraud: w & 0x1000_0000 != 0 },
                }
            }
            Gp0State::Params { need } => {
                self.cmd.push(w);
                if self.cmd.len() == need {
                    self.state = Gp0State::Command;
                    self.execute();
                }
            }
            Gp0State::Polyline { gouraud } => {
                // The terminator is checked where a vertex word is due (psx-spx: 5xxx5xxxh).
                let vertex_due = !gouraud || self.cmd.len().is_multiple_of(2);
                if vertex_due && self.cmd.len() >= 3 && w & 0xF000_F000 == 0x5000_5000 {
                    self.state = Gp0State::Command;
                    self.draw_polyline();
                } else {
                    self.cmd.push(w);
                }
            }
            Gp0State::Upload { left } => {
                self.upload_halfword(w as u16);
                if left > 1 {
                    self.upload_halfword((w >> 16) as u16);
                }
                let left = left.saturating_sub(2);
                self.state = if left == 0 { Gp0State::Command } else { Gp0State::Upload { left } };
            }
        }
    }

    /// GPUREAD: VRAM-to-CPU data while a transfer is pending, else the GP1(10h) latch.
    pub fn read(&mut self) -> u32 {
        if self.read_left > 0 {
            let lo = self.download_halfword() as u32;
            let hi = if self.read_left > 0 { self.download_halfword() as u32 } else { 0 };
            self.read_latch = lo | hi << 16;
        }
        self.read_latch
    }

    fn xfer_setup(&mut self, pos: u32, size: u32) {
        self.xfer_x = (pos & 0x3FF) as u16;
        self.xfer_y = ((pos >> 16) & 0x1FF) as u16;
        self.xfer_w = (((size & 0xFFFF).wrapping_sub(1) & 0x3FF) + 1) as u16;
        self.xfer_h = ((((size >> 16) & 0xFFFF).wrapping_sub(1) & 0x1FF) + 1) as u16;
        self.xfer_i = 0;
    }

    fn xfer_addr(&self) -> usize {
        let x = (self.xfer_x as u32 + self.xfer_i % self.xfer_w as u32) as usize % VRAM_W;
        let y = (self.xfer_y as u32 + self.xfer_i / self.xfer_w as u32) as usize % VRAM_H;
        y * VRAM_W + x
    }

    fn upload_halfword(&mut self, v: u16) {
        let a = self.xfer_addr();
        if !(self.mask_check && self.vram[a] & 0x8000 != 0) {
            self.vram[a] = v | (self.mask_set as u16) << 15;
        }
        self.xfer_i += 1;
    }

    fn download_halfword(&mut self) -> u16 {
        let v = self.vram[self.xfer_addr()];
        self.xfer_i += 1;
        self.read_left -= 1;
        v
    }

    fn gp0_env(&mut self, w: u32) {
        let p = w & 0xFF_FFFF;
        match w >> 24 {
            0xE1 => self.texpage = p & if self.vram_2mb { 0x3FFF } else { 0x37FF },
            0xE2 => self.tex_window = p & 0xF_FFFF,
            0xE3 => {
                self.area_x1 = (p & 0x3FF) as u16;
                self.area_y1 = ((p >> 10) & 0x3FF) as u16;
            }
            0xE4 => {
                self.area_x2 = (p & 0x3FF) as u16;
                self.area_y2 = ((p >> 10) & 0x3FF) as u16;
            }
            0xE5 => {
                // 11-bit signed X and Y.
                self.offset_x = (((p & 0x7FF) << 5) as i16) >> 5;
                self.offset_y = ((((p >> 11) & 0x7FF) << 5) as i16) >> 5;
            }
            0xE6 => {
                self.mask_set = p & 1 != 0;
                self.mask_check = p & 2 != 0;
            }
            _ => {}
        }
    }

    fn execute(&mut self) {
        let c = self.cmd[0];
        let op = c >> 24;
        match op >> 5 {
            0 => match op {
                0x02 => self.fill(c, self.cmd[1], self.cmd[2]),
                // GP0(01h): clear the texture cache, which invalidates the CLUT cache too.
                0x01 => self.clut_cached = None,
                0x1F => self.irq = true,
                _ => {}
            },
            1 => self.draw_polygon(),
            2 => self.draw_line(),
            3 => self.draw_rect(),
            4 => self.copy(self.cmd[1], self.cmd[2], self.cmd[3]),
            5 => {
                self.xfer_setup(self.cmd[1], self.cmd[2]);
                let n = self.xfer_w as u32 * self.xfer_h as u32;
                self.state = Gp0State::Upload { left: n };
            }
            6 => {
                self.xfer_setup(self.cmd[1], self.cmd[2]);
                self.read_left = self.xfer_w as u32 * self.xfer_h as u32;
            }
            _ => self.gp0_env(c),
        }
    }

    /// GP0(02h): masking and rounding per psx-spx; ignores the mask bit settings.
    fn fill(&mut self, c: u32, pos: u32, size: u32) {
        let x0 = (pos & 0x3F0) as usize;
        let y0 = ((pos >> 16) & 0x1FF) as usize;
        let w = (((size & 0x3FF) + 0xF) & !0xF) as usize;
        let h = ((size >> 16) & 0x1FF) as usize;
        let px = ((c >> 3) & 0x1F) | ((c >> 11) & 0x1F) << 5 | ((c >> 19) & 0x1F) << 10;
        self.draw_cost += (w * h) as u64 * FILL_COST;
        for y in 0..h {
            let row = (y0 + y) % VRAM_H * VRAM_W;
            for x in 0..w {
                self.vram[row + (x0 + x) % VRAM_W] = px as u16;
            }
        }
    }

    /// GP0(80h): VRAM to VRAM, honouring the mask settings. Each row is read whole before it is
    /// written, rows top to bottom: an overlapping copy to the right comes out intact while one
    /// downwards repeats rows (observed from ps1-tests gpu/vram-to-vram-overlap's hardware VRAM).
    fn copy(&mut self, src: u32, dst: u32, size: u32) {
        let (sx, sy) = ((src & 0x3FF) as usize, ((src >> 16) & 0x1FF) as usize);
        let (dx, dy) = ((dst & 0x3FF) as usize, ((dst >> 16) & 0x1FF) as usize);
        let w = (((size & 0xFFFF).wrapping_sub(1) & 0x3FF) + 1) as usize;
        let h = ((((size >> 16) & 0xFFFF).wrapping_sub(1) & 0x1FF) + 1) as usize;
        let mut row = [0u16; VRAM_W];
        self.draw_cost += (w * h) as u64 * COPY_COST;
        for y in 0..h {
            let (srow, drow) = ((sy + y) % VRAM_H * VRAM_W, (dy + y) % VRAM_H * VRAM_W);
            for (x, r) in row.iter_mut().enumerate().take(w) {
                *r = self.vram[srow + (sx + x) % VRAM_W];
            }
            for (x, &s) in row.iter().enumerate().take(w) {
                let d = drow + (dx + x) % VRAM_W;
                if !(self.mask_check && self.vram[d] & 0x8000 != 0) {
                    self.vram[d] = s | (self.mask_set as u16) << 15;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_status_matches_psx_spx() {
        let g = Gpu::default();
        assert_eq!(g.status(), 0x1480_2000, "psx-spx: after GP1(00h), GP1.read = 14802000h");
    }

    #[test]
    fn word_counts() {
        assert_eq!(gp0_words(0x2000_0000), Some(4)); // flat triangle
        assert_eq!(gp0_words(0x3C00_0000), Some(12)); // gouraud textured quad
        assert_eq!(gp0_words(0x6000_0000), Some(3)); // variable rect
        assert_eq!(gp0_words(0x7C00_0000), Some(3)); // textured 16x16
        assert_eq!(gp0_words(0x5000_0000), Some(4)); // gouraud line
        assert_eq!(gp0_words(0x4800_0000), None); // polyline
    }

    /// psx-spx "Masking and Rounding for FILL": X steps of 16, width rounded up to 16 within
    /// 0..400h (3F1h..3FFh become 400h, 400h becomes 0), height masked to 9 bits (512 is 0),
    /// wrapping at the VRAM edges; no fill when either size is 0.
    #[test]
    fn fill_masking() {
        let fill = |g: &mut Gpu, x: u32, y: u32, w: u32, h: u32| {
            g.gp0(0x02FF_FFFF);
            g.gp0(y << 16 | x);
            g.gp0(h << 16 | w);
        };
        let lit = |g: &Gpu| g.vram.iter().filter(|&&p| p != 0).count();
        let mut g = Gpu::default();
        fill(&mut g, 0, 0, 1024, 512); // width 400h -> 0, height 200h -> 0
        assert_eq!(lit(&g), 0);
        fill(&mut g, 0, 0, 1024, 1);
        assert_eq!(lit(&g), 0, "width 400h is 0");
        fill(&mut g, 0, 0, 16, 512);
        assert_eq!(lit(&g), 0, "height 200h is 0");
        fill(&mut g, 512 + 5, 3, 0x3F1, 2); // X 512 (low bits dropped), width 400h, wraps
        assert_eq!(lit(&g), 2 * VRAM_W);
        assert!(g.vram[3 * VRAM_W..5 * VRAM_W].iter().all(|&p| p == 0x7FFF));
        let mut g = Gpu::default();
        fill(&mut g, 0, 510, 1, 4); // width 1 -> 16, rows 510, 511, 0, 1
        assert_eq!(lit(&g), 64);
        assert_eq!(g.vram[VRAM_W + 15], 0x7FFF);
    }

    #[test]
    fn fill_upload_download() {
        let mut g = Gpu::default();
        g.gp0(0x02FF_0000); // blue... red=0, green=0, blue=FF
        g.gp0(0x0000_0010);
        g.gp0(0x0002_0001); // 1 wide -> 16, 2 high
        assert_eq!(g.vram[16], 0x7C00);
        assert_eq!(g.vram[VRAM_W + 31], 0x7C00);
        assert_eq!(g.vram[32], 0);
        g.gp0(0xA000_0000);
        g.gp0(0x0005_0003); // x 3, y 5
        g.gp0(0x0001_0003); // 3x1: two words
        g.gp0(0x2222_1111);
        g.gp0(0x0000_3333);
        assert_eq!(&g.vram[5 * VRAM_W + 3..5 * VRAM_W + 6], &[0x1111, 0x2222, 0x3333]);
        assert_ne!(g.status() & 1 << 26, 0);
        g.gp0(0xC000_0000);
        g.gp0(0x0005_0003);
        g.gp0(0x0001_0002);
        assert_ne!(g.status() & 1 << 27, 0);
        assert_eq!(g.read(), 0x2222_1111);
        assert_eq!(g.status() & 1 << 27, 0);
    }
}
