# fig-ffi: CORE-ABI v1.3 (frozen 2026-10-07)

Fig's additions to CORE-ABI, agreed on 2026-10-07 with
fruit-basket-ios (which owns `docs/CORE-ABI.md`) and fruit-basket-android. The baseline is v1.2
as frozen in Pear's `docs/ffi-v1.2.md`. Any change from here is a new CORE-ABI revision,
agreed the same way. App work starts after Fig desktop v0.1.0 (M6).

**Reviews.**
- IOS reviewed it against fruit-basket-ios main 810fc5c. It agreed all five points, and asked for
  a header fix (the 4:3 flag is a constant, not an enum variant) and wording items A-F.
- Android reviewed it at 02e12b7. It agreed all five points, confirmed the macro shape fits, and
  asked for two wording items: `read` purity, and what integer scale means.

All of them are folded in below. fig-ffi keeps the v1.1 `FbDisplayFlags` enum unchanged for
fbcore's `assert_v1_1_types!`.

v1.3 is additive in the v1.1 sense: no v1.0, v1.1 or v1.2 signature, layout or meaning changes,
and the shipped cores stay where they are (`abi_minor` 0, 1 or 2). Fig implements all of v1.0
and v1.1 with the prefix `fb_fig_`, none of v1.2 (one screen, no touch, no lid), plus the calls
below, and `fb_fig_abi_minor()` returns 3. The new calls are named generically
(`fb_<x>_set_axes`, `fb_<x>_create_disc`, ...) because Pomegranate (PS2) needs the
same shapes; only Fig exports them for now.

## What v1.0 / v1.1 mean for Fig

| Call | Fig |
|---|---|
| `fb_fig_create(rom, len, bios, bios_len, out)` | A **PS-X EXE** in memory (homebrew, test programs, the ABI golden), direct-booted, NTSC, with the drive empty (`set_disc` may put a disc in later). `bios` is ignored (HLE kernel only, never a BIOS); pass NULL/0. Anything that is not a PS-X EXE is `FB_ERR_ROM`. Discs use `create_disc` (below): a 700 MB image is never handed over in memory |
| `FbInfo` | `width 320, height 240` (PAL 288; the base picture, see `FbDisplay`); NTSC `fps_num 645120, fps_den 10783` (the CPU clock 33868800 Hz over 263 lines of 2152.5 cycles, reduced; about 59.8275 Hz); `sample_rate 48000`; `ports 2` |
| `FbDisplay` (v1.1) | base 320 x 240 NTSC, **320 x 288 PAL** (the region's visible lines, so the app's integer scale uses the right height), max 640 x 512, `tv_par` 1/1, flags `FB_DISPLAY_VARIABLE_SIZE \| FB_DISPLAY_ASPECT_4_3` (the v1.3 constant, below) |
| `fb_fig_frame_size` (v1.1) | the picture the GPU displays: width 256, 320, 368, 512 or 640 (the dot clock), height = the display range's lines (typically 224-240 NTSC, up to 288 PAL), doubled in 480-line interlace, clamped to 1..512. Changes only on `run_frame`, `state_load` or `reset` |
| `fb_fig_framebuffer` | `frame_width x frame_height` RGBA8888, tightly packed, A = 255, allocated once at 640 x 512. 15-bit pixels are expanded to 8 bits a channel; 24-bit display mode (MDEC video) is copied as is. Black while the GPU's display is off |
| input mask | ports 0 and 1, bits 0-11 as v1.0 by **position** (A = Circle east, B = Cross south, X = Triangle north, Y = Square west, L = L1, R = R1), plus bits 12-16 (below) |
| `audio_read` | 48 kHz stereo, resampled from the SPU's 44.1 kHz (M6). Until then, silence of the exact length: 48000 frames per emulated second |
| `sram_*` | memory card 1 (see "Memory cards"); `sram_size` is 131072 right after create, since card 1 is in by default |
| `state_*` | Fig's own versioned format: `FIG`, version, the disc's identity, then the machine (about 3.3 MB, the two cards included only for comparison). **No disc and no memory card contents** (see "States"). Another game's, another disc's, another version's or garbage is `FB_ERR_STATE` and changes nothing |

PAL discs: the region comes from the disc at `create_disc` (the licence string in sector 4) and
is **fixed for the core's lifetime**. `FbInfo` (PAL: `fps_num 1411200, fps_den 28103`, 314 lines
of 2148 cycles, about 50.215 Hz) and `FbDisplay` never change afterwards, and a `set_disc` to a
disc of the other region is `FB_ERR_ROM`. A core created from an EXE is NTSC. Fig has only been
run on NTSC-U discs so far; PAL is not verified.

