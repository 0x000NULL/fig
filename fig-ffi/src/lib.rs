//! Fig's C ABI for the Fruit Basket mobile apps: `fb_fig_*`, as specified by fruit-basket-ios
//! `docs/CORE-ABI.md`: all of v1.0 and v1.1, plus Fig's additive v1.3 (frozen 2026-10-07 in
//! `docs/ffi-v1.3.md`): a frame that always fills 4:3, buttons past bit 11, pads and analog axes,
//! discs read through `FbFile` callbacks with disc swap, two memory cards, and states without
//! media. Nothing of v1.2 (one screen, no touch, no lid). This crate is an rlib; each app's one
//! native library links it. Never add frontend dependencies here: it must build for
//! aarch64-apple-ios(-sim) and aarch64-linux-android.
//!
//! Every function accepts a NULL core and returns an error or zero. No panic crosses the
//! boundary: each body runs under `catch_unwind`, and a panic poisons the core, so every later
//! call returns `FB_ERR_PANIC` or zero until `fb_fig_destroy`.
//!
//! The frame is the GPU's displayed picture (256-640 by 1-512), converted here once per frame
//! into a 640 x 512 RGBA buffer whose pointer never moves, tightly packed at its current size.
//! Buttons, pad kinds, the analog mode, axes and card insertion are host inputs: the core keeps
//! the last values the app set and re-applies them after a reset and a state load.
//!
//! Sound: the SPU's 44.1 kHz output, resampled to 48 kHz (Catmull-Rom, 35 input samples of
//! latency: the SPU runs up to 32 samples behind the CPU) and paced exactly: 48000 stereo frames
//! per emulated second.
//!
//! # Safety
//!
//! The functions are `unsafe` because they take raw pointers. Every pointer must be NULL or valid
//! for the documented length for the duration of the call; a core must come from `fb_fig_create`
//! or `fb_fig_create_disc`, not yet destroyed, and be used from one thread at a time. A state
//! buffer goes back through `fb_fig_buffer_free` with the length it was returned with. An
//! `FbFile`'s `ctx` and `read` must stay valid while the core holds that disc (docs/ffi-v1.3.md).

#![allow(clippy::missing_safety_doc)] // the shared contract above covers every function

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

use fig_core::Psx;
use fig_core::disc::Disc;
use fig_core::disc::{DATA, DiscError, LEAD_IN, SectorSource, cue};
use fig_core::sio::{CARD_SIZE, Card};

pub const ABI_VERSION: u32 = 1;
/// The minor CORE-ABI version Fig implements (v1.3).
pub const ABI_MINOR: u32 = 3;
/// The core's version string, for the apps' about screens.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What `fb_fig_audio_read` produces.
pub const SAMPLE_RATE: u32 = 48_000;
/// Input samples the resampler lags the CPU by: the SPU's batch plus the interpolation's three.
const RESAMPLE_DELAY: u64 = fig_core::spu::BATCH + 3;
/// The audio ring keeps at most this many stereo frames (200 ms); older ones are dropped.
pub const AUDIO_CAP: usize = SAMPLE_RATE as usize / 5;
/// The largest frame: 640 x 512 (the widest dot clock, VRAM's height).
pub const MAX_WIDTH: u32 = 640;
pub const MAX_HEIGHT: u32 = 512;
/// The largest picture the core can hand over: 640x512 RGBA (VRAM height; docs/ffi-v1.3.md).
pub const MAX_FRAME_BYTES: usize = (MAX_WIDTH * MAX_HEIGHT * 4) as usize;
/// The base picture the app scales: 320 x 240 NTSC, 320 x 288 PAL.
pub const BASE_WIDTH: u32 = 320;
pub const BASE_HEIGHT_NTSC: u32 = 240;
pub const BASE_HEIGHT_PAL: u32 = 288;
/// The CPU clock (33868800 Hz) over 263 lines of 2152.5 cycles, reduced.
pub const FPS_NTSC: (u32, u32) = (645_120, 10_783);
/// The CPU clock over 314 lines of 2148 cycles, reduced.
pub const FPS_PAL: (u32, u32) = (1_411_200, 28_103);
const CPU_HZ: u64 = 33_868_800;
/// A memory card image: 128 KiB.
pub const CARD_BYTES: usize = CARD_SIZE;
/// Fig's state format: magic, version, then the media identity and the machine.
pub const STATE_MAGIC: [u8; 4] = *b"FIG\0";
/// Raise whenever the machine's serialized layout changes (fig-core states carry no version).
pub const STATE_VERSION: u32 = 3;
/// The volume's primary descriptor (ISO9660: sector 16 of the data track).
const PVD_SECTOR: u32 = 16;
/// The largest cue sheet `create_disc` reads.
const CUE_MAX: u64 = 1 << 20;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbStatus {
    Ok = 0,
    ErrArg = 1,
    ErrRom = 2,
    ErrBios = 3,
    ErrState = 4,
    ErrSave = 5,
    ErrPanic = 6,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FbInfo {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub sample_rate: u32,
    pub ports: u32,
}

/// CORE-ABI v1.1 `FbDisplayFlags`, unchanged (fbcore's `assert_v1_1_types!`). Fig's 4:3 bit is
/// the v1.3 constant [`FB_DISPLAY_ASPECT_4_3`], not a variant here.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbDisplayFlags {
    DisplayVariableSize = 1 << 0,
}

/// v1.3. In `FbDisplay.flags`: every frame fills a 4:3 picture, whatever its size.
pub const FB_DISPLAY_ASPECT_4_3: u32 = 2; // 1 << 1

