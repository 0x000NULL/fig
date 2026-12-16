# Contributing to Fig

Fig is a PlayStation emulator, written from scratch in Rust. It's Fruit Basket No. 4. The other fruits share
its layout. Pear was the template for the workspace, the test harness, CI and the docs.
Pomegranate (PS2) has an R3000A as its IOP, also with a high-level-emulated kernel. Fig only has
a high-level-emulated kernel and never uses a BIOS. Mobile builds go through CORE-ABI v1.3
(`docs/ffi-v1.3.md`, frozen 2026-10-07). `docs/COMPAT.md` lists every test program and title with
its result. `docs/SOURCES.md` records the sources, crates and exposures.

## Ground rules

- Fig is written from psx-spx, the R3000 manuals, public SDK documentation and
  test-program sources only. Mednafen/Beetle PSX, DuckStation/SwanStation,
  PCSX/PCSX-ReARMed/PCSX-Redux (OpenBIOS too), Avocado, ePSXe and the PS1 paths of RPCS3/PCSX2
  are off-limits. That means no source and no diffs. I can't accept a contribution that's derived
  from one of them. A psx-spx copy can live in `tools/ref/psx-spx`, which is gitignored.
  To get it, clone github.com/psx-spx/psx-spx.github.io.
- Disc images only, and no BIOS dump in any frontend or test. Fig uses direct boot
  (`fig-core/src/boot.rs`) and the high-level-emulated kernel in its own BIOS window (`bios.rs`).
  The boot path stays behind `boot::Kernel`, so a low-level BIOS could drop in. None is built.
- Files: `.cue` with its `.bin` tracks, `.chd`, a lone `.iso` or `.bin`, `.m3u` playlists and
  PS-X EXEs. Memory cards are raw 128 KB `.mcd`.
- No per-game hacks without a documented justification in `docs/COMPAT.md`. LibCrypt and similar
  protections are out of scope. Log the title in `docs/COMPAT.md`.
- A milestone is done only when its gate passes headless through `cargo test`. Don't weaken, skip
  or special-case a test. The MDEC gate ratchets. Its floors (`fig_core::mdec::gate`) are raised
  when the decode improves. They're never lowered without a documented reason.
- Goldens are pinned only after a contact sheet of the PNGs has been reviewed.
- Discs are never committed. `FIG_TESTS_DIR` holds the test programs (`scripts/fetch-tests.*`).
  `FIG_ROMS` points at your own discs, one folder each, with sha1s in a `MANIFEST`. Fig only
  reads them and never writes next to them. Tests that need them are skipped when the variable
  isn't set.
- Read `docs/branding/README.txt` before touching any UI, README, icon, window title or about
  screen. In short:
  - Paper/Ink/Seed, and the Archivo ExtraBold wordmark
  - red only as seeds (points, never a fill)
  - the `-small` mark below 32 px
  - the mark only where no game is

  The names and marks are not MIT-licensed (see `NOTICE`).
- Mobile is the long-term target. iOS doesn't allow a JIT, so the interpreter is the engine
  there. Keep instruction fetch, the memory map and the rasteriser allocation-free and
  table-driven.
- Commits are signed. A change that causes a regression doesn't go in.

## Layout

