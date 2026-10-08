//! The rasteriser: polygons, rectangles and lines (psx-spx "GPU Render Polygon / Line /
//! Rectangle Commands", "Rendering Attributes", "GPU (MISC)").
//!
//! Everything is drawn in integer VRAM coordinates through one pixel pipeline (`Gpu::pixel`):
//! drawing-area clip, texel fetch through the texture window and CLUT, modulation, dithering,
//! semi-transparency and the mask bits. Nothing here allocates.

use super::{Gpu, VRAM_H, VRAM_W};

/// psx-spx's 4x4 dither offsets, by [y & 3][x & 3].
const DITHER: [[i32; 4]; 4] = [[-4, 0, -3, 1], [2, -2, 3, -1], [-3, 1, -4, 0], [3, -1, 2, -2]];

/// A vertex after the drawing offset: position, 8-bit colour, texture coordinate.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Vertex {
    pub x: i32,
    pub y: i32,
    pub r: i32,
    pub g: i32,
    pub b: i32,
    pub u: i32,
    pub v: i32,
}

/// How a primitive's pixels are coloured.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Mode {
    /// Textured (with the page and CLUT below).
    pub textured: bool,
    /// Raw texture (no modulation).
    pub raw: bool,
    pub semi: bool,
    pub dither: bool,
    /// Texture page base (halfwords, lines), colour depth 0/1/2 (4-bit, 8-bit, 15-bit).
    pub page_x: i32,
    pub page_y: i32,
    pub depth: u32,
    pub clut_x: i32,
    pub clut_y: i32,
    /// GP0(E1h) bits 5-6.
    pub blend: u32,
    /// Drawing time per pixel, in thousandths of a CPU cycle (`super::draw_cost`).
    pub cost: u64,
    /// The texture window (GP0(E2h)) as masks, taken once per primitive (no command runs in
    /// the middle of one): u = (u & u_and) | u_or, the same for v.
    pub u_and: u32,
    pub u_or: u32,
    pub v_and: u32,
    pub v_or: u32,
}

/// An 11-bit signed vertex field.
#[inline]
pub(super) fn sext11(v: u32) -> i32 {
    ((v << 21) as i32) >> 21
}

impl Gpu {
    /// The vertex word's raw 11-bit coordinates.
    pub(super) fn raw_xy(w: u32) -> (i32, i32) {
        (sext11(w & 0x7FF), sext11((w >> 16) & 0x7FF))
    }

    /// The drawing mode for a primitive with command word `c`, the texture page from `page`
    /// (polygons) or GP0(E1h) (rectangles), and CLUT attribute `clut`.
    pub(super) fn mode(&self, c: u32, page: u32, clut: u32, ditherable: bool) -> Mode {
        let textured = c & (1 << 26) != 0;
        let raw = textured && c & (1 << 24) != 0;
        let w = self.tex_window;
        let (mx, my, ox, oy) = (w & 0x1F, (w >> 5) & 0x1F, (w >> 10) & 0x1F, (w >> 15) & 0x1F);
        Mode {
            textured,
            raw,
            semi: c & (1 << 25) != 0,
            dither: ditherable && self.texpage & (1 << 9) != 0,
            page_x: ((page & 0xF) * 64) as i32,
            page_y: (((page >> 4) & 1) * 256) as i32,
            depth: ((page >> 7) & 3).min(2),
            clut_x: ((clut & 0x3F) * 16) as i32,
            clut_y: ((clut >> 6) & 0x1FF) as i32,
            blend: (page >> 5) & 3,
            cost: super::draw_cost(textured, ((page >> 7) & 3).min(2), c & (1 << 25) != 0),
            u_and: 0xFF & !(mx * 8),
            u_or: (ox & mx) * 8,
            v_and: 0xFF & !(my * 8),
            v_or: (oy & my) * 8,
        }
    }

    #[inline]
    fn in_area(&self, x: i32, y: i32) -> bool {
        x >= self.area_x1 as i32 && x <= self.area_x2 as i32 && y >= self.area_y1 as i32 && y <= self.area_y2 as i32
    }

    /// The texel at texture coordinate (u, v) (0-255, before the texture window).
    #[inline]
    fn texel(&self, m: &Mode, u: i32, v: i32) -> u16 {
        let u = (u as u32 & m.u_and) | m.u_or;
        let v = (v as u32 & m.v_and) | m.v_or;
        let row = (m.page_y as usize + v as usize) % VRAM_H * VRAM_W;
        let px = |x: u32| self.vram[row + (m.page_x as usize + x as usize) % VRAM_W];
        let clut = |i: u32| self.clut_cache[i as usize];
        match m.depth {
            0 => clut((px(u / 4) >> ((u & 3) * 4)) as u32 & 0xF),
            1 => clut((px(u / 2) >> ((u & 1) * 8)) as u32 & 0xFF),
            _ => px(u),
        }
    }