/// CORE-ABI v1.1 `FbDisplay`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FbDisplay {
    pub base_width: u32,
    pub base_height: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub tv_par_num: u32,
    pub tv_par_den: u32,
    pub flags: u32,
}

/// v1.3: what is plugged into a port.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbPadKind {
    /// Nothing plugged in.
    PadNone = 0,
    /// SCPH-1080: ID 41h.
    PadDigital = 1,
    /// SCPH-1200: digital (41h) or analog (73h).
    PadDualshock = 2,
}

/// v1.3 `FbFile`: one file of a disc image, read through the app's callback.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FbFile {
    /// UTF-8 file name without directories, as a cue's FILE line names it.
    pub name: *const c_char,
    /// Bytes.
    pub size: u64,
    /// The app's handle.
    pub ctx: *mut c_void,
    /// Reads `len` bytes at `offset` into `buf`; returns the bytes read (fewer only at the end
    /// of the file), or a negative value on an I/O error.
    pub read: Option<unsafe extern "C" fn(*mut c_void, u64, *mut u8, usize) -> i64>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<FbFile>() == 32);

type ReadFn = unsafe extern "C" fn(*mut c_void, u64, *mut u8, usize) -> i64;

/// One file's callback.
#[derive(Clone, Copy)]
struct Callback {
    ctx: *mut c_void,
    read: ReadFn,
}

/// The disc's files, read through the app's callbacks. A failed or short read is a disc read
/// error to the core (the drive skips the sector, as on a scratched disc); it never panics.
struct CallbackSource(Vec<Callback>);

// SAFETY: the core is driven from one thread at a time (CORE-ABI), and the callbacks are only
// called from inside an fb_fig_ call, on the thread that made it; the app keeps ctx valid while
// the core holds the disc. `Send` is only needed because `SectorSource` requires it.
unsafe impl Send for CallbackSource {}

impl SectorSource for CallbackSource {
    fn read_at(&mut self, file: usize, offset: u64, buf: &mut [u8]) -> Result<(), DiscError> {
        let cb = self.0.get(file).ok_or_else(|| DiscError::Io(format!("no file {file}")))?;
        let n = unsafe { (cb.read)(cb.ctx, offset, buf.as_mut_ptr(), buf.len()) };
        if n < 0 || n as usize != buf.len() {
            return Err(DiscError::Io(format!("file {file}: read of {} at {offset} gave {n}", buf.len())));
        }
        Ok(())
    }
}

/// A file handed over in an `FbFile` array, its name copied.
struct Named {
    name: String,
    size: u64,
    cb: Callback,
}

/// The inserted disc as the app sees it: its `disc_id`, a hash of its PVD sector and its region.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DiscInfo {
    id: String,
    pvd: u64,
    pal: bool,
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

