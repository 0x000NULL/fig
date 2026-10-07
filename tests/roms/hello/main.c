// hello (MIT): Fig's "hello world". Clears the screen to Paper with a GP0(02h) fill, uploads a
// bitmap of the text in Ink with LoadImage (GP0(A0h) over DMA2 block mode), turns the display
// on, and prints through the kernel. Uses no drawing primitives (those are M3), so the picture
// checks the M2 display path: fills, CPU-to-VRAM transfers, DMA, GP1 display setup.
#include <stdint.h>
#include <psxgpu.h>
#include "fig.h"

// Paper F4EFE3 and Ink 1A1A1A as 15-bit colours (R in bits 0-4).
#define RGB15(r, g, b) ((uint16_t)(((r) >> 3) | (((g) >> 3) << 5) | (((b) >> 3) << 10)))
#define PAPER RGB15(0xF4, 0xEF, 0xE3)
#define INK RGB15(0x1A, 0x1A, 0x1A)

// An 8x8 font for the glyphs used, one byte per row, bit 7 = leftmost pixel.
static const struct { char c; uint8_t rows[8]; } font[] = {
	{'H', {0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00}},
	{'E', {0x7E, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x7E, 0x00}},
	{'L', {0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00}},
	{'O', {0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00}},
	{',', {0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30}},
	{'W', {0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00}},
	{'R', {0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00}},
	{'D', {0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00}},
	{'F', {0x7E, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x00}},
	{'I', {0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00}},
	{'G', {0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00}},
	{' ', {0, 0, 0, 0, 0, 0, 0, 0}},
};

static const uint8_t *glyph(char c) {
	for (unsigned i = 0; i < sizeof(font) / sizeof(font[0]); i++)
		if (font[i].c == c) return font[i].rows;
	return font[sizeof(font) / sizeof(font[0]) - 1].rows;
}

#define SCALE 3
#define TEXT_W (12 * 8 * SCALE) // "HELLO, WORLD"
#define TEXT_H (8 * SCALE)

static uint16_t bitmap[TEXT_W * TEXT_H];

static void render(const char *s) {
	for (int i = 0; s[i]; i++) {
		const uint8_t *g = glyph(s[i]);
		for (int y = 0; y < 8; y++)
			for (int x = 0; x < 8; x++) {
				uint16_t c = (g[y] & (0x80 >> x)) ? INK : PAPER;
				for (int sy = 0; sy < SCALE; sy++)
					for (int sx = 0; sx < SCALE; sx++)
						bitmap[(y * SCALE + sy) * TEXT_W + (i * 8 + x) * SCALE + sx] = c;
			}
	}
}

static uint16_t readback[TEXT_W * TEXT_H];

int main(void) {
	ResetGraph(0);
	DISPENV disp;
	SetDefDispEnv(&disp, 0, 0, 320, 240);
	PutDispEnv(&disp);

	// GP0(02h): fill 320x240 at (0,0) with Paper (8-bit RGB in the command).
	uint32_t fill[4] = {0x03000000, 0x02E3EFF4, 0x00000000, (240 << 16) | 320};
	DrawPrim(fill);
	DrawSync(0);

	render("HELLO, WORLD");
	RECT r = {(320 - TEXT_W) / 2, 96, TEXT_W, TEXT_H};
	LoadImage(&r, (const uint32_t *)bitmap);
	DrawSync(0);
	SetDispMask(1);

	// Self-checks (psx-spx "GPU"): the upload reads back intact over DMA2 (GP0(C0h)), and the
	// fill's colour is 8-bit RGB with the low 3 bits dropped.
	StoreImage(&r, (uint32_t *)readback);
	DrawSync(0);
	int same = 1;
	for (int i = 0; i < TEXT_W * TEXT_H; i++) same &= readback[i] == bitmap[i];
	CHECK("VRAM upload reads back", same);
	RECT corner = {0, 0, 2, 1};
	uint32_t px = 0;
	StoreImage(&corner, &px);
	DrawSync(0);
	CHECK_EQ("fill colour", px & 0xFFFF, PAPER);
	uint32_t stat = peek32(0x1F801814); // GPUSTAT
	CHECK_EQ("GPUSTAT display enabled", (stat >> 23) & 1, 0);
	CHECK_EQ("GPUSTAT 320 wide", (stat >> 17) & 3, 1);
	CHECK_EQ("GPUSTAT ready for commands", (stat >> 26) & 1, 1);
	bios_printf("hello, world\n");
	fig_done("hello");
	for (;;) VSync(0);
	return 0;
}
