//! The GPU: 1 MB of VRAM (1024x512 16-bit pixels) and the display. M0 shows the display area at
//! VRAM (0,0) in 320x240 15-bit mode; GP0/GP1 arrive in M2-M3.

pub const VRAM_W: usize = 1024;
pub const VRAM_H: usize = 512;

pub struct Gpu {
    pub vram: Box<[u16]>,
    /// The display area's top-left in VRAM and its size.
    pub display_x: u16,
    pub display_y: u16,
    pub width: u16,
    pub height: u16,
}

impl Default for Gpu {
    fn default() -> Gpu {
        Gpu { vram: vec![0; VRAM_W * VRAM_H].into_boxed_slice(), display_x: 0, display_y: 0, width: 320, height: 240 }
    }
}

/// A 15-bit PlayStation colour (R in bits 0-4) as 8-bit RGB, each channel scaled by v*255/31.
#[inline]
pub fn rgb15(p: u16) -> [u8; 3] {
    let c = |v: u16| ((v as u32 & 31) * 255 / 31) as u8;
    [c(p), c(p >> 5), c(p >> 10)]
}

impl Gpu {
    /// The displayed picture as packed RGBA8 rows (`width * height * 4` bytes).
    pub fn display_rgba(&self, out: &mut Vec<u8>) {
        out.clear();
        for y in 0..self.height as usize {
            let row = (self.display_y as usize + y) % VRAM_H * VRAM_W;
            for x in 0..self.width as usize {
                let p = self.vram[row + (self.display_x as usize + x) % VRAM_W];
                let [r, g, b] = rgb15(p);
                out.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }
}