fn ends_with_ci(name: &str, ext: &str) -> bool {
    name.len() >= ext.len() && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

/// A path's last component (cue FILE lines may carry directories).
fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Copies an `FbFile` array: `ErrArg` for a NULL array (count > 0), name or read.
unsafe fn named_files(files: *const FbFile, count: usize) -> Result<Vec<Named>, FbStatus> {
    if files.is_null() {
        return Err(FbStatus::ErrArg);
    }
    let files = unsafe { std::slice::from_raw_parts(files, count) };
    files
        .iter()
        .map(|f| {
            let read = f.read.ok_or(FbStatus::ErrArg)?;
            if f.name.is_null() {
                return Err(FbStatus::ErrArg);
            }
            let name = unsafe { CStr::from_ptr(f.name) }.to_string_lossy().into_owned();
            Ok(Named { name, size: f.size, cb: Callback { ctx: f.ctx, read } })
        })
        .collect()
}

/// Builds the disc from its files (docs/ffi-v1.3.md §4): the cue and every file it names, or
/// one lone .iso / .bin. Anything else is `ErrRom`. Checks there is something to boot.
fn open_disc(files: Vec<Named>) -> Result<(Disc, DiscInfo), FbStatus> {
    let rom = |_| FbStatus::ErrRom;
    let mut disc = if let Some(cue_file) = files.iter().find(|f| ends_with_ci(&f.name, ".cue")) {
        if cue_file.size > CUE_MAX {
            return Err(FbStatus::ErrRom);
        }
        let mut text = vec![0u8; cue_file.size as usize];
        CallbackSource(vec![cue_file.cb]).read_at(0, 0, &mut text).map_err(rom)?;
        let text = String::from_utf8_lossy(&text);
        let mut order = Vec::new();
        let sheet = cue::parse(&text, |name| {
            let want = base_name(name);
            let i = files.iter().position(|f| f.name.eq_ignore_ascii_case(want)).ok_or_else(|| DiscError::NotFound(name.to_string()))?;
            order.push(i);
            Ok(files[i].size)
        })
        .map_err(rom)?;
        let source = CallbackSource(order.iter().map(|&i| files[i].cb).collect());
        Disc::new(sheet.tracks, Box::new(source))
    } else {
        let mut images = files.iter().filter(|f| ends_with_ci(&f.name, ".iso") || ends_with_ci(&f.name, ".bin"));
        let (Some(f), None) = (images.next(), images.next()) else { return Err(FbStatus::ErrRom) };
        let source = Box::new(CallbackSource(vec![f.cb]));
        if ends_with_ci(&f.name, ".iso") {
            Disc::from_iso(f.size, source)
        } else {
            let text = "FILE \"x\" BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:00\n";
            let sheet = cue::parse(text, |_| Ok(f.size)).map_err(rom)?;
            Disc::new(sheet.tracks, source)
        }
    };
    let path = fig_core::boot::boot_file(&mut disc).map_err(|_| FbStatus::ErrRom)?;
    let id = base_name(&path).split(';').next().unwrap_or_default().to_ascii_uppercase();
    let mut pvd = [0u8; DATA];
    let pvd = match disc.read_data(LEAD_IN + PVD_SECTOR, &mut pvd) {
        Ok(()) => fnv1a(&pvd),
        Err(_) => 0,
    };
    let pal = disc.licence_region() == b'E';
    Ok((disc, DiscInfo { id, pvd, pal }))
}

/// A CORE-ABI mask bit (by position: A = Circle east, B = Cross south, X = Triangle north,
/// Y = Square west, L/R = L1/R1, then L2 R2 L3 R3) and the pad's bit it drives (sio::Pad order).
const MASK_TO_PAD: [(u32, u16); 16] = [
    (0, 13),  // A: CIRCLE
    (1, 14),  // B: CROSS
    (2, 0),   // Select
    (3, 3),   // Start
    (4, 5),   // Right
    (5, 7),   // Left
    (6, 4),   // Up
    (7, 6),   // Down
    (8, 11),  // R: R1
    (9, 10),  // L: L1
    (10, 12), // X: TRIANGLE
    (11, 15), // Y: SQUARE
    (12, 8),  // L2
    (13, 9),  // R2
    (14, 1),  // L3
    (15, 2),  // R3
];
/// Bit 16: the DualShock's Analog (mode) button.
pub const MASK_ANALOG: u32 = 1 << 16;

/// The pad's held buttons for a CORE-ABI mask.
pub fn pad_buttons(mask: u32) -> u16 {
    MASK_TO_PAD.iter().filter(|(b, _)| mask & (1 << b) != 0).fold(0, |p, &(_, pad)| p | 1 << pad)
}

/// An axis (-32768..32767, 0 = centre) as the pad's byte: `(v >> 8) + 128`.
pub fn axis_byte(v: i16) -> u8 {
    ((v >> 8) + 128) as u8
}

/// One emulated PlayStation behind an opaque `FbCore*`.
pub struct FbCore {
    psx: Psx,
    poisoned: Cell<bool>,
    /// The PS-X EXE a core was created from, for reset (None for a disc core).
    exe: Option<Vec<u8>>,
    /// The region, fixed at create.
    pal: bool,
    /// The disc the app last inserted (also while a swap holds the lid open); None when the
    /// drive is empty.
    disc: Option<DiscInfo>,
    /// RGBA8888, allocated once at 640 x 512; the frame at `frame` size, tightly packed.
    rgba: Vec<u8>,
    scratch: Vec<u8>,
    frame: (u32, u32),
    audio: VecDeque<[i16; 2]>,
    /// 48 kHz frames made since power-on.
    made: u64,
    /// The SPU's 44.1 kHz frames still needed by the resampler; `in_base` is the index of the
    /// first (SPU samples since power-on).
    input: VecDeque<[i16; 2]>,
    in_base: u64,
    chunk: Vec<[i16; 2]>,
    /// A card was written by the game since the last read of it by the app.
    card_dirty: [Cell<bool>; 2],
    // Host inputs, re-applied after reset and state load.
    masks: [u32; 2],
    kinds: [FbPadKind; 2],
    analog: [bool; 2],
    axes: [[i16; 4]; 2],
}

impl FbCore {
    fn new(psx: Psx, exe: Option<Vec<u8>>, disc: Option<DiscInfo>) -> FbCore {
        let pal = disc.as_ref().is_some_and(|d| d.pal);
        let mut core = FbCore {
            psx,
            poisoned: Cell::new(false),
            exe,
            pal,
            disc,
            rgba: vec![0; MAX_FRAME_BYTES],
            scratch: Vec::with_capacity(MAX_FRAME_BYTES),
            frame: (0, 0),
            audio: VecDeque::with_capacity(AUDIO_CAP),
            made: 0,
            input: VecDeque::with_capacity(4096),
            in_base: 0,
            chunk: Vec::with_capacity(2048),
            card_dirty: [Cell::new(false), Cell::new(false)],
            masks: [0; 2],
            kinds: [FbPadKind::PadDualshock, FbPadKind::PadNone],
            analog: [false; 2],
            axes: [[0; 4]; 2],
        };
        core.apply_host_inputs();
        core.convert_frame();
        core
    }

    /// Hands the app's pads, buttons, analog mode and axes to the machine.
    fn apply_host_inputs(&mut self) {
        for port in 0..2 {
            let pad = &mut self.psx.sys.sio0.pads[port];
            pad.connected = self.kinds[port] != FbPadKind::PadNone;
            pad.dualshock = self.kinds[port] == FbPadKind::PadDualshock;
            pad.analog = pad.dualshock && self.analog[port];
            pad.buttons = pad_buttons(self.masks[port]);
            let [lx, ly, rx, ry] = self.axes[port].map(axis_byte);
            pad.axes = [rx, ry, lx, ly];
        }
    }

    /// The identity a state records: the inserted disc's, or (for an EXE core with the drive
    /// empty) a hash of the EXE.
    fn identity(&self) -> (String, u64) {
        match (&self.disc, &self.exe) {
            (Some(d), _) => (d.id.clone(), d.pvd),
            (None, Some(exe)) => (String::new(), fnv1a(exe)),
            (None, None) => (String::new(), 0),
        }
    }

    /// Power cycle: a fresh machine booting the inserted disc (or the EXE, the disc staying in
    /// the drive), keeping the cards (contents and insertion) and the host inputs.
    fn reset(&mut self) {
        let cards = self.psx.sys.sio0.cards.clone();
        let disc = self.psx.take_disc();
        let mut psx = Psx::new();
        let booted = match (&self.exe, disc) {
            (Some(exe), disc) => {
                let ok = psx.boot_exe(exe).is_ok();
                psx.close_lid(disc);
                ok
            }
            (None, Some(disc)) => psx.boot_disc(disc).is_ok(),
            (None, None) => false,
        };
        if !booted {
            // Nothing to boot (the drive is empty): the machine keeps time with a black picture.
            psx.sys.kernel.halted = Some("no disc".into());
        }
        for (slot, c) in psx.sys.sio0.cards.iter_mut().zip(&cards) {
            let mut fresh = Card::with_data(&c.data);
            fresh.inserted = c.inserted;
            fresh.dirty = c.dirty;
            *slot = fresh;
        }
        self.psx = psx;
        self.audio.clear();
        self.made = 0;
        self.input.clear();
        self.in_base = 0;
        self.apply_host_inputs();
        self.convert_frame();
    }

    fn state_save(&self) -> Vec<u8> {
        let (id, pvd) = self.identity();
        let mut out = Vec::with_capacity(4 << 20);
        out.extend_from_slice(&STATE_MAGIC);
        out.extend_from_slice(&STATE_VERSION.to_le_bytes());
        out.extend_from_slice(&(id.len() as u32).to_le_bytes());
        out.extend_from_slice(id.as_bytes());
        out.extend_from_slice(&pvd.to_le_bytes());
        out.extend_from_slice(&self.psx.save_state());
        out
    }

    fn load_state(&mut self, data: &[u8]) -> FbStatus {
        let Some(machine) = parse_state(data, &self.identity()) else { return FbStatus::ErrState };
        if self.psx.load_state(machine).is_err() {
            return FbStatus::ErrState;
        }
        // Audio queued before the load belongs to the old timeline.
        self.audio.clear();
        self.made = self.psx.cycles() * SAMPLE_RATE as u64 / CPU_HZ;
        self.input.clear();
        self.in_base = self.psx.sys.spu.samples;
        self.apply_host_inputs();
        self.convert_frame();
        FbStatus::Ok
    }

    fn convert_frame(&mut self) {
        let (w, h) = self.psx.display_size();
        let (w, h) = (w.min(MAX_WIDTH), h.min(MAX_HEIGHT));
        self.psx.display_rgba(&mut self.scratch);
        let n = (w * h * 4) as usize;
        self.rgba[..n].copy_from_slice(&self.scratch[..n]);
        self.frame = (w, h);
    }

    fn run_frame(&mut self) {
        self.psx.run_frame();
        // The game may switch the mode (config command 44h): the host's copy follows the pad.
        for (a, pad) in self.analog.iter_mut().zip(&self.psx.sys.sio0.pads) {
            *a = pad.analog;
        }
        for (cell, card) in self.card_dirty.iter().zip(self.psx.sys.sio0.cards.iter_mut()) {
            if card.dirty {
                card.dirty = false;
                cell.set(true);
            }
        }
        self.psx.drain_audio(&mut self.chunk);
        self.input.extend(self.chunk.drain(..));
        let target = self.psx.cycles() * SAMPLE_RATE as u64 / CPU_HZ;
        while self.made < target {
            let f = self.resample(self.made);
            self.audio.push_back(f);
            self.made += 1;
        }
        // Keep the four inputs the next output can use.
        let keep_from = (self.made * 147 / 160).saturating_sub(RESAMPLE_DELAY + 1);
        while self.in_base < keep_from && !self.input.is_empty() {
            self.input.pop_front();
            self.in_base += 1;
        }
        let excess = self.audio.len().saturating_sub(AUDIO_CAP);
        self.audio.drain(..excess);
        self.convert_frame();
    }

    /// 48 kHz frame `k`: at input time k * 147/160, `RESAMPLE_DELAY` samples late so its four
    /// neighbours have all been made (output k is due at cycle k * CPU_HZ/48000, when input
    /// k * 147/160 is, and the SPU runs up to a batch behind).
    fn resample(&self, k: u64) -> [i16; 2] {
        const T: i64 = 160;
        let pos = k * 147;
        let p = (pos / 160) as i64;
        let t = (pos % 160) as i64;
        let at = |i: i64| -> [i16; 2] {
            let j = i - self.in_base as i64;
            if j < 0 { [0, 0] } else { self.input.get(j as usize).copied().unwrap_or([0, 0]) }
        };
        let d = RESAMPLE_DELAY as i64;
        let (x0, x1, x2, x3) = (at(p - d - 1), at(p - d), at(p - d + 1), at(p - d + 2));
        let mut out = [0i16; 2];
        for c in 0..2 {
            let (a, b, d, e) = (x0[c] as i64, x1[c] as i64, x2[c] as i64, x3[c] as i64);
            let poly = (d - a) * T * T + t * ((2 * a - 5 * b + 4 * d - e) * T + t * (3 * (b - d) + e - a));
            out[c] = (b + t * poly / (2 * T * T * T)).clamp(-0x8000, 0x7FFF) as i16;
        }
        out
    }

    fn info(&self) -> FbInfo {
        let (fps_num, fps_den) = if self.pal { FPS_PAL } else { FPS_NTSC };
        let height = if self.pal { BASE_HEIGHT_PAL } else { BASE_HEIGHT_NTSC };
        FbInfo { width: BASE_WIDTH, height, fps_num, fps_den, sample_rate: SAMPLE_RATE, ports: 2 }
    }

    fn display(&self) -> FbDisplay {
        FbDisplay {
            base_width: BASE_WIDTH,
            base_height: if self.pal { BASE_HEIGHT_PAL } else { BASE_HEIGHT_NTSC },
            max_width: MAX_WIDTH,
            max_height: MAX_HEIGHT,
            tv_par_num: 1,
            tv_par_den: 1,
            flags: FbDisplayFlags::DisplayVariableSize as u32 | FB_DISPLAY_ASPECT_4_3,
        }
    }

    fn set_disc(&mut self, files: Option<Vec<Named>>) -> FbStatus {
        let Some(files) = files else {
            drop(self.psx.open_lid());
            self.disc = None;
            return FbStatus::Ok;
        };
        let (disc, info) = match open_disc(files) {
            Ok(d) => d,
            Err(e) => return e,
        };
        if info.pal != self.pal {
            return FbStatus::ErrRom;
        }
        self.psx.swap_disc(disc);
        self.disc = Some(info);
        FbStatus::Ok
    }

    fn card(&self, slot: u32) -> Option<&Card> {
        self.psx.sys.sio0.cards.get(slot as usize)
    }
}

/// Splits a state into its machine bytes, if its magic, version and identity match.
fn parse_state<'a>(data: &'a [u8], want: &(String, u64)) -> Option<&'a [u8]> {
    let take = |d: &'a [u8], n: usize| (d.len() >= n).then(|| d.split_at(n));
    let (magic, rest) = take(data, 4)?;
    let (version, rest) = take(rest, 4)?;
    let (len, rest) = take(rest, 4)?;
    if magic != STATE_MAGIC || u32::from_le_bytes(version.try_into().ok()?) != STATE_VERSION {
        return None;
    }
    let (id, rest) = take(rest, u32::from_le_bytes(len.try_into().ok()?) as usize)?;
    let (pvd, machine) = take(rest, 8)?;
    let pvd = u64::from_le_bytes(pvd.try_into().ok()?);
    (id == want.0.as_bytes() && pvd == want.1).then_some(machine)
}