## v1.3 additions

### 1. A frame that always fills 4:3

v1.1's rule already gives a per-frame size: a max-size buffer, `frame_size` after every
`run_frame`, and every frame drawn into the rectangle the app computed from the **base** size. A
PS1 frame of any width (256-640) spans the same TV picture, and its lines span the same height,
so that rule is right for Fig unchanged. What Fig adds is one bit in `FbDisplay.flags`.

It is **a v1.3 constant, not a new `FbDisplayFlags` variant**. fbcore.h takes that enum from
the first v1.1 crate (olive-ffi), so a variant added here would be missing from the header or
would fail fbcore's assert. The `u32` flags field and the v1.1 enum stay untouched. The constant
lives in a v1.3 types fragment, like v1.2's `FB_MAX_SCREENS`:

```c
// v1.3. In FbDisplay.flags: every frame fills a 4:3 picture, whatever its size.
#define FB_DISPLAY_ASPECT_4_3 (1u << 1)
```
```rust
pub const FB_DISPLAY_ASPECT_4_3: u32 = 2; // 1 << 1
```

With `FB_DISPLAY_ASPECT_4_3` the app shows a 4:3 rectangle (integer scale on the base height,
width = height x 4/3, nearest-neighbour or linear as its filter setting says) and offers no
square-pixel option: PS1 pixels are never square, and a 256- and a 640-wide frame of the same
game must land in the same place. `tv_par` stays 1/1 (320:240 is already 4:3) so v1.1 apps that
ignore the new bit still get the right shape for the base mode. The desktop frontend does the
same.

**Integer scale means an integer scale of the base height,** not pixel-exact for every frame. A
224-line frame drawn into the 240-line base's 4:3 rectangle is stretched 240/224 vertically, as a
CRT shows it. That is intended, and both apps' "Integer · N×" label means N times the base height.

**`FB_DISPLAY_ASPECT_4_3` wins over v1.1's size heuristics.** The app draws every frame into
the 4:3 rectangle as it is. It never halves a frame it judges hi-res or interlaced; otherwise
iOS's SNES `logicalSize` rule would halve a PAL 288-line frame.

### 2. Buttons past bit 11

