# Compatibility

Every test program and title checked, with its result. Each failure states its cause. Goldens
live in `tests/golden.toml` (test programs) and `tests/compat.toml` (titles, with xxh3 frame
checkpoints); a golden is pinned only after its PNG has been reviewed.

**Summary (2026-10-07, M2):** Fig's own kernel and hello EXEs pass all their self-checks on the
HLE kernel (80 and 5), and hello renders its screen. The ps1-tests DMA and timer programs run to
the end: otc-test passes (its log predates the binary; rule below), and the remaining
differences are cycle timing (M7) and SPU DMA (M6).

**Summary (2026-10-07, M1):** the R3000A interpreter passes all 55,000 R3000 SingleStepTests
(one psx-spx field rule, below), and ps1-tests cpu/cop and cpu/code-in-io print exactly their
hardware logs on Fig's HLE kernel (exception chains, TCBs, printf).

**Summary (2026-10-07, M0):** direct boot works for bare PS-X EXEs and for all nine exit discs
(cue/bin, single- and multi-file, CD-DA tracks parsed): SYSTEM.CNF read, the boot file found in
ISO9660 and loaded, entry registers set as Exec does. Nothing executes yet (the CPU is M1).

## Boot (M0)

| Image | Result | Notes |
|---|---|---|
| ps1-tests `cpu/cop/cop.exe` | BOOT | entry 80011BF8h, text 3800h at 80010000h byte for byte, GP 0, SP = FP = 801FFF00h (header stack base 0), r4 = 1, r5 = 0 |
| ps1-tests `gpu/triangle/triangle.exe` | BOOT | entry 80010E94h, text 2800h |
| ps1-tests `gte/test-all/test-all.exe` | BOOT | entry 80011898h, text A3800h |
| synthetic discs (`disc::testdisc`) | BOOT | SYSTEM.CNF with an argument (copied to 00000180h), STACK replacing the header's; a disc without SYSTEM.CNF boots PSX.EXE |

## CPU (M1)

| Test | Result | Notes |
|---|---|---|
| SingleStepTests/r3000 (pinned 51e2274), all 55 files x 1000 | PASS | 55,000 / 55,000. Every field compared: r0-r31, HI, LO, PC, the branch delay state (target, in slot, taken), the load delay (register, value), EPC, TAR, CAUSE, and the bytes stored. One field rule, below |
| ps1-tests cpu/cop | PASS | psx.log matched exactly (17 passes + Done). Taught: SWC0 raises CpU with CU0 clear even in kernel mode; an unknown COP0 command (`cop0 1Fh`) does nothing |
| ps1-tests cpu/code-in-io | PASS | psx.log matched exactly. Taught: code runs from the SPU and DMA registers; the interrupt controller, the MDEC and the scratchpad raise IBE |
| ps1-tests cpu/io-access-bitwidth | PASS (M4) | under the bitwidth rule (below). Fixed for it, from psx-spx: CD-ROM (DEV5, 8-bit SBUS) wide accesses are one byte access per byte at the same register unless DEV5's Auto Increment bit 13 is set; SIO0 MR keeps bits 0-5 and 8; SIO1 is register storage (MR bits 0-7, CR bit 6 resets, word stores CROP to 16 bits, 1F80105Ch reads "X ROR 8 AND 1F1Fh OR C0C0h"); DICR does not store bit 6 (observed, CLEAN-ROOM); the kernel printf prints `%#x` of 0 as "0" |
| ps1-tests cpu/access-time | M7: matches within 1 cycle but one cell | no assertions upstream ("manually compare"); see "Access timing (M7)" for the table. Open: SPUCNT 32-bit (an unaligned LWL+LWR pair), 78 for 38.94 |

## Kernel and system (M2)