/// The machine behind a core, for this crate's tests (not part of the C ABI).
#[doc(hidden)]
pub fn machine(core: &FbCore) -> &Psx {
    &core.psx
}

/// The machine behind a core, mutable, for this crate's tests (not part of the C ABI).
#[doc(hidden)]
pub fn machine_mut(core: &mut FbCore) -> &mut Psx {
    &mut core.psx
}

/// Run `f` on a live core: `dead` for NULL or a poisoned core, and on a panic (which poisons it).
unsafe fn with_ref<T>(core: *const FbCore, dead: T, f: impl FnOnce(&FbCore) -> T) -> T {
    let Some(c) = (unsafe { core.as_ref() }) else { return dead };
    if c.poisoned.get() {
        return dead;
    }
    match catch_unwind(AssertUnwindSafe(|| f(c))) {
        Ok(v) => v,
        Err(_) => {
            c.poisoned.set(true);
            dead
        }
    }
}

unsafe fn with_mut<T>(core: *mut FbCore, dead: T, f: impl FnOnce(&mut FbCore) -> T) -> T {
    let Some(c) = (unsafe { core.as_mut() }) else { return dead };
    if c.poisoned.get() {
        return dead;
    }
    match catch_unwind(AssertUnwindSafe(|| f(&mut *c))) {
        Ok(v) => v,
        Err(_) => {
            c.poisoned.set(true);
            dead
        }
    }
}

