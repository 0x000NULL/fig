//! The BIOS character sets (psx-spx "Character Sets"): charset 2 (Shift-JIS 8140h..84BEh) at
//! BFC66000h and charset 3 (889Fh..9872h) at BFC69D68h, 16x15 pixels in 30 bytes, for
//! B(51h) Krom2RawAdd and B(53h) Krom2Offset. Sony's glyphs are not used: `krom.bin` is built by
//! `scripts/make-krom.py` from k14, the public-domain JIS X 0208 font in X.Org's font-misc-misc
//! (`scripts/krom-pin.txt`), with the same 524 + 2965 characters as the ROM's sets.

static KROM: &[u8] = include_bytes!("krom.bin");

const GLYPH: usize = 30;
const CHARSET2: usize = 0x6_6000;
const CHARSET3: usize = 0x6_9D68;

fn counts() -> (usize, usize) {
    (u16::from_le_bytes([KROM[0], KROM[1]]) as usize, u16::from_le_bytes([KROM[2], KROM[3]]) as usize)
}

fn glyphs() -> &'static [u8] {
    let (a, b) = counts();
    &KROM[4..4 + (a + b) * GLYPH]
}

/// The Shift-JIS code of each glyph, in order.
fn code(i: usize) -> u32 {
    let (a, b) = counts();
    let at = 4 + (a + b) * GLYPH + i * 2;
    u16::from_le_bytes([KROM[at], KROM[at + 1]]) as u32
}

/// Copies both sets into the BIOS window image.
pub fn install(bios: &mut [u8]) {
    let (a, _) = counts();
    let g = glyphs();
    bios[CHARSET2..CHARSET2 + a * GLYPH].copy_from_slice(&g[..a * GLYPH]);
    bios[CHARSET3..CHARSET3 + g.len() - a * GLYPH].copy_from_slice(&g[a * GLYPH..]);
}

/// The charset base and the glyph's offset in it, or None for a code outside both sets.
fn locate(sjis: u32) -> Option<(usize, usize)> {
    let (a, b) = counts();
    let find = |lo: usize, n: usize| {
        let (mut l, mut h) = (lo, lo + n);
        while l < h {
            let m = (l + h) / 2;
            if code(m) < sjis { l = m + 1 } else { h = m }
        }
        (l < lo + n && code(l) == sjis).then_some(l - lo)
    };
    match sjis {
        0x8140..=0x84BE => find(0, a).map(|i| (CHARSET2, i * GLYPH)),
        0x889F..=0x9872 => find(a, b).map(|i| (CHARSET3, i * GLYPH)),
        _ => None,
    }
}

/// B(51h) Krom2RawAdd(sjis): the glyph's address, or -1.
pub fn raw_add(sjis: u32) -> u32 {
    locate(sjis).map_or(u32::MAX, |(base, off)| crate::bios::BASE + (base + off) as u32)
}

/// B(53h) Krom2Offset(sjis): the glyph's offset within its charset, or -1.
pub fn offset(sjis: u32) -> u32 {
    locate(sjis).map_or(u32::MAX, |(_, off)| off as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_fill_their_rom_regions() {
        assert_eq!(counts(), (524, 2965));
        assert_eq!(raw_add(0x8140), 0xBFC6_6000);
        assert_eq!(raw_add(0x889F), 0xBFC6_9D68);
        assert_eq!(raw_add(0x8141), 0xBFC6_6000 + 30);
        assert_eq!(raw_add(0x8260), raw_add(0x8140) + offset(0x8260)); // "A"
        assert_eq!(raw_add(0x7F), u32::MAX);
        assert_eq!(raw_add(0x84BF), u32::MAX);
        // The last glyph of charset 3 ends where psx-spx puts charset 4.
        assert_eq!(CHARSET3 + 2965 * GLYPH, 0x7F8DE);
    }
}
