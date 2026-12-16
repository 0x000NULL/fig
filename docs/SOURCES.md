# Sources

Fig is written from documentation and test-program sources only. It never copies emulator
source, and it never uses a Sony BIOS: discs and EXEs are direct-booted and the kernel is
high-level emulated in Fig's own 512K window at BFC00000h (`fig-core/src/bios.rs`). No frontend
or test ever asks the player for a BIOS file.

Most of the code is written by an AI coding agent. The lists below are the rules it worked
under: what it could open and what it could not. They cover what was read while the code was
written. What a model saw in training can't be checked the same way.

This file records every source Fig uses, every third-party crate and its licence, and every
known exposure to emulator source.

## Off-limits

No source, no commit diffs, no issue threads that quote code, for:
- Mednafen and Beetle PSX;
- DuckStation and SwanStation;
- PCSX, PCSX-ReARMed and PCSX-Redux, including PCSX-Redux's OpenBIOS;
- Avocado;
- ePSXe;
- the PS1 paths of RPCS3 and PCSX2.

When a search result lands inside one of those repositories (a test program vendored there, say),
the file is not opened; the test program is fetched from its own repository instead.

## Allowed sources

| Source | Used for |
|---|---|
| psx-spx (nocash's PlayStation specifications, the psx-spx.github.io MkDocs edition @ 6eb1dc8, 2026-10-07; a copy in `tools/ref/psx-spx`, gitignored) | everything PlayStation. M1: the CPU, COP0, the i-cache and BCC, the kernel (function tables, control blocks, exception chains, events, threads, heap, strings, printf), interrupts, timers, DMA, GPU ports and display control. M3: the GPU's rendering commands and attributes, the CD-ROM controller ("CDROM Drive": registers, commands, responses, timings, sector buffer) and the kernel's file functions. M6: the SPU (all of "Sound Processing Unit": registers, ADPCM, the interpolation table, envelopes, noise, reverb and its resampler, transfers, interrupt, the internal RAM timing), "CDROM XA Audio ADPCM Compression" (decode, filters, the zigzag tables) and the CD audio commands and ATV/ADPCTL registers. The two tables are copied from psx-spx by script and checked against psx-spx's own sums. M0: memory map, BIOS RAM map and header fields, PS-X EXE header, SYSTEM.CNF, A(43h) Exec / A(51h) LoadExec register state, the TCB / EVENT / STACK defaults, CD sector encoding, CUE/BIN layout |
| ECMA-119 (ISO 9660), ECMA-130 (CD sector format) | the disc filesystem and sector headers (`disc/iso9660.rs`, `disc/mod.rs`) |
| The MIPS R3000A / R3000 manuals (LSI LR33300, IDT R3051 family) | the CPU and COP0 (from M1) |
| JaCzekanski/ps1-tests (MIT): the release build-158 EXEs, its README and test sources (`tools/ref/ps1-tests-src`, gitignored) | test programs and their hardware-recorded `psx.log` / `vram.png` results. Its author also wrote Avocado: only the ps1-tests repository is ever read, never Avocado |
| PSn00bSDK v0.24 (Lameguy64, release zips SHA-256 pinned in `scripts/rom-toolchain-pin.txt`): libpsn00b (MPL-2.0) headers and docs, the mipsel GCC 12.3 toolchain (GPLv3) | building Fig's own test EXEs (`tests/roms/`, MIT) only. The built EXEs are committed in `tests/roms/bin` (ours, MIT, linking libpsn00b unmodified). Nothing of it is linked into Fig; the EXEs link libpsn00b unmodified (MPL-2.0 permits that in an MIT program). Its headers are read for the SDK's API, never as a model for the kernel, which follows psx-spx |
| X.Org font-misc-misc 1.1.3, `k14.bdf` (SHA-256 `b543015985a367edf09404a564b16058bf739ee035110e70505da91f482f7514`; the tarball's in `scripts/krom-pin.txt`). Its licence, verbatim from the package's `COPYING` and the font's `COPYRIGHT` property: "Public domain font.  Share and enjoy." | the glyphs of Fig's BIOS character sets (`fig-core/src/kernel/krom.bin`, built by `scripts/make-krom.py`): the JIS X 0208 non-kanji and level 1 kanji that B(51h) Krom2RawAdd returns. The glyphs are the original X11 bitmap art of k14, not Sony's ROM font, which Fig never uses; psx-spx gives only the sets' code ranges, addresses and the 16x15 cell |
| SingleStepTests/r3000 (MIT, pinned 51e2274, `scripts/sst-pin.txt`) | expected per-instruction results (M1). Generated data (from ares, per its README); Fig reads the test files, never that emulator's code |

## Observed from test programs (hardware results)

Where psx-spx is silent, the ps1-tests programs' hardware-recorded logs settle behaviour:
- **cpu/cop:** SWC0 with SR.CU0 clear raises Coprocessor Unusable in kernel mode too (as psx-spx
  says for BC0F/BC0T); a COP0 command other than RFE and the TLB ones does nothing.
- **cpu/code-in-io:** instruction fetch from I/O: the SPU and DMA registers execute (the fetch
  reads the register), the interrupt controller (1F801070h) and the MDEC (1F801820h) raise IBE,
  as does the scratchpad (psx-spx).
- **cpu/access-time:** the kernel's printf takes a flag after the width ("%2-d").
- **gpu/triangle** (exact on every pixel): polygon attributes interpolate from the first vertex
  with gradients truncated toward zero to 12 fractional bits, plus half a unit.
- **gpu/lines**: a DDA along the longer axis; X positions step (16.16, truncated) from just
  under half a pixel and Y positions (rounded away from zero) from half a pixel, so at an exact
  tie X rounds down and Y up; colours step like polygon gradients.
- **gpu/texture-flip**: an X-flipped rectangle row starts one texel right of U (seen with U = 0);
  Y flips start at V.
- **M7 timing, observed and fitted to the test programs** (psx-spx gives the rules, not the
  numbers; each fit is in COMPAT with its test and residual):
  - cpu/access-time: a load costs 3 + units x (Read Delay + 1) + the gaps between units, RAM
    5, internal registers 3;
  - dma/chain-looping: a queued RAM store takes 8 cycles to drain (the no-DMA loop);
  - dma/chopping: a SyncMode 1 block's gap of 10 and 2 refresh cycles per 16 words, a chopping
    window's 6, and the CPU window capped at 32 cycles per DMA word;
  - cdrom/timing: Init's second response (476,300) and a seek's fixed part (330,000).
  - gpu/bandwidth: drawing time per pixel by mode (flat, semi-transparent, textured, 15-bit
    textured, fill, VRAM copy) and VRAM-to-CPU DMA at 1.5 cycles a word.
- **gpu/vram-to-vram-overlap**: copies read each row whole before writing it, top to bottom.
- **gpu/clut-cache**: the CLUT cache reloads on a new CLUT position, on 8-bit after a 4-bit
  load, and after GP0(01h); VRAM writes under it do not reach it.
- **gte/test-all** (test 51, RTPS sf=0 lm=1, and test 72): IR1-3 saturate from the 32-bit MAC
  register value, the 44-bit sum truncated, not from the wider sum. TRY*1000h of about -1.95e12
  has positive low 32 bits, and hardware gives IR2 = 7FFFh.
- **cpu/io-access-bitwidth**: DICR (1F8010F4h) does not store bit 6, though psx-spx lists bits
  0-6 as the per-channel completion-interrupt controls: 12345678h written reads back 00340038h,
  78h reads 38h (`dma::tests::dicr_does_not_store_bit_6`).
- **gpu/gp0-e1**: without GP1(09h) bit 0, GP0(E1h) and textured-polygon pages store bit 11 as 0.
- **mdec/4bit, mdec/8bit, mdec/frame** (psx-spx: "the results aren't perfect", its IDCT
  rounding "or so?", its YUV fixed point "unknown"):
  - a block that defines blk[63] ends there with no end code (psx-spx says EOB isn't required;
    the 4bit/8bit heart block has 64 halfwords);
  - 4-bit output is each 8-bit value rounded to 4 bits and saturated, (v+8)>>4, not v>>4 (the
    same block in both programs: C9h comes out as Dh);
  - the IDCT through the matrix's upper 13 bits: the first pass truncated to 11 bits, the
    second rounded at 15. That's the best of a search over shifts, roundings, orientations and
    intermediate clamps against mdec/8bit: 54 of 64 bytes exact, the rest ±1. Not exact, and
    recorded as such in COMPAT;
  - YUV to RGB keeps its fraction, and each depth rounds once: 24-bit to 8 bits, 15-bit
    straight to 5 bits. Truncating either leaves the frame biased low (15-bit: 87% of pixels
    one step dark before, 88% exact after).
- **mdec/step-by-step-log** (its hardware psx.log only, 2026-10-14): the input FIFO reports
  full while decoded data waits unread, and output then comes out a block at a time: the
  decoder does not run ahead of the reader. Fig's output holds one macroblock and the next one
  decodes after it is read (`mdec.rs`). The decode time itself (`mdec::BLOCK_CYCLES`, 256 a
  block) is an estimate between two bounds, not a measurement: in testing, movies that upload
  one slice while the next decodes tear below ~50, and 9,000 macroblocks a second (a 320x240 movie at 30 fps) caps it at 626 (COMPAT "MDEC timing").

- **spu/memory-transfer** (its main.cpp read for the measurement): SyncMode 1 DMA4 lets the CPU
  run between blocks and takes 1024 bytes in 1,638-18,022 cycles on hardware (the test's window
  around 16 cycles per byte). Fig takes 64 cycles per word, which psx-spx's "SPU Internal State
  Machine" gives: one spare RAM slot per voice per sample, 24 halfwords per 768 cycles.

## Third-party crates

`fig-core` has no dependencies by default; its `savestate` feature adds serde and bincode.
Direct dependencies:

| Crate | Licence | Where |
|---|---|---|
| serde 1 | MIT OR Apache-2.0 | fig-core (savestate), fig-test |
| bincode 1.3 | MIT | fig-core (savestate) |
| anyhow 1, clap 4, toml 1, png 0.18 | MIT OR Apache-2.0 | fig-test, fig-frontend |
| xxhash-rust 0.8 (xxh3) | BSL-1.0 | fig-test (frame hashes) |
| sha1_smol 1 | BSD-3-Clause | fig-test (dev: disc sha1 checks) |
| basket-app, basket-ui, basket-build (fruit-basket v0.6.0) | MIT (our own) | fig-frontend |
| chd 0.3.4 (chd-rs) | BSD-3-Clause | fig-test (`chd.rs`, behind `SectorSource`), so fig-frontend too |

The transitive set (through basket's window, audio and input crates) is all permissive:
MIT / Apache-2.0 / Zlib / ISC / BSD / BSL / Unlicense, plus `option-ext` (MPL-2.0, through
`dirs`, unmodified). chd's own (M8, all pure Rust): claxon (Apache-2.0), lzma-rs-perf-exp,
ruzstd, twox-hash, simd-adler32 (MIT), flate2 with miniz_oxide and zlib-rs (MIT / Apache-2.0 /
Zlib), bitreader, arrayvec, crc, num-traits, num-derive, text_io (MIT OR Apache-2.0),
byteorder (Unlicense OR MIT). fig-core and fig-ffi (the mobile build) do not link it.

CHD layout (frames of 2352 + 96 bytes, tracks padded to four frames, `CHT2`/`CHTR` track
metadata, pregaps stored when `PGTYPE` starts with `V`, audio big-endian, the v5 header and its
uncompressed map) is taken from the chd crate's source, which is a decoder: Fig's test-only
writer (`chd_from_disc`) lays files out the way that reader expects. No MAME/chdman source was
read.

Seen while running the own EXEs (not sought): PSn00bSDK's ResetGraph prints its interrupt
setup ("ResetGraph:itb=...") and calls B(5Bh) ChangeClearPAD.

## Exposures

None known (2026-10-07, M2).