/// The status for a call on `core` that cannot run: NULL is a bad argument, poisoned a panic.
unsafe fn dead_status(core: *const FbCore) -> FbStatus {
    if core.is_null() { FbStatus::ErrArg } else { FbStatus::ErrPanic }
}

/// The status for a bad argument: `FB_ERR_ARG`, or `FB_ERR_PANIC` if the core is poisoned.
unsafe fn bad_arg(core: *const FbCore) -> FbStatus {
    match unsafe { core.as_ref() } {
        Some(c) if c.poisoned.get() => FbStatus::ErrPanic,
        _ => FbStatus::ErrArg,
    }
}

unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if ptr.is_null() || len == 0 { None } else { Some(unsafe { std::slice::from_raw_parts(ptr, len) }) }
}

fn give(core: Option<FbCore>, status: FbStatus, out: *mut FbStatus) -> *mut FbCore {
    let (ptr, status) = match core {
        Some(c) => (Box::into_raw(Box::new(c)), FbStatus::Ok),
        None => (std::ptr::null_mut(), status),
    };
    if let Some(out) = unsafe { out.as_mut() } {
        *out = status;
    }
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn fb_fig_abi_version() -> u32 {
    ABI_VERSION
}

/// v1.1+: 3.
#[unsafe(no_mangle)]
pub extern "C" fn fb_fig_abi_minor() -> u32 {
    ABI_MINOR
}

/// Create a core from a PS-X EXE in memory, direct-booted, NTSC, with the drive empty. `bios` is
/// ignored (HLE kernel only, never a BIOS); anything that is not a PS-X EXE is `FB_ERR_ROM`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_create(
    rom: *const u8,
    rom_len: usize,
    _bios: *const u8,
    _bios_len: usize,
    out: *mut FbStatus,
) -> *mut FbCore {
    let Some(rom) = (unsafe { bytes(rom, rom_len) }) else { return give(None, FbStatus::ErrArg, out) };
    let core = catch_unwind(|| {
        let mut psx = Psx::new();
        psx.boot_exe(rom).ok()?;
        Some(FbCore::new(psx, Some(rom.to_vec()), None))
    });
    give(core.ok().flatten(), FbStatus::ErrRom, out)
}