    /// Loads the CLUT cache for a 4/8-bit textured primitive about to draw (psx-spx "Texture
    /// Caching"): when the CLUT position differs from the cached one, or when 8-bit needs all
    /// 256 entries and only 16 were loaded. The cache keeps its contents when VRAM changes
    /// under it.
    pub(super) fn load_clut(&mut self, m: &Mode) {
        if !m.textured || m.depth == 2 {
            return;
        }
        let need = if m.depth == 0 { 16 } else { 256 };
        let pos = (m.clut_x, m.clut_y);
        if self.clut_cached == Some(pos) && self.clut_loaded >= need {
            return;
        }
        let row = m.clut_y as usize * VRAM_W;
        for i in 0..need {
            self.clut_cache[i] = self.vram[row + (m.clut_x as usize + i) % VRAM_W];
        }
        self.clut_cached = Some(pos);
        self.clut_loaded = need;
    }

    /// One pixel through the pipeline: `rgb` is the 8-bit colour (vertex colour, or the
    /// modulation colour when textured), `uv` the texture coordinate when textured.
    #[inline]
    pub(super) fn pixel(&mut self, m: &Mode, x: i32, y: i32, rgb: [i32; 3], uv: (i32, i32)) {
        if !self.in_area(x, y) {
            return;
        }
        self.draw_cost += m.cost;
        let i = (y as usize % VRAM_H) * VRAM_W + x as usize % VRAM_W;
        let back = self.vram[i];
        if self.mask_check && back & 0x8000 != 0 {
            return;
        }
        // The dither offset, once a pixel (0 without dithering: then `finish` only saturates).
        let d = if m.dither { DITHER[(y & 3) as usize][(x & 3) as usize] } else { 0 };
        let (mut c, semi, mask) = if m.textured {
            let t = self.texel(m, uv.0, uv.1);
            if t == 0 {
                return;
            }
            let c = if m.raw {
                [(t & 31) as i32, ((t >> 5) & 31) as i32, ((t >> 10) & 31) as i32]
            } else {
                // Modulation: texel (5-bit) x colour (8-bit) / 128, here kept as 8-bit (/16).
                let ch = |s: u16, k: i32| finish(((s & 31) as i32 * k) >> 4, d);
                [ch(t, rgb[0]), ch(t >> 5, rgb[1]), ch(t >> 10, rgb[2])]
            };
            (c, m.semi && t & 0x8000 != 0, t & 0x8000 != 0)
        } else {
            let ch = |k: i32| finish(k, d);
            ([ch(rgb[0]), ch(rgb[1]), ch(rgb[2])], m.semi, false)
        };
        if semi {
            let b = [(back & 31) as i32, ((back >> 5) & 31) as i32, ((back >> 10) & 31) as i32];
            for k in 0..3 {
                c[k] = match m.blend {
                    0 => (b[k] + c[k]) >> 1,
                    1 => (b[k] + c[k]).min(31),
                    2 => (b[k] - c[k]).max(0),
                    _ => (b[k] + (c[k] >> 2)).min(31),
                };
            }
        }
        self.vram[i] = c[0] as u16 | (c[1] as u16) << 5 | (c[2] as u16) << 10 | ((self.mask_set || mask) as u16) << 15;
    }


    // ---- polygons --------------------------------------------------------------------------