| bit | 0-11 | **12** | **13** | **14** | **15** | **16** |
|---|---|---|---|---|---|---|
| button | as v1.0 | **L2** | **R2** | **L3** | **R3** | **Analog** (the DualShock's mode button) |

v1.0-v1.2 cores already ignore unknown bits. L3 and R3 reach the game only from a DualShock in
analog mode (the digital pad has no stick buttons). Bit 16 is the physical Analog button: a
press toggles the pad's mode unless the game has locked it (below). Pomegranate will use the same
bits.

### 3. Pads and analog sticks

```c
typedef enum FbPadKind {
    FB_PAD_NONE      = 0,   // nothing plugged in
    FB_PAD_DIGITAL   = 1,   // SCPH-1080: ID 41h
    FB_PAD_DUALSHOCK = 2,   // SCPH-1200: digital (41h) or analog (73h); the game may switch and lock it
} FbPadKind;

// v1.3. What is plugged into a port. Defaults: port 0 FB_PAD_DUALSHOCK in digital mode,
// port 1 FB_PAD_NONE. A host input (as v1.2's touch and lid): reset and state_load keep it.
void     fb_<x>_set_pad(FbCore* core, uint32_t port, uint32_t kind);

// v1.3. Analog axes for a port, as count int16 values: 0 left X, 1 left Y, 2 right X, 3 right Y
// (Fig reads 4). -32768..32767, 0 = centre, X positive right, Y positive down (the pad's own
// sense: 00h is up). Values past count are left as they were. A host input: holds until the
// next call (one call per change or per frame, either works); reset and state_load keep it.
void     fb_<x>_set_axes(FbCore* core, uint32_t port, const int16_t* axes, uint32_t count);

// v1.3. True while the pad's analog LED is lit (analog mode), so the app can show it; the
// game can change it (config command 44h), so the app reads it after run_frame when it shows it.
bool     fb_<x>_pad_analog(const FbCore* core, uint32_t port);

// v1.3. The DualShock's motors after the last run_frame: out[0] the small motor (0 or 255),
// out[1] the large motor (0-255). Zero for other pads or when the game has not enabled them.
void     fb_<x>_rumble(const FbCore* core, uint32_t port, uint8_t out[2]);
```

The core maps an axis to the pad's byte as `(v >> 8) + 128` (so 0 reads 80h). The DualShock's
config protocol (43h/44h/45h/46h/47h/4Ch/4Dh, psx-spx "Controllers") is the core's business.
Fig implements it from M6: config mode, the mode set and lock (44h, so `fb_fig_pad_analog` can
change without the button, and bit 16 does nothing while the game holds the lock), the info
commands, and both motors (the old one-motor method until the game first enters config mode, then
4Dh's mapping).

### 4. Discs: create from files, multi-file images, disc swap

A disc is one or more files: a cue sheet and one or several `.bin` tracks (CDRWIN, single or per
track file), or a lone `.iso` (2048-byte sectors) or `.bin` (2352). The app does not parse any of
it; it hands over every file of the game folder (or of one disc's set, for multi-disc games) and
the core reads them through callbacks, so nothing has to fit in memory and no path or
file-system access is needed (iOS security-scoped URLs and Android SAF descriptors both work):

```c
// v1.3. One file of a disc image. Lifetimes:
// - the files array and the name strings need only live for the call that takes them (the
//   core copies the names);
// - ctx and read stay valid until destroy, or until a set_disc that replaces this disc
//   returns; no read is called after destroy returns;
// - on FB_ERR_ROM the core keeps no ctx and makes no further reads from that call's files.
typedef struct FbFile {
    const char* name;       // UTF-8 file name without directories, as a cue's FILE line names it
    uint64_t    size;       // bytes
    void*       ctx;        // the app's handle
    // Reads len bytes at offset into buf. Returns the bytes read: len, or less only at the end of
    // the file; a negative value is an I/O error. Called only from inside a fb_<x>_ call, on the
    // thread that made it. read may be called many times, for overlapping ranges and in any
    // order; it must be pure, with no seek state between calls.
    int64_t   (*read)(void* ctx, uint64_t offset, uint8_t* buf, size_t len);
} FbFile;

// v1.3. Inserts a disc and direct-boots it (HLE kernel; bios as in create: none). files holds
// the cue (found by its ".cue" name, case-insensitive) and every file it names; extra files are
// ignored. Without a cue, exactly one .iso or .bin. A FILE line naming a file that is not in the
// list, a malformed cue, a disc with no SYSTEM.CNF / PSX.EXE, or not a PS1 data track is
// FB_ERR_ROM (NULL returned, *out set).
FbCore*  fb_<x>_create_disc(const FbFile* files, size_t count, FbStatus* out);

// v1.3. Swaps the disc in the running machine. count 0 (files may be NULL) opens the lid and
// leaves the drive empty; with files, the core inserts that disc and closes the lid:
// - lid closed: the core opens it, holds it open for 60 emulated frames (games such as Final
//   Fantasy VII and Metal Gear Solid wait to see it open), then closes it on the new disc;
// - during that hold: the new disc replaces the one waiting and the hold runs on; the
//   replaced disc's ctxs are released when this call returns;
// - lid already open (after a count-0 call): it closes at once, with no hold.
// Allowed on a core created from an EXE, whose drive starts empty. A disc of the other region
// is FB_ERR_ROM. On FB_ERR_ROM nothing changes: the old disc stays, and its ctxs stay in use.
FbStatus fb_<x>_set_disc(FbCore* core, const FbFile* files, size_t count);

// v1.3. The inserted disc's identity, as SYSTEM.CNF's boot file (e.g. "SCUS_941.63").
// snprintf style: returns the full length without the NUL whatever cap is, copies at most
// cap - 1 bytes and always NUL-terminates when cap > 0 (out may be NULL with cap 0, to ask
// for the length). 0 with no disc or an EXE. Stable across runs: apps key per-disc data
// (states, covers) on it.
size_t   fb_<x>_disc_id(const FbCore* core, char* out, size_t cap);
```

- A read error (negative or short read inside the file) is a disc read error to the game, as a
  scratched disc: the drive reports it and the game retries or shows its own error. It never
  crashes or poisons the core.
- A swap made from the app's pause screen completes after resume, because the hold runs in
  emulated frames.
- Multi-disc sets are the app's: the library groups "(Disc N)" folders (or an `.m3u`) and
  offers the swap. The core never sees more than one disc at a time.
- Threads: callbacks run synchronously inside `create_disc`, `set_disc`, `run_frame`,
  `state_load` and `reset`, on the calling thread; the core is driven from one thread as in v1.0.
  The app should serve them from a file handle, not the network.
- `reset` keeps the inserted disc (and reboots it).
- The door is implemented in fig-core (`Psx::swap_disc`, `open_lid`, `close_lid`; COMPAT "Disc
  swap"), and the desktop frontend's F3 uses it.

Shared-type rule as in v1.1: `FbFile` (`#[repr(C)]`, fields in this order: `name: *const c_char`,
`size: u64`, `ctx: *mut c_void`, `read: Option<unsafe extern "C" fn(*mut c_void, u64, *mut u8,
usize) -> i64>`, 32 bytes on 64-bit targets), `FbPadKind` and the constant
`FB_DISPLAY_ASPECT_4_3` are defined in each v1.3 crate under these names. `gen-header.sh` takes
them from the first v1.3 crate (a v1.3 types fragment), and fbcore const-asserts them.

### 5. Memory cards

A PS1 has two card slots; a card is 128 KiB (1024 sectors of 128 bytes, psx-spx "Memory Card
Data Format"), the raw image other tools call `.mcd`/`.mcr`. Card 1 is the v1.0 battery save, so
an app's existing save path works with no change; card 2 has its own calls:

```c
// v1.3. Card slot 0 or 1. size is 131072 while a card is inserted, 0 otherwise. The other three
// behave as sram_read / sram_write / sram_dirty for that slot; sram_* are slot 0.
size_t   fb_<x>_card_size(const FbCore* core, uint32_t slot);
size_t   fb_<x>_card_read(const FbCore* core, uint32_t slot, uint8_t* out, size_t cap);
FbStatus fb_<x>_card_write(FbCore* core, uint32_t slot, const uint8_t* data, size_t len);
bool     fb_<x>_card_dirty(const FbCore* core, uint32_t slot);

// v1.3. Plugs a card in or pulls it out. Defaults: slot 0 inserted (formatted, no files), slot
// 1 empty. Inserting reads to the game as a new card (FLAG bit 3), as on hardware. A host input:
// reset and state_load keep it.
void     fb_<x>_card_insert(FbCore* core, uint32_t slot, bool inserted);
```

- `card_write` / `sram_write` take **exactly 131072 bytes** (`FB_ERR_SAVE` otherwise, `FB_ERR_ARG`
  for NULL), at any time:
  - before the first frame it is the boot restore: the card is simply that image, in its
    power-on state, and no swap is signalled. (Every card powers on with FLAG bit 3 set until
    its first write, psx-spx "FLAG Byte": 08h on power-up and on re-inserting, restored or not, so the game sees
    exactly what a cold boot with that card shows.)
  - after the first frame it is a card swap, and the game sees a new card (FLAG bit 3).

  A blank image is not formatted: games offer to format it.
- `sram_size` / `card_size(0)` are 131072 right after create, since card 1 is in by default.
- `card_dirty` turns true on any write the game makes and false on `card_read`. The app writes
  the file when it sees it, and on backgrounding (both apps already do this for `sram_dirty`).
- Where cards live is the app's choice; the desktop frontend's choice and its reasoning are in
  `fig-frontend`'s module docs. Recommendation: one card 1 per game (no full-card failures, and
  multi-disc games share it because they are one library entry).

### 6. States

A state holds the machine only. Unlike Pear (rule (c) of v1.2, where the save chip is inside
the cartridge), a PS1's disc and cards are removable media, and rewinding or resuming must never
roll a card back and lose a save made since:

- `state_load` keeps the inserted disc and the cards' contents and insertion. The state records
  the disc's identity (`disc_id` plus a hash of the PVD sector); loading it with a different disc
  inserted is `FB_ERR_STATE` and changes nothing. A multi-disc app stores which disc a resume
  state was made on and inserts that one (`set_disc`) before loading.
- The state records each card as it was made with, to compare and never to restore. If a live
  card differs on load (contents or insertion), the core marks that card as newly inserted
  (FLAG bit 3), exactly as if it had been swapped, so a game re-reads the directory instead of trusting a stale cache. The app's rewind ring loads
  states every few frames; cards are written rarely enough that this costs nothing.
- Pad kinds, axes, buttons and card insertion are host inputs (v1.2 rule (d)) and survive a load.
- Implemented in fig-core already (`Psx::load_state`, test `a_state_load_keeps_the_cards`), so the
  desktop frontend's slots and rewind follow the same rule; the disc-identity check comes with
  fig-ffi.

## Tests fig-ffi adds (to the v1.0 and v1.1 list)

`abi_minor() == 3`; `info` / `display` as in the table, including the new flag; `frame_size`
follows a test program that switches 320x240 → 640x480 interlace → 256x240 (Fig's own
`tests/roms`); bits 12-16 reach the pad (an own test EXE echoes the pad bytes over TTY); axes map
`-32768 → 00h, 0 → 80h, 32767 → FFh` in analog mode and are absent from the 41h reply;
`create_disc` from an in-memory callback (the core's `testdisc` builder) with a cue and two track
files, a missing FILE (`FB_ERR_ROM`), a lone `.iso`, a read error mid-run (no panic, the game sees
an error); `set_disc` holds the lid open 60 frames, then GetStat shows the new disc; a second
`set_disc` during the hold replaces the waiting disc; after a count-0 open it closes at once; a
replaced or refused disc's ctxs see no further reads; `set_disc` on an EXE core; PAL info and
display stay fixed, and a cross-region `set_disc` is refused; a card write before the first frame
signals no swap (the card's power-on FLAG); `disc_id` round trip, with truncation and the NUL for
small caps; cards: sizes, 131072-only writes, dirty and read, insert/pull, card 2;
states: round trip (save at 60, run 60, load, run 60, same hash), another disc's state refused,
cards untouched by a load and flagged as new when they differ, host inputs after a load; NULL
safety on every new call.

**The golden** (reviewed 2026-10-07): Fig's own `tests/roms/bin/hello.exe`
(MIT; shipped as the release asset `hello.exe`) through `fb_fig_create`, then 60 `run_frame`
calls with no input. The frame is 320 x 240, and the FNV-1a 64 (offset basis cbf29ce484222325,
prime 100000001b3) of its 320 x 240 x 4 framebuffer bytes is **`be9af558b854715b`**: the same
picture as the reviewed hello screen golden in `tests/golden.toml`, hashed the ABI's way. The
test disc boots the same EXE to the same picture.

## The test disc for the app CIs

A small, freely licensed test disc lets both app CIs test the `FbFile` trampoline through
`create_disc`. `fig-make-test-disc` (fig-test) builds it deterministically from `hello.exe`:
`fig-test-disc.cue`, `fig-test-disc.track1.bin` (MODE2/2352: ISO9660 with SYSTEM.CNF and
HELLO.EXE), `fig-test-disc.track2.bin` (audio: 5 s of a 441 Hz tone) and
`fig-test-disc.NOTICE.txt` (no spaces in the names: GitHub rewrites them in release assets).
`fig-test/tests/test_disc.rs` pins every file's hash and boots it to hello's golden. Every
`v*` release carries the four files and `hello.exe`, each with a `.sha256` (`release.yml`).

## Agreed points (IOS and Android, 2026-10-07)

1. **Callbacks only, no paths.** Callbacks cost one indirect call per 2352-byte sector (about
   150 a second at 2x speed) and need no file-system access from the core. Android can serve
   `read` with `pread` on a detached SAF fd (`ParcelFileDescriptor.detachFd`). Android builds
   the `FbFile` itself (ctx = the fd, read = a Rust pread trampoline), so there is no fd
   variant. On the app side, non-seekable SAF fds (cloud providers) are copied into app storage
   first.
2. **States without cards** (section 6). This departs from Pear's rule (c) on purpose.
3. **Default pads:** DualShock in digital mode on port 0 (games that need analog prompt for it,
   and the app's Analog button turns it on), port 1 empty.
4. **The fixed 60-frame lid-open hold** in `set_disc`, with no separate lid call.
5. **Rumble** in the generic shape the v1.2 doc asked for; the apps wire it later.

## Implementation notes (fig-ffi, M5)

Choices the doc leaves open, as implemented and tested in `fig-ffi/tests/abi.rs` (agreed
2026-10-07):
- `disc_id` is the boot file's name without directories and without `;1`, upper-cased (e.g.
  `SCUS_941.63`). A core created from an EXE reports `""`.
- A state from a core created from an EXE records the EXE's hash as its identity: another EXE's
  state is `FB_ERR_STATE`.
- `audio_read` paces by emulated cycles (48000 frames per 33868800 CPU cycles), not by frames
  times the frame rate: 60 frames from power-on give 48,117 frames of audio.
- A failed read (§4) stops the drive's read and fires its error cause: INT5 with stat bit 2
  (SeekError) and error byte 04h. psx-spx lists read errors under INT5 but says "Unknown which
  responses are sent in case of read errors?", so the two bytes are its one documented
  second-response error. Unverified on hardware (COMPAT).
- Follow-ups, not ABI changes: own test EXEs that echo the pad's bytes and switch display modes
  (today those tests drive the machine directly).

## History

- 2026-10-07: frozen (IOS and Android agreed).
- 2026-10-07: wording only, no ABI change: the test list's "a card write before
  the first frame leaves FLAG bit 3 clear" now reads "signals no swap (the card's power-on
  FLAG)", as §5 says; the golden, the test disc's file names and the implementation notes added.