/// v1.3. Create a core from a disc's files (a cue and every file it names, or one lone .iso or
/// .bin) and direct-boot it. The region is the disc's, fixed for the core's lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_create_disc(files: *const FbFile, count: usize, out: *mut FbStatus) -> *mut FbCore {
    let named = match unsafe { named_files(files, count) } {
        Ok(n) if !n.is_empty() => n,
        Ok(_) => return give(None, FbStatus::ErrArg, out),
        Err(e) => return give(None, e, out),
    };
    let core = catch_unwind(AssertUnwindSafe(|| {
        let (disc, info) = open_disc(named)?;
        let mut psx = Psx::new();
        psx.boot_disc(disc).map_err(|_| FbStatus::ErrRom)?;
        Ok(FbCore::new(psx, None, Some(info)))
    }));
    match core {
        Ok(Ok(c)) => give(Some(c), FbStatus::Ok, out),
        Ok(Err(e)) => give(None, e, out),
        Err(_) => give(None, FbStatus::ErrRom, out),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_destroy(core: *mut FbCore) {
    if !core.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(core) })));
    }
}

/// 320 x 240 (PAL 288), NTSC 645120/10783 fps (PAL 1411200/28103), 48 kHz, two ports.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_info(core: *const FbCore) -> FbInfo {
    unsafe { with_ref(core, FbInfo::default(), FbCore::info) }
}

/// v1.1. Constant: base 320 x 240 (PAL 288), max 640 x 512, pixel aspect 1/1, variable size and
/// always 4:3 (`FB_DISPLAY_ASPECT_4_3`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_display(core: *const FbCore) -> FbDisplay {
    unsafe { with_ref(core, FbDisplay::default(), FbCore::display) }
}

/// v1.1. The frame `fb_fig_framebuffer` holds now; a NULL or poisoned core writes 0 x 0. NULL
/// pointers are skipped.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_frame_size(core: *const FbCore, width: *mut u32, height: *mut u32) {
    let (w, h) = unsafe { with_ref(core, (0, 0), |c| c.frame) };
    if let Some(p) = unsafe { width.as_mut() } {
        *p = w;
    }
    if let Some(p) = unsafe { height.as_mut() } {
        *p = h;
    }
}

/// Power cycle: the inserted disc (or the EXE) boots again. The cards keep their contents and
/// insertion; buttons, pads and axes stay as the app last set them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_reset(core: *mut FbCore) -> FbStatus {
    let dead = unsafe { dead_status(core) };
    unsafe {
        with_mut(core, dead, |c| {
            c.reset();
            FbStatus::Ok
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_run_frame(core: *mut FbCore) -> FbStatus {
    let dead = unsafe { dead_status(core) };
    unsafe {
        with_mut(core, dead, |c| {
            c.run_frame();
            FbStatus::Ok
        })
    }
}

/// The frame, RGBA8888, `frame_size` pixels, row stride width * 4. The pointer is the same for
/// the core's lifetime (a 640 x 512 buffer).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_framebuffer(core: *const FbCore) -> *const u8 {
    unsafe { with_ref(core, std::ptr::null(), |c| c.rgba.as_ptr()) }
}

/// Stereo frames at 48 kHz, interleaved L, R (silence until the SPU).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_audio_read(core: *mut FbCore, out: *mut i16, max_frames: usize) -> usize {
    if out.is_null() || max_frames == 0 {
        return 0;
    }
    unsafe {
        with_mut(core, 0, |c| {
            let n = max_frames.min(c.audio.len());
            let dst = std::slice::from_raw_parts_mut(out.cast::<[i16; 2]>(), n);
            for (d, s) in dst.iter_mut().zip(c.audio.drain(..n)) {
                *d = s;
            }
            n
        })
    }
}

/// Ports 0 and 1: bits 0-11 by position (A Circle, B Cross, Select, Start, Right, Left, Up,
/// Down, R1, L1, X Triangle, Y Square), 12-15 L2 R2 L3 R3, 16 the DualShock's Analog button
/// (a press toggles its mode). A host input: kept across reset and state load.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_set_input(core: *mut FbCore, port: u32, mask: u32) {
    if port > 1 {
        return;
    }
    unsafe {
        with_mut(core, (), |c| {
            let p = port as usize;
            let pressed = mask & !c.masks[p] & MASK_ANALOG != 0;
            c.masks[p] = mask;
            c.apply_host_inputs();
            if pressed {
                // The pad decides: a game's lock (config command 44h) holds against the button.
                let pad = &mut c.psx.sys.sio0.pads[p];
                pad.press_analog();
                c.analog[p] = pad.analog;
            }
        })
    }
}

/// v1.3. What is plugged into a port (`FbPadKind`); other values are ignored. Defaults: port 0
/// a DualShock in digital mode, port 1 nothing. A new pad starts in digital mode. A host input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_set_pad(core: *mut FbCore, port: u32, kind: u32) {
    let kind = match kind {
        0 => FbPadKind::PadNone,
        1 => FbPadKind::PadDigital,
        2 => FbPadKind::PadDualshock,
        _ => return,
    };
    if port > 1 {
        return;
    }
    unsafe {
        with_mut(core, (), |c| {
            if c.kinds[port as usize] != kind {
                c.analog[port as usize] = false;
            }
            c.kinds[port as usize] = kind;
            c.apply_host_inputs();
        })
    }
}