```
fig-core/      no deps by default (feature `savestate`)
  disc/        mod.rs (Disc, Track, SectorSource: MemSource/FileSource; 2352-byte raw reads with
               synthesized headers), cue.rs (CDRWIN sheets, single and per-track files, INDEX 00,
               PREGAP), iso9660.rs (PVD, directories, find/read), testdisc.rs (builds Mode2 discs
               in memory for tests; `image` the raw bin, `with_licence`); Disc::licence_region
               (line 2 of the licence sector, matched whole: GetID's SCEx letter, fig-ffi's PAL)
  exe.rs       PS-X EXE header + text      cnf.rs   SYSTEM.CNF (BOOT arg, TCB, EVENT, STACK)
  boot.rs      direct boot (Exec's entry state), Kernel::Hle; boot_file (what boot_disc would load)
  bus.rs       segments, mirrors, Region, Memory (RAM, scratchpad, BIOS window)
  bios.rs      Fig's BIOS window: header fields + the kernel's trampolines (kernel::build_bios)
  cpu/         mod.rs (interpreter over the Bus trait: delay slots, LWL/LWR merge with the load
               in flight, exceptions, HLE trap opcode 3Fh in the BIOS window), cop0.rs, icache.rs
               (real i-cache + BCC), gte.rs (every command: 44-bit MACs, flags, saturation from the
               32-bit MAC, UNR division), disasm.rs
  system.rs    System: the Bus impl (memory map, bus errors, I/O, DMA transfers, video timing,
               VBlank, scheduler, access costs), TTY capture
  irq.rs timers.rs dma.rs         I_STAT/I_MASK; root counters (lazy, scheduled); DMA registers
               (SyncMode 1 on the MDEC's channels moves a block per data request; on DMA4 a block
               per 64 cycles a word, scheduled)
  spu.rs       the SPU (psx-spx): 512 KB RAM, 24 voices (ADPCM, gauss table in spu_gauss.rs, ADSR,
               sweep, PMON, noise), reverb + 39-tap resamplers, capture, transfers, IRQ9; runs
               lazily in 32-sample batches and before every register access; 44.1 kHz out
               (`Psx::drain_audio`); choices where psx-spx is open are in COMPAT "SPU"
  cdaudio.rs   the CD controller's sound output: CD-DA, XA-ADPCM decode + zigzag, ATV/ADPCTL,
               mutes, a FIFO the SPU pops a frame from per sample (`sys.cdrom.audio`)
  mdec.rs      the MDEC (psx-spx): RLE + IQ, IDCT through the uploaded matrix, YUV, 4/8/15/24-bit;
               not bit-exact: `mdec::gate` holds the ratcheting floors of fig-test/tests/mdec.rs
  sio.rs       SIO0 (pads: digital 41h / analog 73h, the DualShock's config mode, lock and motors;
               memory cards: 128K raw, FLAG, `dirty`, `with_data`, `mark_new`) and SIO1's
               registers (no link cable)
  cdrom.rs     CD-ROM controller: banked registers, HC05 command handling with queued causes and
               psx-spx's response timings, sector reads into the data FIFO (RDDATA, DMA3), IRQ2;
               owns the inserted disc (`sys.cdrom.disc`); CD-DA under Play and XA under Read go
               to `audio` (cdaudio.rs). `fig-test --trace-cd` logs its registers
  gpu/         mod.rs (ports: GP0 parsed to exact word counts, fills, transfers, GP1, status, CLUT
               cache), raster.rs (polygons, rectangles, lines: one pixel pipeline; interpolation
               rules from hardware VRAM dumps of test programs, see SOURCES)
  kernel/      mod.rs (RAM layout, install, dispatch, Task engine for guest callbacks), exc.rs
               (TCB save, priority chains, default handlers, ReturnFromException), funcs.rs
               (A/B/C functions), printf.rs, file.rs (open/lseek/read/close on "cdrom:" via
               ISO9660, "bu00:"/"bu10:" through card.rs; async card I/O returns 0), card.rs (the
               card driver: low-level functions, SW/HW card events completed at VBlank, directory
               frames, firstfile/nextfile), krom.rs + krom.bin (BIOS charsets 2/3 from the
               public-domain k14 font, rebuilt by scripts/make-krom.py, pinned in
               scripts/krom-pin.txt; un-ignored in .gitignore)
  lib.rs       Psx { cpu, sys }: boot_exe, boot_disc, run_frame (to VBlank; bounded by a PAL
               frame, CYCLES_PER_FRAME(_PAL)), pal() (GPU video mode), set_buttons, tty,
               save_state/load_state (feature `savestate`; keep the disc and the memory cards),
               swap_disc / open_lid / close_lid / take_disc (the drive door, cdrom.rs); kernel
               patch decoys at C(06h) (kernel::C06_DECOY, COMPAT "Kernel patches")
fig-test/      lib: tests_dir, roms_dir, open_disc (.cue .chd .iso .bin; .m3u = its first disc),
               playlist (the Android app's .m3u rules), open, run, frame_hash (xxh3 of w, h,
               RGBA), chd.rs (the chd crate behind SectorSource; chd_from_disc writes an
               uncompressed CHD for tests), write_png, boot_line, InputScript (PS pad names:
               SELECT L3 R3 START UP RIGHT DOWN LEFT L2 R2 L1 R1 TRIANGLE CIRCLE CROSS SQUARE;
               steps may repeat: every/until), run_with_input(_from), write_test_disc; bin
               fig-test (--boot --input --shots --png --expect --tty --trace-kernel --ram
               --state-in/--state-out --card-in/--card-out --disasm ADDR:COUNT --wav OUT
               --wav-from FRAME; exit 0 pass / 1 check failed / 2 error); bin fig-make-test-disc
               OUTDIR; tests: boot.rs (EXEs at entry), singlestep.rs (R3000 SST, all 55,000; CE
               field rule; FIG_SST_ONLY=OP), gpu.rs (ps1-tests gpu VRAM vs the hardware vram.png,
               exact), test_programs.rs (psx.log vs the guest TTY; own_* for tests/roms; the
               stale-log exception, COMPAT), golden.rs (tests/golden.toml; FIG_GOLDEN_RECORD=1),
               compat.rs (tests/compat.toml from FIG_ROMS, sha1-checked; `reboot_at` powers off
               and boots again with the cards (`card_file`: the save's name must be in a card's
               directory then); `swap`; `pal = true`: every title's video mode, GPUSTAT bit 20
               and frame length are checked at its shots; FIG_COMPAT_ONLY=name)
fig-frontend/  bin `fig` on basket v0.6.0: library, game window + pause panel, state slots (slot
               9 = resume), settings, couch mode, rewind, run-ahead, gilrs pads, rebinding;
               Settings > Controller (DualShock by default, F8 its Analog button; sticks from
               Gamepads::axes, their D-pad fold taken out in analog mode; headless/bench keep
               fig-core's digital pad) and Rumble (set_rumble_dual, the large motor strong, the
               small weak); one 4:3 picture; glue.rs wraps Psx (cards in
               <data dir>/fig/cards/<game>.mcd, "(Disc N)" dropped; an .m3u is one library entry,
               its discs hidden from the grid and cycled by F3); LAUNCHER-CONTRACT flags;
               --headless (--frames, --dump) / --bench
fig-ffi/       rlib for the iOS and Android apps (fb_fig_*): CORE-ABI v1.0/v1.1 + v1.3, frozen in
               docs/ffi-v1.3.md (discs through FbFile callbacks, CallbackSource); tests/abi.rs.
               Any ABI change is a new CORE-ABI revision
tests/compat.toml  title checkpoints (PNGs never committed); `pending = "Mn: ..."`
tests/golden.toml  test-program screen goldens (reviewed; PNGs in docs/screenshots/golden/)
tests/roms/    Fig's own test EXEs (MIT, PSn00bSDK v0.24, CMake; built into bin/): common/
               (fig.h CHECK/CHECK_EQ, fig_done summary line, bios.s direct A/B calls), kernel/,
               hello/; each has expected.txt. Self-checking: "ok - "/"FAIL - " lines +
               "<name>: N/M passed"
scripts/       fetch-tests.ps1 / fetch-tests.sh (ps1-tests build-158 SHA-256 pinned; r3000 SST at
               sst-pin.txt); build-test-roms.ps1 (.sh twin needs glibc 2.34+): the SDK pinned in
               rom-toolchain-pin.txt, cached in $FIG_TESTS_DIR/psn00bsdk, builds tests/roms into
               tests/roms/bin + MANIFEST, which are COMMITTED. Rebuild and commit bin/ after any
               tests/roms change: own_roms_are_current fails otherwise. The MANIFEST hashes
               working files: keep them LF (.gitattributes; if one turns CRLF, delete it and git
               checkout it); site-data.py (the site's compat.txt from compat.toml + a STATUS row
               per entry, serials from the pinned boot files, and a Windows nightly zip;
               --self-test); bench-m6.sh (the M6 speed gate); make-krom.py
.github/       ci.yml (tests on every push and pull request); release.yml (tests, then four
               player packages; a tag publishes, a manual run uploads artifacts only)
```