| Test | Result | Notes |
|---|---|---|
| own `kernel` (tests/roms/kernel) | PASS | 80/80 self-checks and expected.txt (printf line included) |
| own `hello` (tests/roms/hello) | PASS | 5/5 self-checks (VRAM readback over DMA2, fill colour, GPUSTAT). Screen golden frame 60, xxh3 b915bf6f035c6221, reviewed and pinned (`tests/golden.toml`, `docs/screenshots/golden/hello-screen.png`) |
| ps1-tests dma/otc-test | PASS | under the stale-log rule (below): its reference psx.log predates build-158's binary, which runs two more tests (testOtcBigTransfer, testOtcControlBitsAfterTransferWithChopping); Fig passes both |
| ps1-tests gte/test-all | PASS (M4, GTE pulled forward) | all 1150 (50 register, 1100 command tests), under the stale-log rule (below): the build's tests.c at HEAD prints `printf("Total tests: %d
", TEST_COUNT)` after "Failed tests", a line its psx.log lacks, so the log predates the build. Exactly one extra line, "Total tests: 1150", asserted at 1 |
| ps1-tests gte-fuzz | PASS (M4) | START (fuzz valid commands, seed C0FFEEh, 50 samples): all 150,625 lines of its shipped `gte_valid_0xc0ffee_50.log` exact, in order. The README says the program "can be used to verify against real console" but does not state the log was recorded on hardware; if it came from an emulator it is a consistency check, not ground truth, and test-all and psx-spx win on any conflict |
| ps1-tests dma/dpcr | PASS (M6) | its psx.log exact, with SPU DMA (channel 4): reads complete with DMA4 enabled in DPCR and time out with it disabled, at either priority |
| ps1-tests spu/memory-transfer | PASS (M6) | all nine tests, under the stale-log rule (below): its psx.log lists seven, and build-158's binary also runs testDMAWriteToRamSyncMode0 and testDMAReadToRamSyncMode0; Fig passes both. The DMA timing tests take SyncMode 1 at 64 cycles per word (CLEAN-ROOM) |
| ps1-tests spu/ram-sandbox, stereo, test, toolbox | no reference | interactive tools without a psx.log; spu/playback ships only a README |
| ps1-tests dma/chain-looping | M7: behaviour matches, timing open | a looping list now runs until the CPU stops it, with the CPU working between nodes: finished = false, irq = false for both looping chains, as on hardware (M6 stopped it with Brent's cycle detection and reported finished). The work under a looping list takes 20,552 cycles (hardware 25,632; with no DMA 16,056 for 16,040). See "DMA timing (M7)" |
| ps1-tests dma/chopping | M7: mean error 1.0% | all 130 rows within 4% of hardware but two (-9.8%, -11.0%). See "DMA timing (M7)" |
| ps1-tests cdrom/timing | M7: measured | needs a disc: run inside `fig-make-test-disc OUTDIR timing.exe` with the data track padded past sector 116 (it reads 100 sectors from 00:02:16). See "CD-ROM timing (M7)" |
| ps1-tests timers | M7: recorded on a PAL console | runs every mode. **Its psx.log comes from a PAL console**, so its frame-delay and sync-mode rows are not Fig bugs (see "Access timing (M7)"). System-clock delays read 1013 for hardware's 1011 (M6: 1015) |

**Stale-log rule** (`check_stale_log`, dma/otc-test and gte/test-all, each ruled
2026-10-07; spu/memory-transfer ruled the same day: its two SyncMode0 tests, count 2). The whole psx.log must appear in the TTY as an in-order subsequence;
the only other lines allowed between its first and last line are the named extras, each once,
with the count asserted (otc-test: the two named tests reporting pass, 2; gte/test-all: "Total
tests: 1150", 1). Any other extra line, or a FAIL anywhere, fails.

**Bitwidth rule** (`cpu_io_access_bitwidth`; ruled 2026-10-07). Every line
of the log, headers and CRASH cells included, must match exactly, except:
- not applicable, 6 lines (count asserted): the three BIOS lines read Sony's first BIOS opcode
  (3C080013h at BFC00000h), which Fig's window never holds; the three EXPANSION3 lines
  (1FA00000h, DEV1) read bus residue with no device attached (hardware: FF785678h, FF785678h,
  FF341234h; FF78h, 7F78h; 78h; Fig: open bus FFh), psx-spx "I/O Map": DEV1 "Not used by BIOS
  or any PSX games";
- low 16 bits only, 6 cells (count asserted): the 32-bit reads of the 16-bit I_MASK and
  T0_TARGET, whose upper halves are residue (hardware 1234h, and 3C04h, an opcode fetch, after
  the word store to T0_TARGET). psx-spx "Unpredictable Things": 32bit reads of a lone 16bit port
  "often return garbage in the unused 16bits"; its "Partial-Word Writes" capture saw a different
  echo for I_MASK (BF800xxxh), so the value is not deterministic.
- bit 31 masked, 3 cells (count asserted; ruled 2026-10-08, M7): the 32-bit
  GPUSTAT reads. psx-spx "GPU Status Register": "in 240-lines mode, the bit changes per
  scanline", so it records which line each read landed on. The row matched before M7 by timing
  luck, and M7's access costs moved the reads onto odd lines. Every other bit stays exact.

## Access timing (M7)

CPU reads of bus devices are timed from each device's Delay/Size register and COM_DELAY
(psx-spx "Memory Control"; `System::dev_read_cycles`), at the values the BIOS sets (Fig's
direct boot holds them from power-on). An access is a number of units (one per byte on an
8-bit device, per halfword on a 16-bit one), each a strobe of Read Delay + 1 cycles. Between
units the gap is COM0 + 1 with the recovery period, else 1, plus COM2 with the floating period.
A load costs 3 + units x strobe + gaps in all. That total is a fit to cpu/access-time on
hardware: psx-spx gives the waveforms but not the CPU's own overhead. RAM is 5 cycles a load,
the internal registers 3, the scratchpad 1. Instruction fetches are unchanged (RAM 5, BIOS 23).

**The write queue** (`fig-core/src/wq.rs`; psx-spx "Memory Map", "Write queue"). Four words,
written out in order, and the CPU goes on after a store. A read of a word still in the queue
waits until it is written. A fifth store waits for the oldest. Any KSEG1 access (load, store or
fetch) waits for the queue to empty. Only the timing is modelled: a store takes effect when it is
issued. How long each entry takes:
- **RAM: 8 cycles.** This is a fit, with no measurement behind it: ps1-tests dma/chain-looping's
  no-DMA loop (a volatile load and store of one word, 7 instructions) takes 16,040 cycles for
  1000 passes on hardware. Fig: 16,056 (M6 13,064; with the M7 read costs and no queue,
  11,064).
- **Devices:** the read formula with Write Delay, and the hold period (COM1) in place of the
  floating period. Unmeasured.
- **Internal registers:** 3. Unmeasured.

cpu/access-time, cycles a load (8 / 16 / 32-bit), Fig against hardware:

| Segment | Fig M7 | Hardware | Fig M6 |
|---|---|---|---|
| RAM | 5.1 / 5.1 / 5.17 | 5.21 / 5.3 / 5.14 | 7.1 / 7.1 / 7.17 |
| BIOS (DEV2, 0013243Fh) | 7.33 / 13.17 / 25.1 | 7.6 / 12.94 / 24.94 | 27.33 / 27.17 / 27.1 |
| scratchpad | 0.99 / 0.99 / 0.99 | 1.5 / 1.1 / 0.94 | 0.99 / 0.99 / 0.99 |
| expansion 1 (DEV0, 0013243Fh) | 7.1 / 13.1 / 25.17 | 6.94 / 13.7 / 25.7 | 7.1 / 7.1 / 7.17 |
| expansion 2 (DEV8, 00070777h) | 11.16 / 26.0 / 56.0 | 10.99 / 25.99 / 55.98 | 7.16 / 7.0 / 7.0 |
| expansion 3 (DEV1, 00003022h) | 6.37 / 6.1 / 10.17 | 6.7 / 6.1 / 9.95 | 7.37 / 7.1 / 7.17 |
| internal registers (DMA, pads, SIO, RAM_SIZE, I_STAT, timers, GPU, MDEC) | 3.0-3.24 | 2.92-3.8 | 5.0-5.24 |
| CD-ROM (DEV5, 00020843h) | 8.0 / 14.0 / 26.0 | 8.0 / 14.0 / 25.93 | 9.0 / 9.0 / 5.0 |
| SPU (DEV4, 200931E1h) | 18.16 / 18.0 / **78.16** | 17.99 / 17.99 / 38.94 | 5.16 / 5.0 / 10.16 |
| cache control | 1.1 / 1.17 / 1.1 | 0.95 / 1.9 / 1.9 | 1.1 / 1.17 / 1.1 |

**Open: SPUCNT 32-bit.** 1F801DAAh is not word-aligned, so the test's 32-bit read compiles to
LWL + LWR. Fig makes each a full word read of the SPU (2 x 39). Hardware's 38.94 suggests the
bus moves only the bytes each instruction needs, but two halfword reads would be 36, and
nothing documents it, so it is not modelled.

**The timers log is a PAL console's.** ps1-tests timers prints a frame delay as (elapsed mod
65536) + 65535. Hardware's 112.5k (system clock) and 71,410 (clock/8) both give an elapsed
frame of 571,288 cycles, 263 lines x 2172.3: psx-spx's "NTSC mode on a PAL console". Fig is
an NTSC console (566,107 cycles, so 107,3xx and 70,759). The dot-clock row (112,030 against
Fig's 111,194) fits the PAL video clock too. The sync-mode rows depend on each read's phase
against HBlank on that console, so they are not compared row for row. The clock-independent
rows: a 1000-cycle delay reads 1013 (hardware 1011; M6 1015), 5000 reads 5013 (5011).

## Checkpoint differences from the M7 timing (not bugs)

The M7 timing moved 45 compat shots (re-recorded on m7-timing, reviewed
2026-10-08). Every scripted route reaches the same scenes as v0.1.1, but the game state along
the way differs where the games' own timing decides it. These are expected, not regressions:
- **sotn-save:** Alucard has 11 hearts instead of 15 from the Death scene (30300) on, and the
  file select shows different gold (50 in v0.1.1, 0 now): the route's fights play out a little
  differently.
- **ff7-battle:** the results screen reads EXP 642 and level 7 (v0.1.1: 610, level 6), and the
  fight runs longer, so mp-defeated and victory moved to 14800 and 15200.
- **ff7-disc2:** the "insert disc 1" artwork differs; the game picks it.
- **mgs-disc1:** the Konami logo at 300 is a darker point of its fade; at 3600 the
  "nuclear weapons disposal facility" subtitle is already up.
- **tekken3:** Arcade picks the opponent itself: Jin now (Nina in M6), who wins.

## DMA timing (M7)

Three kinds of transfer now run a unit at a time, in time with the CPU: GPU SyncMode 1 (a
block per unit), GPU SyncMode 2 (a list node per unit), and SyncMode 0 with chopping on any
channel (a DMA window per unit). Each unit holds the bus, then leaves a gap. psx-spx "CPU
Operation during DMA": the CPU runs from the i-cache, the scratchpad and the write queue while
the DMA has the bus, and its RAM, BIOS and I/O reads wait for a gap they fit in. A read
longer than the gap after a block or node goes anyway, and the next unit waits for it (a
looping list never ends, so the CPU must get through). Chopping windows keep their time. The
other transfers move at once with the CPU held, as before (about 17 cycles per 16 words).

The costs are fitted to dma/chopping (DMA2, 2048 words); psx-spx gives the rules, not the
numbers:
- a SyncMode 1 block holds the bus for its words plus 2 cycles per 16 words, then leaves a
  gap of 10;
- a chopping window holds it for its words (at the channel's rate) + 6, plus a cycle per 16
  words, then leaves the CPU window: 1 << N cycles, at most 32 cycles per word of the DMA
  window (hardware: DMA window 1 with CPU windows 32, 64 and 128 all take 39-40 cycles a
  word);
- a list node holds it for its words plus refresh, then leaves a gap of 6.

dma/chopping, Fig against hardware: mean error 1.03% over 130 rows. The outliers are DMA
window 1 / CPU window 2 (-9.8%) and DMA window 2 / CPU window 1 (-11.0%); in both, hardware
sits off its own trend.

**Open: the list-node cost.** Under a looping list, chain-looping's CPU work takes 25,632
cycles on hardware; Fig takes 20,552 with a gap of 6. The result swings with the gap (16,016
to 20,552 for gaps of 2 to 12), because the loop phase-locks with the 16-cycle pass. The
hypothesis: the write queue's drains also wait for the DMA on hardware, and Fig's queue drains
regardless, so each pass loses less. Not pursued further in M7 (one data point).

Tekken 3's KO scene builds such a looping list (frames 2704-2713 of `tekken3-fight.toml`).
M6 stopped it with Brent's cycle detection. It now runs until the game stops it, at 222 fps for
the whole fight script. Brent's stop remains only for lists on channels other than the GPU,
which still move at once.

## CD-ROM timing (M7)

psx-spx "CDROM - Response Timings" gives the first responses, GetID, Pause, Stop and the sector
rate; seek and spin-up times are "still unknown". ps1-tests cdrom/timing measures them on
hardware. Its `measure()` counts in 8-cycle units with one overflow, so spans past about 1.05M
cycles read modulo 524,288. Unwrapped, its Pause completes match psx-spx's "about 5 sectors",
which Fig keeps. Fig against hardware (averages):

| | Fig M7 | Hardware | Fig M6 |
|---|---|---|---|
| first responses | 50,472 (psx-spx's Nop average) | 34k-58k by command | the same |
| Init complete | 476,142 | 476,300 (138k..601k) | 80,956 |
| sector, single / double | 451,100 / 225,543 (psx-spx's exact 930h/4/44100) | 446,1xx / 222,2xx | the same |
| first sector after Setloc + ReadN, single | 787,560 | 784k (668k..984k) | 472,312 |
| first sector, double | 561,760 | 865k (554k..1,024k) | 251,768 |

**Fitted:** Init's second response (476,300), and a seek's fixed part (330,000 cycles, M6:
20,000). The distance part (60 cycles a sector) and the spin-up (half a second with the motor
off) are still guesses. This is a fit to one seek distance (100 sectors back), read without the
wrap.

**Open:** the double-speed first sector. Each double-speed run follows a Setmode from single to
double, so it probably includes a speed change that psx-spx does not time. The drive's sector
rate on that console is 1.2% faster than psx-spx's exact figure (psx-spx's own measured average
is 0.2% faster); Fig keeps the exact one, which CD-DA and XA streaming need.

## GPU drawing time (M7)

The GPU now takes time to draw. Each pixel inside the drawing area adds its mode's cost; fills
and VRAM-to-VRAM copies add theirs per pixel (`gpu::draw_cost`). The total becomes a busy time
after each GP0 word, from the CPU or from a DMA unit. While it runs, GPUSTAT bit 26 (ready for
a command) and bit 28 (ready for a DMA block, and with it DMA direction 2's request, bit 25)
read 0, and a GPU list node waits for the node before it to be drawn. Commands still take
effect when they arrive; only the timing waits. psx-spx: "GPU polygon rendering time is
unknown".

Costs per pixel, in CPU cycles, fitted to gpu/bandwidth (320x240 primitives, 400 of each):
flat 0.535, semi-transparent 0.81, textured 1.06 (4-bit; semi-transparent or not), a 15-bit
texture 2.80, fill 0.085, VRAM-to-VRAM copy 1.34. A VRAM-to-CPU DMA block costs 1.5 cycles a
word, not 1.

| Row | Hardware (hblanks) | Fig M7 | Fig M6 |
|---|---|---|---|
| vramToCpu | 15,770 | 16,124 | 12,556 |
| cpuToVram | 12,195 | 12,553 | 12,554 |
| vramToVram | 19,132 | 19,162 | 43 |
| FillScreen GP0(2) | 1,216 | 1,276 | 67 |
| Rectangle | 7,603 | 7,700 | 70 |
| Rectangle (semitransparent) | 11,455 | 11,626 | 71 |
| Rectangle textured | 15,138 | 15,195 | 71 |
| Polygon quad | 7,727 | 7,713 | 81 |
| Polygon quad (semi) | 11,648 | 11,638 | 83 |
| Polygon quad textured | 39,938 | 40,012 | 55 |
| Polygon quad (1/4 off screen) | 5,845 | 5,804 | 82 |
| Polygon quad (1/2 off screen) | 3,968 | 3,895 | 82 |

Unmeasured, so not modelled: per-primitive setup time, Gouraud shading (costs as flat),
8-bit textures (cost as 4-bit), lines (cost per pixel like polygons), and the texture cache's
dependence on the UV pattern (the 15-bit row is one stretched quad).

**Not modelled: SIO1 1F80105Ch's 8080h variant.** psx-spx: the internal register reads "X ROR 8
eventually ANDed with 1F1Fh and ORed with C0C0h or 8080h (depending on the character length in
MR)". Fig always ORs C0C0h (what cpu/io-access-bitwidth reads); the 8080h case, and which lengths
select it, is unverified.

**Own-EXE rule** (`own_*` in `fig-test/tests/test_programs.rs`; the EXEs are committed in
`tests/roms/bin`, checked against their sources by `own_roms_are_current`). The EXE's `expected.txt` lines
must appear in the TTY in order (its "ok - " lines may come between them), and no TTY line may
start with "FAIL".

**SST field rule (CE).** On an exception other than coprocessor unusable, the data (generated by
ares) writes the opcode's bits 26-27 into CAUSE.CE; psx-spx: "Other exceptions leave it
unchanged". For those cases the expected CAUSE has its CE bits replaced by the initial CE, and
every other field, all registers and memory and the rest of CAUSE, is compared as usual. It is a
field mask, not a case skip: 4150 cases, asserted.

**SST harness note.** CAUSE bit 10 follows the interrupt controller's line in Fig (psx-spx: it is
not a latch). The flat test bus therefore reports each case's own initial bit 10 as the line;
SR is 0 in every case, so it never raises an interrupt.

**Test-program log rule** (`fig-test/tests/test_programs.rs`). A leading "% " (some logs' capture
prefix), trailing spaces and empty lines are dropped from both texts, and Fig's own `[fig]` notes
from the TTY; the psx.log lines must then appear in the TTY as one contiguous run, in order.

## GPU (M3)

`fig-test/tests/gpu.rs` runs each program 120 frames and compares all of VRAM (1024x512,
15-bit; the dumps carry no mask bit) with the hardware dump, pixel for pixel.

| Test | Result | Notes |
|---|---|---|
| ps1-tests gpu/triangle | PASS | VRAM exact: gouraud triangles, dithered and not |
| ps1-tests gpu/quad | PASS | VRAM exact |
| ps1-tests gpu/rectangles | PASS | VRAM exact |
| ps1-tests gpu/clipping | PASS | VRAM exact |
| ps1-tests gpu/uv-interpolation | PASS | VRAM exact |
| ps1-tests gpu/texture-flip | PASS | VRAM exact (rectangle X/Y flip) |
| ps1-tests gpu/texture-overflow | PASS | VRAM exact |
| ps1-tests gpu/clut-cache | PASS | VRAM exact (CLUT cache, GP0(01h) invalidation, 4/8-bit reloads) |
| ps1-tests gpu/vram-to-vram-overlap | PASS | VRAM exact (overlapping copies) |
| ps1-tests gpu/gp0-e1 | PASS | psx.log (GP1(09h) gating E1 bit 11) |
| ps1-tests gpu/mask-bit | PASS | psx.log |
| ps1-tests gpu/transparency | PASS | under its rule (agreed 2026-10-07): the drawn 320x240 equals the dump (all four blend modes) and the rest of Fig's VRAM is black. The program clears all of VRAM first (clearScreenColor's four fills, 512x256 three times and 3F1h->400h wide once, all survive GP0(02h)'s size masking; `gpu::tests::fill_masking`), yet the dump is white outside 320x240: it was not taken from this program's state (perhaps an older build whose single 1024x512 clear masked to nothing) |
| ps1-tests gpu/lines | PASS | under its rule (agreed 2026-10-07): exact except 64 masked pixels, the last segment of each gouraud polyline, whose end colour the program never sets (`setRGB2` twice, no `setRGB3`), so it comes from the stack. The mask is the two 32-pixel diagonals from (150,140) and (210,140), count asserted |
| ps1-tests gpu/bandwidth | M7: all rows within 5% | draw timings within 2% but FillScreen (+4.9%), cpuToVram (+2.9%) and vramToCpu (+2.2%). M6 drew in zero time (43-83 hblanks for 1,216-39,938). See "GPU drawing time (M7)" |
| ps1-tests gpu/benchmark | M4 | renders the scene like the reference screenshot (text aside: its frame times); interactive, needs the pad |
| ps1-tests gpu/version-detect | runs | reports GPU version 2 (no reference) |
| ps1-tests gpu/animated-triangle | runs | no reference |

## MDEC (M5)

`fig-core/src/mdec.rs`, from psx-spx "Macroblock Decoder", decodes each block as its data
arrives (a colour macroblock whole after Y4), with DREQ-gated SyncMode 1 on DMA0/DMA1; since
2026-10-14 the output is timed (MDEC timing, below).
The decode is not bit-exact: psx-spx says the hardware IDCT "results aren't perfect" next to
its own formula, and gives the YUV fixed point as "unknown". The rules found are in CLEAN-ROOM.
The gate (`fig-test/tests/mdec.rs`, ruled 2026-10-07) is the first
non-exact one, so it ratchets: its floors are `fig_core::mdec::gate`, raised whenever the
decode improves and never lowered without a ruling, and each test prints its measurements.

| Program | Gate | Measured at the ruling |
|---|---|---|
| ps1-tests mdec/4bit | the decoded bytes and VRAM exact | 32/32 bytes, 0 pixels. The other psx.log lines are from an older build (it prints `blockSize=0x8`; the build-158 EXE and source use 20h, so its 8-word read is 0 blocks, i.e. 10000h, and times out, on hardware too): not compared |
| ps1-tests mdec/8bit | every byte within 1, at least `BIT8_EXACT_BYTES` exact; at most `BIT8_VRAM_DIFFERING` VRAM pixels differ, each by one 5-bit step | 54/64 exact; 2 pixels |
| ps1-tests mdec/frame 15-bit, DMA build | every pixel within one step in each channel; exact share at least `FRAME15_DMA_EXACT_BP` | 67,548 / 76,800 pixels exact (87.95%) |
| ps1-tests mdec/frame 15-bit, PIO build | the same over x < 304; floor `FRAME15_PIO_EXACT_BP` | 64,104 / 72,960 (87.86%). The last 16-pixel stripe is never written: the source waits for "out FIFO not empty" after every word, the last one included, and step-by-step-log shows hardware's FIFO empty there too (status `8604FFFFh`). The shared dump is the DMA build's |
| ps1-tests mdec/frame 24-bit, DMA build | bytes exact, within 1 and within 3 at least `FRAME24_EXACT_BP`, `_WITHIN1_BP`, `_WITHIN3_BP`; worst at most `FRAME24_WORST` | 68.96%, 95.06%, 99.99%; worst 7 |
| ps1-tests mdec/frame 24-bit, PIO build | not comparable | its reader logs "Swizzling for colorDepth 24 not implemented" and copies the 8x8 block order as is, so on hardware too its picture is not the dump's |
| ps1-tests mdec/step-by-step-log | M7: analysed, open | the status register at every step depends on FIFO depths and decode times psx-spx does not give. What the hardware log shows (one 15-bit colour macroblock stream, fed and read by the CPU): the decoder starts only once 32 input words are in (the current-block field stays 4 = Cr until then). The input FIFO reports full after 96, 32, 64 and 32 words in successive input phases, as output backs up. Output comes 32 words a block, and the field steps 15 words into a block, then every 32. The data-out request drops 24 words before the FIFO empties. The log has 10 alternating phases; Fig's input FIFO is unbounded and its output holds one macroblock (MDEC timing), so it has 2 (all input, then all output). Matching it means fitting the FIFO depths and decode times to this one log. Games feed the MDEC by DMA with the request handshakes, which Fig follows, so it is left open |
| ps1-tests mdec/movie | runs | no reference |

**The 24-bit fold.** 24-bit pixels are bytes packed into VRAM words, and the dump keeps 15 bits of
each word, so a high byte's bit 7 (the word's bit 15) is unknown. Each word is compared as two
bytes: the low byte's difference as is, and the high byte's 7 bits with the difference taken
modulo 128 into -64..63, so a small step across 7Fh/80h counts as that step and not as ±127.

Floors = the measured values at 13f23c3, confirmed.

### MDEC timing (2026-10-14, FMV tearing)

Reported: movies tore on desktop and mobile in several games (FF9's credits: a lower
rectangle of the picture from another frame, shifted sideways; ordinary play fine). Traced in
FF7's opening movie: the player decodes a whole frame with one MDEC(1) and DMA0, then per 16-
pixel column reads a slice (14 macroblocks, 2,688 words at 24 bits) by DMA1 into **one** RAM
buffer, uploads it with GP0(A0h) and a SyncMode 1 DMA2, and starts DMA1 for the next column into
the same buffer about 1,000 cycles later, while DMA2 is still moving it. Fig decoded instantly
and ran DMA1 at once, so the next slice overwrote the buffer under the upload: the lower part of
each VRAM column came from a column one or two further on (the "other frame, offset" look), and
the right edge from the frame before. Pinned before the fix: `ff7-disc1` reactor (7200) shows it
(the strip at x 304 and the rectangle from y 96).

The fix models what the hardware's order relies on: decoding takes time, and the decoder does
not run ahead of the reader. psx-spx "MDEC I/O Ports" (DREQ1 is set "when a block is
available"), "DMA Channels" (SyncMode 1 moves a block per request; the CPU runs between blocks)
and "DMA Transfer Rates" ("MDEC decompression time is still unknown"); ps1-tests
mdec/step-by-step-log (the input FIFO fills while decoded data waits unread). In Fig a
macroblock's output appears `mdec::BLOCK_CYCLES` (256) per block after its data is complete and
the macroblock before it has been read out; a DMA1 transfer paused on DREQ1 goes on when the
next one is decoded (`System::wait_mdec_out`). Open: the figure is an estimate. FF7 tears at 25
cycles a block and is clean from 50; every checked hash is the same from 50 to 600 (FF7's
opening shots, MGS, SotN); 626 is the most a 320x240 movie at 30 fps allows. BLOCK_CYCLES = 256
is recorded as an estimate inside those bounds, not a measurement. The moved FF7 shots (7) and
bench-m6's FF7 row were re-pinned after the old/new contact sheet was reviewed;
Tekken 3's intro movie (unpinned) tore the same way and is clean now. Regression test:
`system::tests::mdec_out_waits_for_the_decode_so_a_slice_upload_is_not_overwritten` (FF7's
pipeline on two macroblocks; 224 of 256 VRAM pixels torn without the fix). Shipped in v1.0.1;
FF9's credits verified on the disc (Per game, FF9).

**Known divergences (not modelled, on the safe side for movie players):**
- The input FIFO is unbounded: DMA0 and CPU writes are taken at once, and decoded macroblocks
  queue (`Mdec::ready`) while the output is unread. On hardware the input FIFO fills and DMA0
  waits on DREQ0 (step-by-step-log: full after 96, 32, 64, 32 words). A player that times DMA0's
  completion sees it finish early in Fig. No title is known to depend on it.
- A macroblock's decode time starts once all of its blocks' data has arrived, not block by
  block as each block's data lands. This can only make output later than hardware, never
  earlier.

## SPU and CD audio (M6)

`fig-core/src/spu.rs` (the SPU) and `fig-core/src/cdaudio.rs` (the CD-ROM controller's sound
output), from psx-spx "Sound Processing Unit" and "CDROM XA Audio ADPCM Compression". Sound comes
out at 44.1 kHz, one stereo frame per 768 CPU cycles (`Psx::drain_audio`); fig-ffi resamples it
to the ABI's 48 kHz. Covered: 24 voices (SPU-ADPCM, five filters, loop flags, ENDX), the
4-point interpolation table, ADSR and sweep envelopes by psx-spx's envelope formula, pitch
modulation, noise, the reverberator (its formula, left and right on alternate samples, the
39-tap resamplers), CD-DA and XA-ADPCM (4/8-bit, mono/stereo, 37.8/18.9 kHz, zigzag
resampling), ATV0-ATV3 and ADPCTL, Mute/Demute, the capture buffers, manual and DMA4 transfers,
the SPU interrupt (voice reads, transfers, capture writes). Where psx-spx leaves the behaviour
open, Fig chooses (not verified on hardware):
- **Timing.** Key On, Key Off and register writes act at once (the hardware takes 1-2 samples,
  psx-spx "Key On latency"); STATX mirrors ATTR's mode at once (psx-spx: "applied a bit
  delayed"). The SPU runs in batches of 32 samples and before every register access, so an
  interrupt comes within a batch (under 1 ms) of the read that caused it.
- **The voice interrupt** fires when a voice starts a 16-byte block holding the IRQ address
  (psx-spx: unaligned addresses fire unreliably on hardware). Reverb-area accesses do not
  raise it (psx-spx: unknown which do).
- **The mix.** The main volume applies to voices, CD and reverb together (psx-spx's block
  diagram puts them in one main mixer); ATTR bit 14 (mute) silences voices and reverb, not CD
  audio ("Don't care for CD Audio"). The vIIR = -8000h negation bug is not modelled.
- **Zigzag.** psx-spx's tables pass DC at about 0.906 (73E5h-741Dh of 8000h), so XA comes out
  that much quieter than CD-DA at the same volume; Fig's choice: the tables as published (2026-10-07; revisit if the listening pass finds XA quiet). Its
  formula divides each product by 8000h; Fig divides the sum once (psx-spx calls its own
  formula "nearly correct"). 18900 Hz XA feeds each sample to the 37800 Hz resampler twice
  (psx-spx says only that the hardware's 18900 Hz zigzag is "lower-pitch").
- **The SPU-ADPCM shift** 13-15 acts as 9, as for XA (psx-spx: "reportedly same as for CD-XA");
  filters 5-7 act as 4.

**Listening pass (M6 exit, 2026-10-07): met.** The verdict on the three clips: "They sound good".
The clips are 44.1 kHz FLACs from `fig-test --wav`, at the same scripted frames every time:
- `sotn-prologue-f10440-13140.flac`, frames 10440-13140 of `tests/inputs/sotn-save.toml`: the
  prologue's XA music and voices. The game sets ATV to 80h on all four, its mono mix at double
  level, which clips on loud passages as hardware's "incomplete saturation" would.
- `ff7-bombing-mission-f9600-12600.flac`, frames 9600-12600 of `tests/inputs/ff7-opening.toml`:
  the bombing mission's field, SPU-sequenced music.
- `mgs-briefing-f3300-6000.flac`, frames 3300-6000 with no input: the opening briefing's voice
  and music. The thin 9.7-11 kHz rising tone in it was checked in the listening pass and not
  flagged: taken as the game's own.

## DualShock (M6)

`fig_core::sio::Pad` with `dualshock` set (fig-ffi's FB_PAD_DUALSHOCK), from psx-spx
"Configuration Commands" and "Vibration/Rumble Control": config mode (43h), the mode set and
lock (44h), 45h-4Ch's constant and indexed replies, the 4Dh motor map, the old one-motor method
until config mode is first entered, and the motors as host outputs (`Pad::motors`,
`fb_fig_rumble`). The Analog button goes through `Pad::press_analog`, which a game's lock
blocks and which stops and unmaps the motors. A digital pad answers only 42h (the ID and no
/ACK for anything else). Not modelled: the config watchdog (a pad not read for about a second
resets to digital with the motors locked) and the 5Ah byte turning 00h after a player's mode
switch. Unit tests: `sio::tests::the_dualshock_config_protocol_and_rumble`,
`a_digital_pad_has_no_config_mode`. The mobile apps get the sticks and motors through CORE-ABI
v1.3. The desktop player plugs in a DualShock from v0.2.0 (Settings › Controller; F8 is the
Analog button) and, on basket v0.6.0, its sticks (`Gamepads::axes`; in analog mode the left
stick's D-pad fold is taken out of the game's mask) and both motors (`set_rumble_dual`, the large
motor strong, the small weak): not yet checked on a real pad. The headless harness, the bench
and compat keep the digital pad.

## Per game (M8)

One section per title: its status (the launcher's word, as `scripts/site-data.py` publishes it),
the disc (serial, the data file's sha1 from `FIG_ROMS/MANIFEST`, the boot file and entry PC
pinned in `tests/compat.toml`, SYSTEM.CNF's stack), what has been played, its checkpoints in
`tests/compat.toml` (name and frame; every shot reviewed on a contact sheet
before it was pinned), the memory card, and what is known to differ.

**No title has a per-game hack.** Every one runs on the same core with no game-code switch:
nothing in fig-core compares a serial, a title or a game's code bytes (the serials in its source
are test fixtures). The behaviours a game first needed are general rules, listed in their own
sections and named here (the kernel patch decoys, the card driver's open points, the kernel
following a game's own PCB). Runs start from power-on (direct boot, Fig's HLE kernel, no BIOS)
with the core's digital pad, as the headless harness and the bench always use.

### Castlevania: Symphony of the Night (USA)

SLUS-00067, sha1 f967119e006695a59a6442237f9fc7c7811cf7bf (track 1). `SLUS_000.67;1` (BOOT
without a backslash), entry 80010DFCh, stack 801FFF00h; two files, data and CD-DA. **In-game.**
- `sotn`, no input: the Konami logo movie, `/LOGO15XA.STR` (MDEC and XA, interleaved Form2,
  read in mode C0h; logo-rocks 500, logo-letters 700, logo-mark 850), then the title (1200).
- `sotn-save` (`sotn-save.toml`, the M4 exit): the prologue won (prologue-hydro-storm 10950),
  Alucard through the Entrance (alucard-gate 22000, the Death scene: death 30300) to the first
  save room (save-room-crystal 35260); UP at the GTE-drawn crystal saves (save-coffin 35500).
- **The card, across a reboot:** checked. The save is BASLUS-00067DRAX00 (one block, named by
  `card_file`: compat.rs finds it in the card's directory at the reboot); `reboot_at = 36600`
  powers off and boots again with the card; the file select lists it (A /
  Entrance / lv 2 / 0:07:59 / 2.8%; file-select-save 38700) and CROSS loads it back into the save
  room (loaded-save-room 39800). Two card-driver choices psx-spx leaves open were made on SotN
  (Memory cards): `firstfile2("bu00:")` with no name lists every file, and its 2B8h listing read
  moves only the bytes it asks for.
- Bench row 1 (`sotn-save.toml`, 12200 frames: Richter against Dracula's second form).
- **Differences:** from the M7 timing, Alucard has 11 hearts instead of 15 from the Death scene
  on, and the file select shows 0 gold, not 50 (Checkpoint differences). Not differences from
  hardware that anyone has measured: the route's fights play out a little differently.

### Crash Bandicoot (USA)

SCUS-94900, sha1 61ff4c9e8dcfb9e5d94d37f66330b69d08d6c914. `SCUS_949.00;1`, entry 8003E018h,
stack 801FFFF0h; one file. **In-game.**
- `crash` (`crash-play.toml`, the M5 exit): into N. Sanity Beach (drop-in 2900), a crate jump
  (crate-jump 3160), a spin (spin 3260), down the jungle path (jungle-path 3400).
- **The card:** not checked across a reboot (Crash saves at the end of a level; no level is
  finished by script).
- Bench row 2 (`crash-play.toml`, 3400 frames; its end is the jungle-path shot).
- **Differences:** none known.

### Spyro the Dragon (USA)

SCUS-94228, sha1 cf3ce6bedeb89dfbc40990336180f3b9b0f40d9f. `SCUS_942.28;1`, entry 8005B8E0h,
stack 801FFFF0h; one file. **In-game.**
- `spyro` (`spyro-play.toml`, the M5 exit): a new game through the intro into the Artisans world
  (artisans 5400), the walk to the statue (statue 5800), Nestor freed (rescued-nestor 6030,
  nestor 6300).
- **The card:** the new game creates its save file, which is how the card driver's asynchronous
  write rule was settled (Memory cards: Spyro loops while `write` returns non-zero after an
  async open). **Not checked across a reboot** (M8, the evidence): Spyro has no save menu (the
  pause menu is Continue / Options / Inventory / Quit Game; Options is sound, music, speakers
  and camera), and its card is byte-identical from the new game's file through freeing Nestor
  and a second dragon (Delbin) and through Quit Game, which goes back to the intro. Booted again
  with that card, the title lists the file's three slots all EMPTY. Its save point lies past
  the scripted route (three tries for a level portal from Nestor's statue found none; the route
  was not extended).
- Bench row 3 (`spyro-play.toml`, 6300 frames).
- **Differences:** none known. Its PAL release has its own section below.

### Spyro the Dragon (Europe, Australia) (En,Fr,De,Es,It)

SCES-01438, sha1 52bba2f6a7eec6ac7dc4d08de13a01b0bbce30b6. `SCES_014.38;1`, entry 80060D10h,
stack 801FFFF0h. **In-game, PAL.** The M7 PAL title; its region, video mode and timing are under
"PAL (M7)".
- `spyro-pal` (`spyro-play.toml` unchanged, `pal = true`: compat.rs checks the GetID letter
  SCEE, the GPU's PAL mode, GPUSTAT bit 20 and the 30-frame mean frame length at every shot):
  SCEE's "presents" (sce-europe 100), the title with its language line (title-language 1700),
  Artisans (artisans 4100), the statue (statue 5100), Nestor freed (rescued-nestor 5900,
  nestor 6300).
- **The card:** as the USA release; not checked across a reboot.
- **Differences:** frames run at 50.215 Hz, not a real PAL console's 49.76 Hz (a known deviation,
  by design: PAL mode on an NTSC console's video clock, as CORE-ABI v1.3 freezes
  it). The intro is shorter in frames at 50 Hz, so a few of the script's START taps land in play
  and pause and resume the game (4300-4700). It displays 512 x 256 (the USA release 512 x 240).

### Final Fantasy VII (USA), discs 1-3

SCUS-94163, -94164, -94165; sha1 1f890164ac4daeba07def64bb5b636bfaa1d3ab9 (disc 1),
9b8456c661722b032e24f2596840b06ea5cbdd46 (disc 2), 0d9614fcd1288bbff2c53e690c6f626d3ac28fd0
(disc 3). `SCUS_941.63;1` / `.64;1` / `.65;1`, entry 800110C0h, stack 801FFF00h; one file a disc.
**In-game.**
- `ff7-disc1` (`ff7-opening.toml`): the title (1950), the opening movie over Midgar (aerith
  5200, basket 6000, loveless-street 6600, reactor 7200), the title card (7800).
- `ff7-battle` (`ff7-battle.toml`, M7): Barret's lines and the walk up the platform, two Shinra
  MPs (mps-arrive 13350), the command menu (command-menu 13900), Attack until they fall
  (mp-defeated 14800), the results (victory 15200), back on the field (field-after 15600).
- `ff7-disc2` (`ff7-disc2-swap.toml`, M7): disc 2 booted cold, New Game asks for disc 1
  (title 1950, insert-disc-1 2390), `swap` at 2400 puts disc 1 in, and the game goes on into its
  opening (disc-1-starfield 3600, disc-1-aerith 5600). Disc swap (M4) has the drive's side.
- `ff7-disc3`: the boot file is pinned; no shots yet.
- **The card:** not checked across a reboot (the route reaches no save point). FF7 runs psx-spx's
  "elo2" early card IRQ patch at 80048B44h when its title comes up; it lands on the C(06h) decoy
  (Kernel patches).
- Bench row 4 (`ff7-opening.toml`, 7200 frames: the reactor).
- **Differences:** from the M7 timing, the results read EXP 642 and level 7 (v0.1.1: 610, level
  6), and disc 2's "insert disc 1" artwork differs (the game picks it). Its movies go through the
  MDEC, which is close to the hardware's output but not bit-exact (MDEC, the ratcheting floors of
  `fig-test/tests/mdec.rs`). One frame of the opening movie runs 2 lines short (PAL (M7), why
  compat.rs checks a 30-frame mean).

### Metal Gear Solid (USA) (v1.1), discs 1-2

SLUS-00594 and SLUS-00776; sha1 37498e6598ce4eabf00630b6a9197b20861e55a0 (disc 1),
d6edfd60a375c10087eacebd709419950c8995ad (disc 2). `slus_005.94;1` / `slus_007.76;1` (a lower-case
BOOT path: names compare case-insensitively), entry 8009B9B0h, stack 801FFFF0h. **In-game.**
- `mgs-disc1`, no input (M6): the Konami logo (konami 300), "A Hideo Kojima Game" (kojima 1800),
  the opening briefing (discovery 3600, big-boss 4400, nuclear-weapon 4800), with sound.
- `mgs-dock` (`mgs-dock.toml`, M7): the menu (menu-new-game 2550), NORMAL (game-level 2900), the
  dock opening (dock-opening 5100), Campbell's voiced codec call (codec 9000), then Snake in play,
  walking north and west (dock-play 11450, walk-north 11560, walk-west 11760).
- `mgs-disc2` (`mgs-disc2-swap.toml`, M7): disc 2 booted cold asks for disc 1 (insert-disc-1
  3790, press-start-prompt 3900), `swap` at 3800, and START goes on into the dock opening and the
  codec call on disc 1 (disc-1-dock-opening 7000, disc-1-codec 9000).
- **The card:** not checked across a reboot. MGS saves by codec with Mei Ling (140.96), who is
  not reachable at the dock: from `mgs-dock`'s end the codec's memory lists CAMPBELL only, and
  140.96 tuned by hand answers NO RESPONSE. Past v1.0.
- What it first needed, all general: it runs its own cooperative scheduler on its own PCB and TCB
  array and switches tasks by writing that PCB from an interrupt handler, so the HLE kernel reads
  the current TCB, the TCBs and the EvCBs through the table of tables at every use (Kernel and
  system); its cop0r13 and GetConf patches land on the C(06h) and GetConf decoys, and its card
  delay patch writes into Fig's BIOS window, where writes are ignored (Kernel patches).
- The DualShock: MGS drives the motors (the config protocol, DualShock (M6)); the desktop's rumble
  is on the hand-play list.
- Bench row 5 (no input, 6000 frames: the opening briefing).
- **Differences:** from the M7 timing, the Konami logo at 300 is a darker point of its fade, and
  at 3600 the "nuclear weapons disposal facility" subtitle is already up.

### Tekken 3 (USA)

SLUS-00402, sha1 68f32a8657376cb4d4504c160fd5e8ae4a4f18d6 (track 1). `TEKKEN3\SLUS_004.02;1`
(the boot file in a subdirectory), entry 80079C70h, stack 801FFFF0h; three files, data and two
CD-DA. **In-game.**
- `tekken3` (`tekken3-ko.toml`, M7): START skips the intro movie, CROSS picks Arcade and
  Xiaoyu; an Arcade fight to its end: the fight (fight 3000), a KO (ko 3300), round 2 (round-2
  3900), the second KO (ko-2 5700), the game-over screen (game-over 6300).
- `tekken3-save` (`tekken3-save.toml`, M8): **the card, across a reboot: checked**, the second
  engine to have it. Option Mode's Game Option set to HARD and 3 fights (game-option-hard 1400),
  saved from Memory Card's Card Save with START (card-save-prompt 1880, save-ok 2000; the card
  then holds BASLUS-00402TEKKEN-3, `card_file`); `reboot_at = 2400` powers off and boots again
  with the card (title-after-reboot 2950), and Tekken 3 loads its file at boot by itself (Auto
  Save is NO; no Card Load): Game Option shows HARD and 3, not the defaults MEDIUM and 2
  (loaded-game-option 3350). Tekken 3 writes the card before it saves, so compat.rs's written
  flag alone passed a take whose save never ran; `card_file` fails it ("no card file
  BASLUS-00402TEKKEN-3 at the reboot (frame 2400); the cards hold []").
- Bench row 6 (`tekken3-fight.toml`, 3600 frames), the slowest row: its command lists keep the
  rasteriser and the DMA busy, and they run node by node with the CPU between them (DMA timing).
- **Differences:** Arcade picks the opponent itself, and timing decides whom: Jin now, who wins
  (M6: Nina; Eddy on the M7 branch before the GPU list fix). None of its lists in this run loops.

## PAL (M7)

Checked on Spyro the Dragon (Europe, Australia), the PAL release of an exit title
(`spyro-pal` in compat.toml, `pal = true`).
- **The disc:** licence line 2 "Sony Computer Entertainment Euro" + " pe", so GetID answers
  SCEE. Spyro EU never issues GetID itself (on hardware the BIOS does, and Fig has none), so
  compat.rs checks the letter the GetID response uses. fig-ffi picks its PAL rate from the
  same letter.
- **The video:** the game selects PAL itself (GP1(08h) bit 3), and GPUSTAT bit 20 reads back
  set. Frames are 314 lines of 2148 cycles, 674,472 CPU cycles, about 50.215 Hz. That is PAL
  mode on an NTSC console's video clock (psx-spx "GPU Timings": 2147.8), kept as frozen in
  CORE-ABI v1.3 (`FPS_PAL` 1411200/28103; 2026-10-08). **Known deviation:** a
  real PAL console is 49.76 Hz (psx-spx: 2167.5 cycles a line), not modelled. It is to be
  revisited only if a game's timing shows a problem.
- compat.rs now checks every title's video at every shot: the region letter, the GPU mode,
  GPUSTAT bit 20, and the frame length (the mean of the 30 frames before the shot, within 1%).
  The 30-frame mean is needed because one frame can run a few lines long or short when a game
  moves its display range. FF7's opening FMV has one frame 2 lines short.
- **Fixed: a PAL frame took two `run_frame` calls.** `run_frame`'s bound for "no VBlank
  came" was one NTSC frame plus 4096 cycles (570,203), shorter than a PAL frame. So every PAL
  frame stopped at the bound, and its VBlank came 104k cycles into the next call. PAL games ran
  at half speed in v0.1.0's fig-ffi (half the audio per call, `abi.rs`
  `a_pal_frame_is_one_run_frame`). The desktop frontend paced every game at 59.83 Hz, so PAL
  games ran at about 60% speed there. The bound is now a PAL frame
  (`boot.rs::a_pal_frame_is_one_run_frame`). The frontend paces by `Psx::pal()` (the GPU's mode,
  so it follows a game that switches), and play time counts at that rate. NTSC timing is
  unchanged, and no checkpoint moved.
- **The picture:** Spyro EU displays 512 x 256 lines (the USA release: 512 x 240). Like every
  frame it fills the 4:3 picture (CORE-ABI v1.3). fig-ffi reports PAL as base 320 x 288 at
  1411200/28103 fps.
- **Timing differences:** the intro is shorter in frames at 50 Hz. spyro-play.toml still gets
  through the title, the new game and the intro on PAL, Artisans at frame 4100 (USA: 5400). A
  few of its START taps then land in play and pause and resume the game (4300-4700) before the
  walk to the statue. Nestor is freed at 5900 (USA 6030).

## CD-ROM: read errors (M5)

A sector the image cannot read (an `FbFile` read failing, a truncated bin) stops the read and
fires the error cause: INT5 with stat | 04h (SeekError) and error byte 04h
(`cdrom::tests::an_unreadable_sector_is_a_read_error`). psx-spx lists read errors under INT5
but says "Unknown which responses are sent in case of read errors?"; the bytes are its one
documented second-response error. **Unverified on hardware.**

## CD-ROM: GetID's region (M5)

GetID reports "SCEx" with the licence sector's region (psx-spx "CDROM Disk Format": line 2 at
20h is "Sony Computer Entertainment Amer" + "  ica", "... Euro" + " pe", or "... Inc."), matched
as a whole 32-byte line. Until M5 it searched the text for "America"/"Europe", which the split
words never contain, so every disc answered SCEI; all pinned checkpoints passed both ways.

## Kernel patches (M5)

Games patch the BIOS kernel through B(56h) GetC0Table / B(57h) GetB0Table (psx-spx "Patches",
which lists the known sequences). Fig's exception handling is native, so C(06h) points at a decoy
in kernel RAM (`kernel::C06_DECOY`, 1400h): its first words jump to the real C(06h), +28h holds
the handler body the cop0r13 patch verifies, and +70h/+74h are the `lui`/`addiu` pair the early
card IRQ patch decodes, naming a second decoy (`EARLY_CARD_DECOY`, 1500h). Patches land there and
never run. Final Fantasy VII runs psx-spx's "elo2" early_card_irq_patch at 80048B44h when the
title comes up; before the decoy it stored through a garbage address (DBE at 80048B94h). Other
patches (the B(57h) card delay, pad and lightgun handlers) are not handled yet: a title that
uses one gets an entry here. What the decoy reproduces, from psx-spx's patch listings: the C(06h)
entry pointing at RAM; the six-word handler body at +28h that Metal Gear Solid's cop0r13 variant
compares before copying (`AF410004 AF420008 AF43000C AF5F007C 40037000 00000000`); room for
the copies at +28h, +70h (uninstall) and +80h (lightgun); and at +70h/+74h a `lui`/`addiu` pair
whose low halves, added unsigned, give the early card IRQ handler, with room at its +28h. Metal
Gear Solid (its early_card_irq_patch at 8009AA5Ch, psx-spx) is to confirm it rides the same decoy
when it gets its checkpoint (M7).

A(9Dh) GetConf likewise points at a RAM stub (`kernel::GETCONF_STUB`, 1610h): its first two
opcodes, `lui k0,0` / `lw k1,1608h(k0)`, decode by psx-spx's `set_conf_without_realloc` as
(0 << 16) - 8 + 1608h = `CONF_VALUES` (1600h: num_TCB, num_EvCB, stacktop), and GetConf reads
those words, so a patch that rewrites them changes what GetConf returns without reallocating,
as psx-spx describes; the stub then jumps to the real A(9Dh). Metal Gear Solid runs this patch at
8009C5FCh first thing (a DBE crash before the stub). Its B(57h) `patch_card_specific_delay`
writes at B(5Bh)+9C8h, inside Fig's BIOS ROM window, where writes are ignored: harmless, as
Fig's card IRQ needs no delay.

## Memory cards (M4)

The kernel's card driver is HLE (`fig-core/src/kernel/card.rs`, psx-spx "Memory Card Functions").
Two behaviours psx-spx leaves open, chosen for SotN and **unverified on hardware**:
- `firstfile2("bu00:")` with no name lists every file (psx-spx: "if path is omitted after the
  device, the current directory will be used"). SotN's file select calls it that way.
- A card read or write whose length is not a multiple of 80h moves only its bytes of the last
  sector (a write keeps the rest of that sector) and the position advances to the next sector.
  psx-spx asks for multiples; SotN reads 2B8h asynchronously when listing its saves. To gate on
  a test program if one covering card I/O turns up.
- An asynchronous read or write (opened with bit 15) returns 0: nothing has moved when the call
  returns, and completion comes as events. psx-spx gives write's result only as "Number of bytes
  written". Spyro's save code is the evidence: it loops `while (write(fd, buf, 1400h) != 0)` after
  an async open (the loop at 800672D4h-800672E8h), so returning the count made it write past its 1-block file
  and spin on "CREATING SAVE FILE...". SotN's async 2B8h read works either way.

Save states keep the live cards (`Psx::load_state`): a load never rolls a save back, and a card
that differs from the one the state was made with reads to the game as newly inserted (FLAG
bit 3). The desktop frontend keeps one card-1 file per game, with "(Disc N)" dropped from the
name so every disc of a set shares it.

## Disc swap (M4)

**M7: verified in play on both multi-disc titles, at prompts the games make themselves.** FF7
disc 2 and MGS disc 2, each booted cold, ask for disc 1 on a New Game ("Please insert DISC 1",
"Insert DISC 1."). compat.toml's `swap = [{ at, cue }]` changes discs there through
`Psx::swap_disc` (the swapped-in disc's files sha1-checked too), and each game goes on from disc
1: FF7 into its opening movie (`ff7-disc2`), MGS after START into the dock opening and the first
codec call (`mgs-disc2`). Reviewed and pinned 2026-10-08. The real end-of-disc-1 swaps are hours
in and not scripted.

`Psx::swap_disc` opens the door (the door-open error with 08h; every stat bit but shell open and
error clears), holds it open for 60 frames, and closes it on the new disc; stat bit 4 stays set
until a Nop after the door closes (psx-spx "Status code", "Nop"; test
`the_door_latches_shell_open_until_a_nop_after_it_closes`). The 60-frame hold is Fig's choice,
not hardware's. A second swap during the hold replaces the waiting disc; with the door already open
(`open_lid`) a swap closes it at once (agreed with IOS for CORE-ABI v1.3).

### Final Fantasy IX (USA) (Disc 1) (v1.1)

Checkpoints (`ff9-disc1`, `tests/inputs/ff9-opening.toml`, reviewed and pinned 2026-10-15): title
3400, menu 3540, credits-battle-design 6650, credits-battle-program 6800 (the reported scene). Disc
sha1s in
`FIG_ROMS/MANIFEST` (2026-10-15); the v1.0 disc is there as a spare.
- **FMV tearing (fixed in v1.0.1).** Reported: the opening credits movie tore in a
  lower-middle rectangle shifted one slice sideways. From a cold boot with no input the
  attract-mode opening plays MDEC movies from about frame 1000; the title fades in at about
  3320 and its NEW GAME / CONTINUE menu at about 3480. At v1.0.0 the attract movie tears at
  frames 1250, 1475, 2300, 2450 and 2525 in that shape. The reported scene (UP at 3560, CROSS at
  3660 for NEW GAME; "Battle Design / Battle Program", frames 6500-7100) tears in every sampled
  frame at v1.0.0 and in none at v1.0.1 (MDEC timing, above). Sheets in
  `_reports\fig-fmv\fmv-tear-fix\ff9-*.png` (outside the repo).
- **The title's D-pad: not a bug (2026-10-15).** First logged as open: UP and DOWN
  sent at frames 3200-3440 left the cursor on CONTINUE. Those presses came before the menu
  appears (about 3480); in the one run where START skipped the movie and the menu was up early,
  no UP was sent. Traced on SIO0: FF9 drives the pad itself (42h reads, no kernel InitPad), and
  with UP held its first switch byte reads EFh, as it should. UP after the menu appears moves
  the cursor to NEW GAME on the digital pad.

## Disc images: CHD (M8)

The desktop reads CHD v5 through the chd crate (CLEAN-ROOM), each track a virtual file behind
`SectorSource`. Tested: fig-test/tests/chd.rs (the test disc and SotN-shaped layouts, stored and
unstored pregaps, the boot frame) and a full SotN conversion for the v1.0 kit (all 248,015
sectors identical to the cue/bin, the title at its pinned hash). All of it uses fig-test's
uncompressed writer: **compressed CHD decode (chdman's zlib, LZMA, FLAC, Huffman codecs) is
covered only by the chd crate's own tests.** A chdman-made fixture of fig-test-disc (MIT) is
owed; the hand-play tries a chdman `createcd` file meanwhile.

## Copy protection

LibCrypt and similar checks are out of scope; any title that hits one is listed here.