    /// GP0(20h..3Fh).
    pub(super) fn draw_polygon(&mut self) {
        let c = self.cmd[0];
        let gouraud = c & (1 << 28) != 0;
        let quad = c & (1 << 27) != 0;
        let textured = c & (1 << 26) != 0;
        let n = if quad { 4 } else { 3 };
        let mut v = [Vertex::default(); 4];
        let mut raw = [(0, 0); 4];
        let (mut clut, mut page) = (0, 0);
        let mut i = 1;
        for (k, vx) in v.iter_mut().enumerate().take(n) {
            let col = if gouraud && k > 0 {
                i += 1;
                self.cmd[i - 1]
            } else {
                c
            };
            (vx.r, vx.g, vx.b) = ((col & 0xFF) as i32, ((col >> 8) & 0xFF) as i32, ((col >> 16) & 0xFF) as i32);
            raw[k] = Self::raw_xy(self.cmd[i]);
            vx.x = raw[k].0 + self.offset_x as i32;
            vx.y = raw[k].1 + self.offset_y as i32;
            i += 1;
            if textured {
                let uv = self.cmd[i];
                (vx.u, vx.v) = ((uv & 0xFF) as i32, ((uv >> 8) & 0xFF) as i32);
                match k {
                    0 => clut = uv >> 16,
                    1 => page = uv >> 16,
                    _ => {}
                }
                i += 1;
            }
        }
        if textured {
            // The page attribute sets GP0(E1h) bits 0-8 and 11 (psx-spx "TPage Attribute"); bit 11
            // only with GP1(09h) bit 0 (ps1-tests gpu/gp0-e1), else it is cleared.
            let keep = if self.vram_2mb { 0x9FF } else { 0x1FF };
            self.texpage = (self.texpage & !0x9FF) | (page & keep);
        } else {
            page = self.texpage;
        }
        let m = self.mode(c, page, clut, gouraud || (textured && c & (1 << 24) == 0));
        self.load_clut(&m);
        // Too-long edges drop the triangle: the perimeter plus, for quads, the 2-3 diagonal.
        let long = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs() > 1023 || (a.1 - b.1).abs() > 511;
        if !(long(raw[0], raw[1]) || long(raw[1], raw[2]) || long(raw[2], raw[0])) {
            self.triangle(&m, v[0], v[1], v[2]);
        }
        if quad && !(long(raw[1], raw[2]) || long(raw[2], raw[3]) || long(raw[3], raw[1])) {
            self.triangle(&m, v[1], v[2], v[3]);
        }
    }