## Commands

```powershell
pwsh -File scripts/fetch-tests.ps1                    # ps1-tests and SST into tools/tests
pwsh -File scripts/build-test-roms.ps1                # after editing tests/roms (needs cmake 3.21+)
$env:FIG_TESTS_DIR = "$PWD\tools\tests"
cargo test --workspace
$env:FIG_ROMS = "D:\path\to\your\psx\discs"; cargo test -p fig-test --test compat -- --nocapture
cargo run --release -p fig-test -- <disc.cue|exe> --frames 60 --png out.png --tty
cargo test --release -p fig-test --test singlestep -- --nocapture      # all 55,000 SST cases
cargo run --release -p fig-test -- <exe> --frames 120 --vram-ref vram.png --vram out.png  # VRAM diff
cargo run --release -p fig-frontend -- --headless --frames 60 --dump out.png <disc.cue|exe>
bash scripts/bench-m6.sh $FIG_ROMS        # the M6 speed gate (builds --profile dist): six rows x2, hashes checked
```

On Linux and macOS, `sh scripts/fetch-tests.sh tools/tests` does what `fetch-tests.ps1` does.
`FIG_TESTS_REQUIRED=1` turns the "FIG_TESTS_DIR unset" skip into a failure (CI sets it). Run
`.ps1` scripts with `pwsh -File`. Windows PowerShell spawned from Git Bash lacks `Get-FileHash`. Linux builds need the ALSA and udev headers (`libasound2-dev libudev-dev`).

## Shared docs

The fruit-basket repository's `docs/` cover re-pins, releases and launcher flags: ECOSYSTEM,
LAUNCHER-CONTRACT, RELEASING, DEPS. The frontend uses basket-ui/basket-app/basket-build at tag v0.6.0.
CORE-ABI is defined in the fruit-basket-ios repository's `docs/CORE-ABI.md` (v1.2). See also the pear
repository's `docs/ffi-v1.2.md`. Fig's v1.3 additions are frozen in `docs/ffi-v1.3.md`, agreed with the iOS
and Android apps on 2026-10-07. Any change is a new CORE-ABI revision.

## CI

`.github/workflows/ci.yml` runs on GitHub-hosted runners on every push and pull request. It:
- fetches the test programs (cached between runs)
- runs `cargo test --workspace` with `FIG_TESTS_REQUIRED=1`
- builds fig-ffi for aarch64-apple-ios(-sim) and checks it for aarch64-linux-android

It does not build tests/roms. The EXEs are committed in tests/roms/bin, and the build is reproducible.
`own_roms_are_current` checks bin/MANIFEST against the sources.

`release.yml` runs the tests, then builds the windows-x64, linux-x64, macos-x64 and macos-arm64 packages.
Only a `v*` tag publishes a release. It comes with the .sha256s and the mobile apps' assets: the test disc
from `fig-make-test-disc` (pinned by fig-test/tests/test_disc.rs) and hello.exe.