/// v1.3. `count` axes for a port: left X, left Y, right X, right Y (Fig reads 4); -32768..32767,
/// 0 = centre, Y positive down. Values past `count` are left as they were. A host input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_set_axes(core: *mut FbCore, port: u32, axes: *const i16, count: u32) {
    if port > 1 || axes.is_null() || count == 0 {
        return;
    }
    let values = unsafe { std::slice::from_raw_parts(axes, count.min(4) as usize) };
    unsafe {
        with_mut(core, (), |c| {
            c.axes[port as usize][..values.len()].copy_from_slice(values);
            c.apply_host_inputs();
        })
    }
}

/// v1.3. True while the pad's analog LED is lit: the Analog button (mask bit 16) unless the game
/// locked it, or the game's own choice (config command 44h).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_pad_analog(core: *const FbCore, port: u32) -> bool {
    if port > 1 {
        return false;
    }
    unsafe { with_ref(core, false, |c| c.kinds[port as usize] == FbPadKind::PadDualshock && c.analog[port as usize]) }
}

/// v1.3. The DualShock's motors after the last frame: [small 0/255, large 0-255]; zero for other
/// pads and until the game turns them on.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_rumble(core: *const FbCore, port: u32, out: *mut u8) {
    if out.is_null() {
        return;
    }
    let v = unsafe {
        with_ref(core, [0u8; 2], |c| {
            let p = port as usize;
            if p > 1 || c.kinds[p] != FbPadKind::PadDualshock { [0, 0] } else { c.psx.sys.sio0.pads[p].motors }
        })
    };
    unsafe { std::slice::from_raw_parts_mut(out, 2).copy_from_slice(&v) };
}

/// v1.3. Swaps the disc: count 0 opens the lid and leaves the drive empty; with files the core
/// inserts that disc and closes the lid (holding it open 60 frames first if it was closed; a
/// second call during the hold replaces the waiting disc; after a count-0 open it closes at
/// once). A disc of the other region, or one `create_disc` would refuse, is `FB_ERR_ROM` and
/// changes nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_set_disc(core: *mut FbCore, files: *const FbFile, count: usize) -> FbStatus {
    let dead = unsafe { dead_status(core) };
    let named = if count == 0 {
        None
    } else {
        match unsafe { named_files(files, count) } {
            Ok(n) => Some(n),
            Err(_) => return unsafe { bad_arg(core) },
        }
    };
    unsafe { with_mut(core, dead, |c| c.set_disc(named)) }
}

/// v1.3. The inserted disc's boot file (e.g. "SCUS_941.63"), snprintf style: the full length
/// without the NUL is returned whatever `cap` is; at most cap - 1 bytes are copied and the
/// string is NUL-terminated when cap > 0. 0 with no disc or an EXE.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_disc_id(core: *const FbCore, out: *mut c_char, cap: usize) -> usize {
    let id = unsafe { with_ref(core, String::new(), |c| c.disc.as_ref().map(|d| d.id.clone()).unwrap_or_default()) };
    if !out.is_null() && cap > 0 {
        let n = id.len().min(cap - 1);
        let dst = unsafe { std::slice::from_raw_parts_mut(out.cast::<u8>(), cap) };
        dst[..n].copy_from_slice(&id.as_bytes()[..n]);
        dst[n] = 0;
    }
    id.len()
}

/// v1.3. 131072 while a card is in `slot` (0 or 1), else 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_card_size(core: *const FbCore, slot: u32) -> usize {
    unsafe { with_ref(core, 0, |c| c.card(slot).filter(|k| k.inserted).map_or(0, |_| CARD_BYTES)) }
}

/// v1.3. Copies the card in `slot` (up to `cap` bytes) and clears its dirty flag.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_card_read(core: *const FbCore, slot: u32, out: *mut u8, cap: usize) -> usize {
    if out.is_null() || cap == 0 {
        return 0;
    }
    unsafe {
        with_ref(core, 0, |c| {
            let Some(card) = c.card(slot).filter(|k| k.inserted) else { return 0 };
            let n = cap.min(CARD_BYTES);
            std::slice::from_raw_parts_mut(out, n).copy_from_slice(&card.data[..n]);
            c.card_dirty[slot as usize].set(false);
            n
        })
    }
}

/// v1.3. Replaces the card in `slot` with exactly 131072 bytes (`FB_ERR_SAVE` otherwise). Before
/// the first frame it is the boot restore (the card in its power-on state); after it, a swap
/// the game sees as a new card. Insertion is unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_card_write(core: *mut FbCore, slot: u32, data: *const u8, len: usize) -> FbStatus {
    let dead = unsafe { dead_status(core) };
    if data.is_null() || slot > 1 {
        return unsafe { bad_arg(core) };
    }
    if len != CARD_BYTES {
        return unsafe { with_ref(core, dead, |_| FbStatus::ErrSave) };
    }
    let data = unsafe { std::slice::from_raw_parts(data, len) };
    unsafe {
        with_mut(core, dead, |c| {
            let running = c.psx.frame > 0;
            let card = &mut c.psx.sys.sio0.cards[slot as usize];
            let mut fresh = Card::with_data(data);
            fresh.inserted = card.inserted;
            if running {
                fresh.mark_new();
            }
            *card = fresh;
            c.card_dirty[slot as usize].set(false);
            FbStatus::Ok
        })
    }
}