    /// A triangle, top-left fill rule (polygons exclude their lower-right edges), attributes
    /// interpolated linearly in screen space.
    fn triangle(&mut self, m: &Mode, a: Vertex, b: Vertex, c: Vertex) {
        let area = (b.x - a.x) as i64 * (c.y - a.y) as i64 - (b.y - a.y) as i64 * (c.x - a.x) as i64;
        if area == 0 {
            return;
        }
        // Orient so the edge functions are positive inside.
        let (b, c) = if area < 0 { (c, b) } else { (b, c) };
        let area = area.abs();
        let x0 = a.x.min(b.x).min(c.x).max(self.area_x1 as i32);
        let x1 = a.x.max(b.x).max(c.x).min(self.area_x2 as i32 + 1);
        let y0 = a.y.min(b.y).min(c.y).max(self.area_y1 as i32);
        let y1 = a.y.max(b.y).max(c.y).min(self.area_y2 as i32 + 1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Edge p->q, inside where E > 0; a pixel on the edge counts on left and top edges.
        let edge = |p: Vertex, q: Vertex| {
            let (ex, ey) = ((p.y - q.y) as i64, (q.x - p.x) as i64);
            let bias = if ex > 0 || (ex == 0 && ey > 0) { 0 } else { -1 };
            (ex, ey, (q.x - p.x) as i64 * -(p.y as i64) + (q.y - p.y) as i64 * p.x as i64, bias)
        };
        let es = [edge(b, c), edge(c, a), edge(a, b)];
        let grad = Gradients::new(a, b, c, area);
        for y in y0..y1 {
            // The row's span (M8): each edge's test `ex * x + c >= 0` is linear in x, so the
            // pixels inside all three are one run, solved for exactly (the same pixels, in the
            // same order, as testing every pixel of the bounding box).
            let (mut lo, mut hi) = (x0 as i64, x1 as i64 - 1);
            for &(ex, ey, k, bias) in &es {
                let c = ey * y as i64 + k + bias;
                match ex.signum() {
                    1 => lo = lo.max(ceil_div(-c, ex)),
                    -1 => hi = hi.min(floor_div(c, -ex)),
                    _ if c < 0 => hi = lo - 1,
                    _ => {}
                }
            }
            if lo > hi {
                continue;
            }
            // Attributes stepped along the run: `base + dx * px + dy * py`, one `dx` a pixel
            // (exact integer sums, so the same values as evaluating each pixel).
            let mut acc = grad.at_raw(lo as i32, y);
            for x in lo as i32..=hi as i32 {
                let o: [i32; 5] = std::array::from_fn(|k| (acc[k] >> FRAC) as i32);
                self.pixel(m, x, y, [o[0], o[1], o[2]], (o[3], o[4]));
                for (a, d) in acc.iter_mut().zip(&grad.dx) {
                    *a += d;
                }
            }
        }
    }

    // ---- rectangles ------------------------------------------------------------------------

    /// GP0(60h..7Fh).
    pub(super) fn draw_rect(&mut self) {
        let c = self.cmd[0];
        let textured = c & (1 << 26) != 0;
        let (rx, ry) = Self::raw_xy(self.cmd[1]);
        let (x, y) = (rx + self.offset_x as i32, ry + self.offset_y as i32);
        let mut i = 2;
        let (mut u0, mut v0, mut clut) = (0, 0, 0);
        if textured {
            let uv = self.cmd[2];
            (u0, v0, clut) = ((uv & 0xFF) as i32, ((uv >> 8) & 0xFF) as i32, uv >> 16);
            i = 3;
        }
        let (w, h) = match (c >> 27) & 3 {
            0 => ((self.cmd[i] & 0x3FF) as i32, ((self.cmd[i] >> 16) & 0x1FF) as i32),
            1 => (1, 1),
            2 => (8, 8),
            _ => (16, 16),
        };
        let m = self.mode(c, self.texpage, clut, false);
        self.load_clut(&m);
        let rgb = [(c & 0xFF) as i32, ((c >> 8) & 0xFF) as i32, ((c >> 16) & 0xFF) as i32];
        // GP0(E1h) bits 12-13 flip the texture (rectangles only). An X-flipped row starts one
        // texel to the right of U and counts down (observed from ps1-tests gpu/texture-flip's
        // hardware VRAM, with U = 0: 1, 0, 255, ...); a Y flip starts at V itself.
        let (du, dv) = (if self.texpage & (1 << 12) != 0 { -1 } else { 1 }, if self.texpage & (1 << 13) != 0 { -1 } else { 1 });
        if du < 0 {
            u0 += 1;
        }
        for yy in 0..h {
            for xx in 0..w {
                self.pixel(&m, x + xx, y + yy, rgb, (u0 + du * xx, v0 + dv * yy));
            }
        }
    }

    // ---- lines -----------------------------------------------------------------------------

    /// GP0(40h..5Fh) single lines; polylines come through `draw_polyline`.
    pub(super) fn draw_line(&mut self) {
        let c = self.cmd[0];
        let gouraud = c & (1 << 28) != 0;
        let (a, b) = if gouraud {
            (self.line_vertex(c, 1), self.line_vertex(self.cmd[2], 3))
        } else {
            (self.line_vertex(c, 1), self.line_vertex(c, 2))
        };
        self.line(c, a, b);
    }

    /// A polyline in `cmd`: the command, then vertices (colour + position when gouraud).
    pub(super) fn draw_polyline(&mut self) {
        let c = self.cmd[0];
        let gouraud = c & (1 << 28) != 0;
        let per = if gouraud { 2 } else { 1 };
        let n = (self.cmd.len() - 1 + (gouraud as usize)) / per;
        let at = |s: &Self, k: usize| {
            if gouraud {
                let col = if k == 0 { c } else { s.cmd[k * 2] };
                s.line_vertex(col, 1 + k * 2)
            } else {
                s.line_vertex(c, 1 + k)
            }
        };
        let mut prev = at(self, 0);
        for k in 1..n {
            let next = at(self, k);
            self.line(c, prev, next);
            prev = next;
        }
    }

    fn line_vertex(&self, col: u32, pos: usize) -> (Vertex, (i32, i32)) {
        let raw = Self::raw_xy(self.cmd[pos]);
        let v = Vertex {
            x: raw.0 + self.offset_x as i32,
            y: raw.1 + self.offset_y as i32,
            r: (col & 0xFF) as i32,
            g: ((col >> 8) & 0xFF) as i32,
            b: ((col >> 16) & 0xFF) as i32,
            ..Vertex::default()
        };
        (v, raw)
    }

    /// One segment, both ends included, colour interpolated along the major axis; lines are
    /// always dithered when dithering is on.
    fn line(&mut self, c: u32, (a, ra): (Vertex, (i32, i32)), (b, rb): (Vertex, (i32, i32))) {
        if (ra.0 - rb.0).abs() > 1023 || (ra.1 - rb.1).abs() > 511 {
            return;
        }
        let m = Mode { semi: c & (1 << 25) != 0, dither: self.texpage & (1 << 9) != 0, blend: (self.texpage >> 5) & 3, ..Mode::default() };
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let steps = dx.abs().max(dy.abs());
        if steps == 0 {
            self.pixel(&m, a.x, a.y, [a.r, a.g, a.b], (0, 0));
            return;
        }
        // A fixed-point DDA, observed from ps1-tests gpu/lines' hardware VRAM (exact): along the
        // longer axis one pixel per step; X steps truncate toward zero from just under half a
        // pixel, Y steps round away from zero from half a pixel (so at an exact tie X rounds down
        // and Y up), and colours step like polygon gradients (12 bits, truncated, half added).
        let n = steps as i64;
        let trunc = |d: i32, f: u32| ((d as i64) << f) / n;
        let away = |d: i32, f: u32| {
            let q = (((d as i64).abs() << f) + n - 1) / n;
            if d < 0 { -q } else { q }
        };
        let (sx, sy) = (trunc(dx, LINE_FRAC), away(dy, LINE_FRAC));
        let sc = [trunc(b.r - a.r, FRAC), trunc(b.g - a.g, FRAC), trunc(b.b - a.b, FRAC)];
        let mut x = ((a.x as i64) << LINE_FRAC) + (1 << (LINE_FRAC - 1)) - 1;
        let mut y = ((a.y as i64) << LINE_FRAC) + (1 << (LINE_FRAC - 1));
        let half = 1 << (FRAC - 1);
        let mut col = [((a.r as i64) << FRAC) + half, ((a.g as i64) << FRAC) + half, ((a.b as i64) << FRAC) + half];
        for _ in 0..=steps {
            let rgb = [(col[0] >> FRAC) as i32, (col[1] >> FRAC) as i32, (col[2] >> FRAC) as i32];
            self.pixel(&m, (x >> LINE_FRAC) as i32, (y >> LINE_FRAC) as i32, rgb, (0, 0));
            x += sx;
            y += sy;
            for k in 0..3 {
                col[k] += sc[k];
            }
        }
    }
}

/// Per-triangle attribute gradients (colour and texture coordinate) in 20.12 fixed point,
/// evaluated at a pixel. Observed from ps1-tests gpu/triangle's hardware VRAM (exact on every
/// pixel): each gradient is truncated toward zero to 12 fractional bits, the value is taken from
/// the first vertex plus half a unit, and the result keeps its integer part.
struct Gradients {
    bx: i32,
    by: i32,
    /// Base values (<< 12, plus the half), and d/dx, d/dy, for r, g, b, u, v.
    base: [i64; 5],
    dx: [i64; 5],
    dy: [i64; 5],
}

const FRAC: u32 = 12;
/// Line positions step in 16.16.
const LINE_FRAC: u32 = 16;

impl Gradients {
    fn new(a: Vertex, b: Vertex, c: Vertex, area: i64) -> Gradients {
        let at = |v: &Vertex| [v.r, v.g, v.b, v.u, v.v];
        let (aa, ab, ac) = (at(&a), at(&b), at(&c));
        let mut g = Gradients { bx: a.x, by: a.y, base: [0; 5], dx: [0; 5], dy: [0; 5] };
        for k in 0..5 {
            let (d1, d2) = ((ab[k] - aa[k]) as i64, (ac[k] - aa[k]) as i64);
            let nx = d1 * (c.y - a.y) as i64 - d2 * (b.y - a.y) as i64;
            let ny = d2 * (b.x - a.x) as i64 - d1 * (c.x - a.x) as i64;
            // i64 division truncates toward zero.
            g.dx[k] = (nx << FRAC) / area;
            g.dy[k] = (ny << FRAC) / area;
            g.base[k] = ((aa[k] as i64) << FRAC) + (1 << (FRAC - 1));
        }
        g
    }

    /// The five attributes at a pixel, in fixed point (shift right by `FRAC` for the values).
    #[inline]
    fn at_raw(&self, x: i32, y: i32) -> [i64; 5] {
        let (px, py) = ((x - self.bx) as i64, (y - self.by) as i64);
        std::array::from_fn(|k| self.base[k] + self.dx[k] * px + self.dy[k] * py)
    }
}

/// An 8-bit channel to 5 bits: `d` is the pixel's dither offset (psx-spx's, or 0 without
/// dithering), the sum saturated to 0-255, then the LSBs stripped.
#[inline]
fn finish(c8: i32, d: i32) -> i32 {
    (c8 + d).clamp(0, 255) >> 3
}

/// floor(n / d) for d > 0.
#[inline]
fn floor_div(n: i64, d: i64) -> i64 {
    n.div_euclid(d)
}

/// ceil(n / d) for d > 0.
#[inline]
fn ceil_div(n: i64, d: i64) -> i64 {
    -(-n).div_euclid(d)
}
