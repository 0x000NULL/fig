# Compatibility

Every test program and title checked, with its result. Each failure states its cause. Goldens
live in `tests/golden.toml` (test programs) and `tests/compat.toml` (titles, with xxh3 frame
checkpoints); a golden is pinned only after its PNG has been reviewed.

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

## Titles

All sha1-checked against `FIG_ROMS/MANIFEST`; the boot file and entry PC are pinned in
`tests/compat.toml`.

| Title | Boot file | Entry | Stack (SYSTEM.CNF) | Notes |
|---|---|---|---|---|
| Castlevania: Symphony of the Night (USA) | `SLUS_000.67;1` | 80010DFCh | 801FFF00h | 2 files (data + CD-DA); `BOOT = cdrom:SLUS_000.67;1` has no backslash |
| Crash Bandicoot (USA) | `SCUS_949.00;1` | 8003E018h | 801FFFF0h | |
| Spyro the Dragon (USA) | `SCUS_942.28;1` | 8005B8E0h | 801FFFF0h | |
| Final Fantasy VII (USA), discs 1-3 | `SCUS_941.63;1` / `.64` / `.65` | 800110C0h | 801FFF00h | |
| Metal Gear Solid (USA) v1.1, discs 1-2 | `slus_005.94;1` / `slus_007.76;1` | 8009B9B0h | 801FFFF0h | lower-case BOOT path (names compare case-insensitively) |
| Tekken 3 (USA) | `TEKKEN3\SLUS_004.02;1` | 80079C70h | 801FFFF0h | boot file in a subdirectory; 3 files (data + 2 CD-DA) |

## Copy protection

LibCrypt and similar checks are out of scope; any title that hits one is listed here.
