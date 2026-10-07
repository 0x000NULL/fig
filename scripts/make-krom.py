"""make-krom.py <k14.bdf> <out.bin>: builds Fig's BIOS character sets (fig-core/src/kernel/krom.bin)
from k14.bdf, the public-domain 14x14 JIS X 0208 font in X.Org's font-misc-misc 1.1.3 (SHA-256 in
scripts/krom-pin.txt).

psx-spx "Character Sets": charset 2 (Shift-JIS 8140h..84BEh, the non-kanji) at BFC66000h and
charset 3 (889Fh..9872h, JIS level 1 kanji) at BFC69D68h, 16x15 pixels, 30 bytes a glyph. Each
set holds the font's defined characters in code order (Krom2RawAdd indexes them the same way);
a glyph is two bytes a row, leftmost pixel in bit 7 of the first byte, the 14x14 bitmap at
column 1, row 0.

The output starts with the two sets' glyph counts (2 bytes each, little-endian), then the glyphs
of both sets, then their Shift-JIS codes in the same order (2 bytes each), so the kernel can map
a code to its slot.
"""
import struct
import sys

BDF, OUT = sys.argv[1], sys.argv[2]


def sjis_to_jis(c):
    # Shift-JIS -> JIS X 0208 row/cell (0x2121-based, as the BDF's ENCODING).
    s1, s2 = c >> 8, c & 0xFF
    row = (s1 - (0x70 if s1 < 0xA0 else 0xB0)) * 2
    if s2 >= 0x9F:
        cell = s2 - 0x7E
    else:
        row -= 1
        cell = s2 - (0x1F if s2 < 0x80 else 0x20)
    return row << 8 | cell


glyphs = {}
with open(BDF, encoding="ascii") as f:
    lines = iter(f.read().splitlines())
    for line in lines:
        if not line.startswith("ENCODING "):
            continue
        code = int(line.split()[1])
        bbx = None
        for line in lines:
            if line.startswith("BBX "):
                bbx = [int(v) for v in line.split()[1:]]
            if line == "BITMAP":
                break
        rows = []
        for line in lines:
            if line == "ENDCHAR":
                break
            rows.append(int(line, 16))
        w, h, xo, yo = bbx
        assert (w, h, xo, yo) == (14, 14, 0, -2), (hex(code), bbx)
        nbits = 8 * ((w + 7) // 8)
        cell = []
        for r in range(15):
            v = rows[r] >> (nbits - w) if r < len(rows) else 0
            v <<= 16 - 1 - w  # 14 pixels at column 1 of 16
            cell.append(v)
        glyphs[code] = b"".join(struct.pack(">H", v) for v in cell)


def codes(lo, hi):
    out = []
    for c in range(lo, hi + 1):
        if (c & 0xFF) < 0x40 or (c & 0xFF) == 0x7F or (c & 0xFF) > 0xFC:
            continue
        if sjis_to_jis(c) in glyphs:
            out.append(c)
    return out


set2, set3 = codes(0x8140, 0x84BE), codes(0x889F, 0x9872)
assert len(set2) * 30 <= 0x69D68 - 0x66000, len(set2)
assert len(set3) * 30 <= 0x7F8DE - 0x69D68, len(set3)
with open(OUT, "wb") as f:
    f.write(struct.pack("<HH", len(set2), len(set3)))
    for c in set2 + set3:
        f.write(glyphs[sjis_to_jis(c)])
    for c in set2 + set3:
        f.write(struct.pack("<H", c))
print(f"charset 2: {len(set2)} glyphs, charset 3: {len(set3)} glyphs")