/// v1.3. True if the game wrote the card in `slot` since the app last read it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_card_dirty(core: *const FbCore, slot: u32) -> bool {
    if slot > 1 {
        return false;
    }
    unsafe { with_ref(core, false, |c| c.card_dirty[slot as usize].get()) }
}

/// v1.3. Plugs a card into `slot` (the game sees a new card) or pulls it out. A host input:
/// kept across reset and state load.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_card_insert(core: *mut FbCore, slot: u32, inserted: bool) {
    if slot > 1 {
        return;
    }
    unsafe {
        with_mut(core, (), |c| {
            let card = &mut c.psx.sys.sio0.cards[slot as usize];
            if inserted && !card.inserted {
                card.mark_new();
            }
            card.inserted = inserted;
        })
    }
}

/// Memory card 1 (slot 0): 131072 while it is in.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_sram_size(core: *const FbCore) -> usize {
    unsafe { fb_fig_card_size(core, 0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_sram_read(core: *const FbCore, out: *mut u8, cap: usize) -> usize {
    unsafe { fb_fig_card_read(core, 0, out, cap) }
}

/// Memory card 1: exactly 131072 bytes, as `fb_fig_card_write`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_sram_write(core: *mut FbCore, data: *const u8, len: usize) -> FbStatus {
    unsafe { fb_fig_card_write(core, 0, data, len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_sram_dirty(core: *const FbCore) -> bool {
    unsafe { fb_fig_card_dirty(core, 0) }
}

/// Fig's own versioned state (magic `FIG`, version, the inserted disc's identity, the machine):
/// no disc and no card contents. Free it with `fb_fig_buffer_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_state_save(core: *mut FbCore, out: *mut *mut u8, out_len: *mut usize) -> FbStatus {
    let dead = unsafe { dead_status(core) };
    if out.is_null() || out_len.is_null() {
        return unsafe { bad_arg(core) };
    }
    unsafe {
        with_mut(core, dead, |c| {
            let buf = c.state_save().into_boxed_slice();
            *out_len = buf.len();
            *out = Box::into_raw(buf).cast::<u8>();
            FbStatus::Ok
        })
    }
}

/// See `fb_fig_state_save`. A state from another game, another disc or another version, or
/// garbage, is `FB_ERR_STATE` and changes nothing. The disc and the cards stay (a card that
/// differs from the state's reads as newly inserted); the host inputs are re-applied.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_state_load(core: *mut FbCore, data: *const u8, len: usize) -> FbStatus {
    let dead = unsafe { dead_status(core) };
    let Some(data) = (unsafe { bytes(data, len) }) else {
        return unsafe { bad_arg(core) };
    };
    unsafe { with_mut(core, dead, |c| c.load_state(data)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fb_fig_buffer_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_match_core_abi() {
        use std::mem::{align_of, offset_of, size_of};
        assert_eq!((size_of::<FbInfo>(), align_of::<FbInfo>()), (24, 4));
        assert_eq!((size_of::<FbDisplay>(), align_of::<FbDisplay>()), (28, 4));
        assert_eq!(size_of::<FbStatus>(), 4);
        assert_eq!(size_of::<FbPadKind>(), 4);
        assert_eq!(FbDisplayFlags::DisplayVariableSize as u32, 1);
        assert_eq!(FB_DISPLAY_ASPECT_4_3, 1 << 1);
        assert_eq!((FbPadKind::PadNone as u32, FbPadKind::PadDigital as u32, FbPadKind::PadDualshock as u32), (0, 1, 2));
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            (size_of::<FbFile>(), offset_of!(FbFile, name), offset_of!(FbFile, size), offset_of!(FbFile, ctx), offset_of!(FbFile, read)),
            (32, 0, 8, 16, 24)
        );
    }

    #[test]
    fn fps_is_the_reduced_clock_over_cycles() {
        // NTSC: 263 lines of 2152.5 cycles; PAL: 314 lines of 2148.
        assert_eq!(FPS_NTSC.0 as u64 * 263 * 4305, FPS_NTSC.1 as u64 * CPU_HZ * 2);
        assert_eq!(FPS_PAL.0 as u64 * 314 * 2148, FPS_PAL.1 as u64 * CPU_HZ);
    }

    #[test]
    fn masks_map_by_position() {
        // A = Circle (13), B = Cross (14), X = Triangle (12), Y = Square (15).
        assert_eq!(pad_buttons(1), 1 << 13);
        assert_eq!(pad_buttons(2), 1 << 14);
        assert_eq!(pad_buttons(1 << 10), 1 << 12);
        assert_eq!(pad_buttons(1 << 11), 1 << 15);
        assert_eq!(pad_buttons(1 << 12 | 1 << 13 | 1 << 14 | 1 << 15), 1 << 8 | 1 << 9 | 1 << 1 | 1 << 2);
        assert_eq!(pad_buttons(MASK_ANALOG), 0, "bit 16 is no pad bit");
        assert_eq!(pad_buttons(0xFFFF).count_ones(), 16);
    }

    #[test]
    fn axes_map_to_pad_bytes() {
        assert_eq!((axis_byte(-32768), axis_byte(0), axis_byte(32767)), (0x00, 0x80, 0xFF));
    }

    #[test]
    fn disc_ids_drop_directories_and_versions() {
        assert_eq!(base_name("TEKKEN3\\SLUS_004.02;1").split(';').next(), Some("SLUS_004.02"));
        assert_eq!(base_name("SLUS_000.67;1"), "SLUS_000.67;1");
    }
}
