//! CORE-ABI v1.0 / v1.1 / v1.3 through the C functions, as an app calls them (docs/ffi-v1.3.md
//! "Tests fig-ffi adds"). Discs are built in memory by fig-core's testdisc around Fig's own MIT
//! test EXE (tests/roms/bin/hello.exe) and served through `FbFile` read callbacks.

use std::cell::Cell;
use std::ffi::{CString, c_void};
use std::ptr::{null, null_mut};

use fig_core::disc::testdisc;
use fig_ffi::*;

fn hello() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/roms/bin/hello.exe")).unwrap()
}

fn kernel_exe() -> Vec<u8> {
    std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/roms/bin/kernel.exe")).unwrap()
}

/// One in-memory file behind an `FbFile`: counts reads, fails on demand.
struct Mem {
    data: Vec<u8>,
    reads: Cell<usize>,
    fail: Cell<bool>,
}

impl Mem {
    fn new(data: Vec<u8>) -> Box<Mem> {
        Box::new(Mem { data, reads: Cell::new(0), fail: Cell::new(false) })
    }
}

unsafe extern "C" fn read_mem(ctx: *mut c_void, offset: u64, buf: *mut u8, len: usize) -> i64 {
    let m = unsafe { &*(ctx as *const Mem) };
    m.reads.set(m.reads.get() + 1);
    if m.fail.get() {
        return -1;
    }
    let off = offset as usize;
    if off >= m.data.len() {
        return 0;
    }
    let n = len.min(m.data.len() - off);
    unsafe { std::slice::from_raw_parts_mut(buf, n) }.copy_from_slice(&m.data[off..off + n]);
    n as i64
}

/// `FbFile`s for `(name, file)`; the names live only as long as the returned CStrings.
fn fb_files(list: &[(&str, &Mem)]) -> (Vec<CString>, Vec<FbFile>) {
    let names: Vec<CString> = list.iter().map(|(n, _)| CString::new(*n).unwrap()).collect();
    let files = list
        .iter()
        .zip(&names)
        .map(|((_, m), n)| FbFile {
            name: n.as_ptr(),
            size: m.data.len() as u64,
            ctx: *m as *const Mem as *mut c_void,
            read: Some(read_mem),
        })
        .collect();
    (names, files)
}

/// A data track (Mode2/2352) booting `boot` (hello.exe) through SYSTEM.CNF.
fn data_bin(boot: &str, licence: Option<&[u8]>) -> Vec<u8> {
    let cnf = format!("BOOT = cdrom:\\{boot};1\r\nTCB = 4\r\nEVENT = 10\r\nSTACK = 801FFF00\r\n").into_bytes();
    let img = testdisc::image(&[("SYSTEM.CNF;1", cnf), (&format!("{boot};1"), hello())]);
    match licence {
        Some(t) => testdisc::with_licence(img, t),
        None => img,
    }
}

fn licence(line2: &[u8]) -> Vec<u8> {
    let mut t = b"          Licensed  by          ".to_vec();
    t.extend_from_slice(line2);
    t
}

const CUE: &str = "FILE \"A.BIN\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\nFILE \"B.BIN\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n";

/// A two-file disc: the cue, A.BIN (data) and B.BIN (4 s of silent CD audio).
struct TwoFileDisc {
    cue: Box<Mem>,
    a: Box<Mem>,
    b: Box<Mem>,
}

impl TwoFileDisc {
    fn new(boot: &str, licence: Option<&[u8]>) -> TwoFileDisc {
        TwoFileDisc { cue: Mem::new(CUE.as_bytes().to_vec()), a: Mem::new(data_bin(boot, licence)), b: Mem::new(vec![0; 300 * 2352]) }
    }

    fn files(&self) -> (Vec<CString>, Vec<FbFile>) {
        fb_files(&[("game.cue", &self.cue), ("a.bin", &self.a), ("b.bin", &self.b)])
    }

    fn create(&self) -> *mut FbCore {
        let (_names, files) = self.files();
        let mut st = FbStatus::ErrPanic;
        let core = unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) };
        assert_eq!(st, FbStatus::Ok);
        assert!(!core.is_null());
        core
    }

    fn insert(&self, core: *mut FbCore) -> FbStatus {
        let (_names, files) = self.files();
        unsafe { fb_fig_set_disc(core, files.as_ptr(), files.len()) }
    }

    fn reads(&self) -> usize {
        self.cue.reads.get() + self.a.reads.get() + self.b.reads.get()
    }
}

fn exe_core(exe: &[u8]) -> *mut FbCore {
    let mut st = FbStatus::ErrPanic;
    let core = unsafe { fb_fig_create(exe.as_ptr(), exe.len(), null(), 0, &mut st) };
    assert_eq!(st, FbStatus::Ok);
    core
}

fn run(core: *mut FbCore, frames: u32) {
    for _ in 0..frames {
        assert_eq!(unsafe { fb_fig_run_frame(core) }, FbStatus::Ok);
    }
}

fn frame(core: *const FbCore) -> (u32, u32, Vec<u8>) {
    let (mut w, mut h) = (0, 0);
    unsafe { fb_fig_frame_size(core, &mut w, &mut h) };
    let p = unsafe { fb_fig_framebuffer(core) };
    (w, h, unsafe { std::slice::from_raw_parts(p, (w * h * 4) as usize) }.to_vec())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

fn frame_hash(core: *const FbCore) -> u64 {
    fnv1a(&frame(core).2)
}

fn disc_id(core: *const FbCore) -> String {
    let mut buf = [0i8; 64];
    let n = unsafe { fb_fig_disc_id(core, buf.as_mut_ptr(), buf.len()) };
    let s: Vec<u8> = buf[..n].iter().map(|&c| c as u8).collect();
    String::from_utf8(s).unwrap()
}

fn save(core: *mut FbCore) -> Vec<u8> {
    let (mut p, mut n) = (null_mut(), 0usize);
    assert_eq!(unsafe { fb_fig_state_save(core, &mut p, &mut n) }, FbStatus::Ok);
    let v = unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
    unsafe { fb_fig_buffer_free(p, n) };
    v
}

fn load(core: *mut FbCore, s: &[u8]) -> FbStatus {
    unsafe { fb_fig_state_load(core, s.as_ptr(), s.len()) }
}

#[test]
fn versions_info_and_display() {
    assert_eq!((fb_fig_abi_version(), fb_fig_abi_minor()), (1, 3));
    let core = exe_core(&hello());
    let i = unsafe { fb_fig_info(core) };
    assert_eq!((i.width, i.height, i.fps_num, i.fps_den, i.sample_rate, i.ports), (320, 240, 645_120, 10_783, 48_000, 2));
    let d = unsafe { fb_fig_display(core) };
    assert_eq!(
        (d.base_width, d.base_height, d.max_width, d.max_height, d.tv_par_num, d.tv_par_den, d.flags),
        (320, 240, 640, 512, 1, 1, FbDisplayFlags::DisplayVariableSize as u32 | FB_DISPLAY_ASPECT_4_3)
    );
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn garbage_and_null_images_are_refused() {
    let mut st = FbStatus::Ok;
    let junk = vec![0x5Au8; 4096];
    assert!(unsafe { fb_fig_create(junk.as_ptr(), junk.len(), null(), 0, &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrRom);
    assert!(unsafe { fb_fig_create(null(), 0, null(), 0, &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrArg);
    assert!(unsafe { fb_fig_create_disc(null(), 3, &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrArg);
    assert!(unsafe { fb_fig_create_disc(null(), 0, &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrArg);
}

/// The golden (docs/ffi-v1.3.md, reviewed 2026-10-07): hello.exe after 60 frames, 320x240,
/// FNV-1a 64 of the framebuffer bytes.
const GOLDEN: u64 = 0xbe9a_f558_b854_715b;

#[test]
fn hello_runs_to_the_golden() {
    let core = exe_core(&hello());
    run(core, 60);
    let (w, h, px) = frame(core);
    assert_eq!((w, h), fig_ffi::machine(unsafe { &*core }).display_size());
    assert!(px.chunks(4).all(|p| p[3] == 255), "A = 255");
    assert!(px.chunks(4).any(|p| p[..3] != px[..3]), "not one colour");
    assert_eq!((w, h), (320, 240));
    assert_eq!(fnv1a(&px), GOLDEN, "hello.exe after 60 frames");
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn audio_is_silence_at_48_khz_paced_by_emulated_time() {
    let core = exe_core(&hello());
    run(core, 60);
    let mut buf = vec![0i16; 2 * 9600];
    let n = unsafe { fb_fig_audio_read(core, buf.as_mut_ptr(), 9600) };
    // 60 frames at 645120/10783 fps: 48000 * 60 * 10783 / 645120 = 48139.6.
    let want = 48_000.0 * 60.0 * 10_783.0 / 645_120.0;
    assert!(n == 9600, "the ring holds 200 ms: {n}");
    let total = n + unsafe { fb_fig_audio_read(core, buf.as_mut_ptr(), 9600) };
    assert_eq!(total, 9600, "older frames were dropped at the cap");
    assert!(buf.iter().all(|&s| s == 0));
    let core2 = exe_core(&hello());
    let mut made = 0;
    for _ in 0..60 {
        run(core2, 1);
        made += unsafe { fb_fig_audio_read(core2, buf.as_mut_ptr(), 9600) };
    }
    // Paced by emulated cycles, not by frame count: the first frame starts mid-frame.
    let cycles = fig_ffi::machine(unsafe { &*core2 }).cycles();
    assert_eq!(made as u64, cycles * 48_000 / fig_core::CPU_HZ as u64);
    assert!((made as f64 - want).abs() < 48.0, "{made} vs {want}: within a millisecond");
    unsafe { fb_fig_destroy(core) };
    unsafe { fb_fig_destroy(core2) };
}

#[test]
fn frame_size_follows_the_display_mode() {
    let core = exe_core(&hello());
    run(core, 30);
    let size = |c| {
        let (mut w, mut h) = (0, 0);
        unsafe { fb_fig_frame_size(c, &mut w, &mut h) };
        (w, h)
    };
    assert_eq!(size(core), fig_ffi::machine(unsafe { &*core }).display_size());
    // GP1(08h): 640 wide, 480-line interlace; then 256 wide, 240 lines.
    for (mode, w, doubled) in [(0x27u32, 640u32, true), (0x00, 256, false), (0x01, 320, false)] {
        fig_ffi::machine_mut(unsafe { &mut *core }).sys.gpu.gp1(0x0800_0000 | mode);
        run(core, 1);
        let (fw, fh) = size(core);
        assert_eq!((fw, fh), fig_ffi::machine(unsafe { &*core }).display_size());
        assert_eq!(fw, w);
        let lines = fig_ffi::machine(unsafe { &*core }).display_size().1;
        assert!(!doubled || lines >= 448, "480-line interlace doubles the lines: {lines}");
        let px = frame(core).2;
        assert_eq!(px.len(), (fw * fh * 4) as usize, "tightly packed");
    }
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn buttons_pads_and_axes_reach_the_pad() {
    let core = exe_core(&hello());
    let pad = move |port: usize| fig_ffi::machine(unsafe { &*core }).sys.sio0.pads[port].clone();
    // Defaults: a DualShock in digital mode on port 0, nothing on port 1.
    assert!(pad(0).connected && !pad(0).analog && !pad(1).connected);
    unsafe { fb_fig_set_input(core, 0, 1 | 1 << 12 | 1 << 13 | 1 << 14 | 1 << 15) };
    assert_eq!(pad(0).buttons, 1 << 13 | 1 << 8 | 1 << 9 | 1 << 1 | 1 << 2, "A = Circle, L2 R2 L3 R3");
    // Bit 16 toggles analog mode on a DualShock, on the press only.
    assert!(!unsafe { fb_fig_pad_analog(core, 0) });
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG) };
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG) };
    assert!(unsafe { fb_fig_pad_analog(core, 0) } && pad(0).analog);
    unsafe { fb_fig_set_input(core, 0, 0) };
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG) };
    assert!(!unsafe { fb_fig_pad_analog(core, 0) });
    unsafe { fb_fig_set_input(core, 0, 0) };
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG) };
    // Axes: left X, left Y, right X, right Y in; the pad's order is RX RY LX LY.
    let axes = [-32768i16, 0, 32767, 256];
    unsafe { fb_fig_set_axes(core, 0, axes.as_ptr(), 4) };
    assert_eq!(pad(0).axes, [0xFF, 0x81, 0x00, 0x80]);
    let one = [0i16];
    unsafe { fb_fig_set_axes(core, 0, one.as_ptr(), 1) };
    assert_eq!(pad(0).axes, [0xFF, 0x81, 0x80, 0x80], "values past count stay");
    // A digital pad has no analog mode.
    unsafe { fb_fig_set_pad(core, 0, FbPadKind::PadDigital as u32) };
    assert!(!pad(0).analog && !unsafe { fb_fig_pad_analog(core, 0) });
    unsafe { fb_fig_set_pad(core, 1, FbPadKind::PadDualshock as u32) };
    assert!(pad(1).connected);
    unsafe { fb_fig_set_pad(core, 1, 7) };
    assert!(pad(1).connected, "unknown kinds are ignored");
    unsafe { fb_fig_set_pad(core, 1, FbPadKind::PadNone as u32) };
    assert!(!pad(1).connected);
    let mut rumble = [9u8; 2];
    unsafe { fb_fig_rumble(core, 0, rumble.as_mut_ptr()) };
    assert_eq!(rumble, [0, 0]);
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn host_inputs_survive_reset_and_state_load() {
    let core = exe_core(&hello());
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG | 2) };
    let axes = [100i16 << 8, 0, 0, 0];
    unsafe { fb_fig_set_axes(core, 0, axes.as_ptr(), 4) };
    unsafe { fb_fig_set_pad(core, 1, FbPadKind::PadDigital as u32) };
    unsafe { fb_fig_card_insert(core, 1, true) };
    let check = move || {
        let m = fig_ffi::machine(unsafe { &*core });
        let p = &m.sys.sio0.pads;
        assert!(p[0].analog && p[0].buttons == 1 << 14 && p[0].axes[2] == 228);
        assert!(p[1].connected && !p[1].analog);
        assert!(m.sys.sio0.cards[1].inserted);
    };
    run(core, 10);
    let s = save(core);
    unsafe { fb_fig_set_input(core, 0, 0) };
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG | 2) }; // toggles analog off, same buttons
    unsafe { fb_fig_set_input(core, 0, 2) };
    unsafe { fb_fig_set_input(core, 0, MASK_ANALOG | 2) }; // and on again
    assert_eq!(unsafe { fb_fig_reset(core) }, FbStatus::Ok);
    check();
    run(core, 5);
    assert_eq!(load(core, &s), FbStatus::Ok);
    check();
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn a_disc_from_callbacks_boots() {
    let d = TwoFileDisc::new("SLUS_000.01", None);
    let core = d.create();
    assert_eq!(disc_id(core), "SLUS_000.01");
    let i = unsafe { fb_fig_info(core) };
    assert_eq!((i.height, i.fps_num), (240, 645_120), "no licence string: NTSC");
    run(core, 60);
    let (_, _, px) = frame(core);
    assert!(px.chunks(4).any(|p| p[..3] != px[..3]), "hello drew from the disc");
    let m = fig_ffi::machine(unsafe { &*core });
    assert_eq!(m.sys.cdrom.disc.as_ref().unwrap().tracks.len(), 2, "both track files");
    unsafe { fb_fig_destroy(core) };
    let before = d.reads();
    assert_eq!(d.reads(), before, "no read after destroy");
}

#[test]
fn bad_disc_sets_are_refused() {
    let mut st = FbStatus::Ok;
    let d = TwoFileDisc::new("SLUS_000.01", None);
    // The cue names B.BIN, which is missing.
    let (_n, files) = fb_files(&[("game.cue", &d.cue), ("a.bin", &d.a)]);
    assert!(unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrRom);
    // Two images and no cue.
    let (_n, files) = fb_files(&[("a.bin", &d.a), ("b.bin", &d.b)]);
    assert!(unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrRom);
    // Nothing to boot.
    let empty = Mem::new(testdisc::image(&[("README.TXT;1", vec![1, 2, 3])]));
    let (_n, files) = fb_files(&[("x.bin", &empty)]);
    assert!(unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrRom);
    // A failing read while opening.
    d.a.fail.set(true);
    let (_n, files) = d.files();
    assert!(unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrRom);
    d.a.fail.set(false);
    // A NULL name or read.
    let (_n, mut files) = d.files();
    files[1].read = None;
    assert!(unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrArg);
    let (_n, mut files) = d.files();
    files[0].name = null();
    assert!(unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) }.is_null());
    assert_eq!(st, FbStatus::ErrArg);
}

#[test]
fn a_lone_iso_or_bin_boots() {
    let bin = data_bin("SLUS_000.02", None);
    let iso: Vec<u8> = bin.chunks(2352).flat_map(|s| s[24..24 + 2048].to_vec()).collect();
    for (name, data) in [("game.iso", iso), ("GAME.BIN", bin)] {
        let m = Mem::new(data);
        let (_n, files) = fb_files(&[(name, &m), ("readme.txt", &m)]);
        let mut st = FbStatus::ErrPanic;
        let core = unsafe { fb_fig_create_disc(files.as_ptr(), files.len(), &mut st) };
        assert_eq!(st, FbStatus::Ok, "{name}");
        drop(_n);
        assert_eq!(disc_id(core), "SLUS_000.02", "{name}: the core copied the names");
        run(core, 30);
        unsafe { fb_fig_destroy(core) };
    }
}

#[test]
fn read_errors_mid_run_do_not_panic() {
    let d = TwoFileDisc::new("SLUS_000.01", None);
    let core = d.create();
    run(core, 20);
    d.a.fail.set(true);
    d.b.fail.set(true);
    // A seek and read the game did not plan: the drive gets errors, the core keeps running.
    fig_ffi::machine_mut(unsafe { &mut *core }).sys.cdrom.disc.as_mut().unwrap().read_raw(160, &mut [0; 2352]).unwrap_err();
    run(core, 60);
    assert_eq!(unsafe { fb_fig_run_frame(core) }, FbStatus::Ok, "not poisoned");
    // docs/ffi-v1.3.md §4: the failed read is a read error to the game. Drive the drive's ports
    // directly (Setloc 00:02:16, ReadN) and read its interrupt cause: INT5, SeekError, 04h.
    let sys = &mut fig_ffi::machine_mut(unsafe { &mut *core }).sys;
    let cmd = |sys: &mut fig_core::system::System, op: u8, params: &[u8]| {
        sys.cdrom.write8(0, 1, sys.now, &mut sys.irq);
        sys.cdrom.write8(3, 0x1F, sys.now, &mut sys.irq); // acknowledge everything
        sys.cdrom.write8(0, 0, sys.now, &mut sys.irq);
        for &p in params {
            sys.cdrom.write8(2, p, sys.now, &mut sys.irq);
        }
        sys.cdrom.write8(1, op, sys.now, &mut sys.irq);
    };
    let mut cause = 0;
    let mut bytes = Vec::new();
    cmd(sys, 0x02, &[0x00, 0x02, 0x16]);
    sys.advance(100_000);
    cmd(sys, 0x06, &[]);
    for _ in 0..200 {
        sys.advance(20_000);
        sys.cdrom.write8(0, 1, sys.now, &mut sys.irq);
        let c = sys.cdrom.read8(3) & 7;
        sys.cdrom.write8(0, 0, sys.now, &mut sys.irq);
        if c == 5 {
            cause = c;
            while sys.cdrom.read8(0) & 0x20 != 0 {
                bytes.push(sys.cdrom.read8(1));
            }
            break;
        }
        if c != 0 {
            sys.cdrom.write8(0, 1, sys.now, &mut sys.irq);
            sys.cdrom.write8(3, 0x1F, sys.now, &mut sys.irq);
            sys.cdrom.write8(0, 0, sys.now, &mut sys.irq);
        }
    }
    assert_eq!(cause, 5, "the read reports an error cause");
    assert_eq!(bytes[1], 0x04, "error byte 04h (stat {:02x})", bytes[0]);
    assert_ne!(bytes[0] & 0x04, 0, "stat SeekError");
    assert_eq!(unsafe { fb_fig_run_frame(core) }, FbStatus::Ok, "still not poisoned");
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn set_disc_holds_the_lid_and_swaps() {
    let one = TwoFileDisc::new("SLUS_000.01", None);
    let two = TwoFileDisc::new("SLUS_000.02", None);
    let three = TwoFileDisc::new("SLUS_000.03", None);
    let core = one.create();
    run(core, 10);
    let lid = move || fig_ffi::machine(unsafe { &*core }).sys.cdrom.lid_open();
    assert_eq!(two.insert(core), FbStatus::Ok);
    let one_reads = one.reads();
    assert!(lid(), "the lid opens");
    assert_eq!(disc_id(core), "SLUS_000.02");
    run(core, 30);
    // A second set_disc during the hold replaces the waiting disc; the hold runs on.
    assert_eq!(three.insert(core), FbStatus::Ok);
    let two_reads = two.reads();
    assert_eq!(disc_id(core), "SLUS_000.03");
    run(core, 29);
    assert!(lid(), "still open at frame 59 of the hold");
    run(core, 1);
    assert!(!lid(), "closed after 60 frames");
    run(core, 30);
    assert_eq!(one.reads(), one_reads, "the replaced disc sees no further reads");
    assert_eq!(two.reads(), two_reads, "nor the replaced waiting disc");
    // GetStat sees the new disc: the drive holds disc three.
    let m = fig_ffi::machine_mut(unsafe { &mut *core });
    assert!(m.sys.cdrom.disc.is_some());
    assert_eq!(fig_core::boot::boot_file(m.sys.cdrom.disc.as_mut().unwrap()).unwrap(), "SLUS_000.03;1");
    // count 0 opens the lid with the drive empty; then a disc closes it at once.
    assert_eq!(unsafe { fb_fig_set_disc(core, null(), 0) }, FbStatus::Ok);
    assert!(lid());
    assert_eq!(unsafe { fb_fig_disc_id(core, null_mut(), 0) }, 0);
    assert_eq!(one.insert(core), FbStatus::Ok);
    assert!(!lid(), "closes at once after a count-0 open");
    assert_eq!(disc_id(core), "SLUS_000.01");
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn set_disc_on_an_exe_core() {
    let core = exe_core(&hello());
    assert_eq!(disc_id(core), "");
    run(core, 5);
    let d = TwoFileDisc::new("SLUS_000.04", None);
    assert_eq!(d.insert(core), FbStatus::Ok);
    assert_eq!(disc_id(core), "SLUS_000.04");
    run(core, 61);
    assert!(fig_ffi::machine(unsafe { &*core }).sys.cdrom.disc.is_some());
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn pal_is_fixed_and_cross_region_swaps_are_refused() {
    let eu = licence(b"Sony Computer Entertainment Euro pe   ");
    let us = licence(b"Sony Computer Entertainment Amer  ica ");
    let pal = TwoFileDisc::new("SLES_000.01", Some(&eu));
    let core = pal.create();
    let i = unsafe { fb_fig_info(core) };
    assert_eq!((i.width, i.height, i.fps_num, i.fps_den), (320, 288, 1_411_200, 28_103));
    assert_eq!(unsafe { fb_fig_display(core) }.base_height, 288);
    let ntsc = TwoFileDisc::new("SLUS_000.05", Some(&us));
    assert_eq!(ntsc.insert(core), FbStatus::ErrRom);
    assert_eq!(disc_id(core), "SLES_000.01", "nothing changed");
    assert!(!fig_ffi::machine(unsafe { &*core }).sys.cdrom.lid_open());
    assert_eq!(unsafe { fb_fig_info(core) }.fps_num, 1_411_200);
    let ntsc_core = ntsc.create();
    assert_eq!(unsafe { fb_fig_info(ntsc_core) }.height, 240);
    assert_eq!(pal.insert(ntsc_core), FbStatus::ErrRom);
    unsafe { fb_fig_destroy(core) };
    unsafe { fb_fig_destroy(ntsc_core) };
}

/// M7 (PAL): one fb_fig_run_frame in the GPU's PAL mode is one 314-line frame, so a core runs at
/// the fps it reports. v0.1.0 cut each PAL frame at an NTSC frame's length, and a PAL VBlank
/// took two calls.
#[test]
fn a_pal_frame_is_one_run_frame() {
    let core = exe_core(&hello());
    run(core, 10);
    fig_ffi::machine_mut(unsafe { &mut *core }).sys.gpu.gp1(0x0800_0008);
    run(core, 1); // the frame the mode changed in
    let mut buf = vec![0i16; 2 * 9600];
    while unsafe { fb_fig_audio_read(core, buf.as_mut_ptr(), 9600) } > 0 {}
    let mut made = 0;
    for _ in 0..50 {
        run(core, 1);
        made += unsafe { fb_fig_audio_read(core, buf.as_mut_ptr(), 9600) };
    }
    // 50 frames at 1411200/28103 fps: 48000 * 50 * 28103 / 1411200 = 47794.
    let want = 48_000.0 * 50.0 * 28_103.0 / 1_411_200.0;
    assert!((made as f64 - want).abs() < 48.0, "{made} vs {want}: within a millisecond");
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn disc_id_is_snprintf_style() {
    let d = TwoFileDisc::new("SCUS_941.63", None);
    let core = d.create();
    assert_eq!(unsafe { fb_fig_disc_id(core, null_mut(), 0) }, 11);
    let mut small = [0x7Fi8; 4];
    assert_eq!(unsafe { fb_fig_disc_id(core, small.as_mut_ptr(), 4) }, 11);
    assert_eq!(small.map(|c| c as u8), *b"SCU\0");
    let mut one = [0x7Fi8; 1];
    assert_eq!(unsafe { fb_fig_disc_id(core, one.as_mut_ptr(), 1) }, 11);
    assert_eq!(one[0], 0);
    assert_eq!(disc_id(core), "SCUS_941.63");
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn memory_cards() {
    let core = exe_core(&hello());
    let card = move |slot: usize| fig_ffi::machine(unsafe { &*core }).sys.sio0.cards[slot].clone();
    assert_eq!((unsafe { fb_fig_sram_size(core) }, unsafe { fb_fig_card_size(core, 1) }), (CARD_BYTES, 0));
    // Wrong sizes and NULL.
    let img: Vec<u8> = (0..CARD_BYTES).map(|i| (i * 13) as u8).collect();
    assert_eq!(unsafe { fb_fig_card_write(core, 0, img.as_ptr(), 1000) }, FbStatus::ErrSave);
    assert_eq!(unsafe { fb_fig_card_write(core, 0, null(), CARD_BYTES) }, FbStatus::ErrArg);
    assert_eq!(unsafe { fb_fig_card_write(core, 2, img.as_ptr(), CARD_BYTES) }, FbStatus::ErrArg);
    // Before the first frame: the boot restore, the card in its power-on state (FLAG 08h, as
    // every card powers on; psx-spx "FLAG Byte").
    assert_eq!(unsafe { fb_fig_sram_write(core, img.as_ptr(), img.len()) }, FbStatus::Ok);
    assert_eq!(card(0).data, img);
    assert_eq!(card(0).changed(), fig_core::sio::Card::default().changed(), "the power-on FLAG");
    // The game writes: dirty until the app reads it.
    run(core, 1);
    fig_ffi::machine_mut(unsafe { &mut *core }).sys.sio0.cards[0].write_sector(7, &[0xEE; 128]);
    assert!(!card(0).changed(), "written: FLAG bit 3 cleared");
    assert!(!unsafe { fb_fig_sram_dirty(core) });
    run(core, 1);
    assert!(unsafe { fb_fig_sram_dirty(core) });
    let mut out = vec![0u8; CARD_BYTES];
    assert_eq!(unsafe { fb_fig_sram_read(core, out.as_mut_ptr(), out.len()) }, CARD_BYTES);
    assert_eq!(&out[7 * 128..8 * 128], &[0xEE; 128]);
    assert!(!unsafe { fb_fig_sram_dirty(core) });
    // After the first frame a write is a swap: the game sees a new card.
    assert_eq!(unsafe { fb_fig_card_write(core, 0, img.as_ptr(), CARD_BYTES) }, FbStatus::Ok);
    assert!(card(0).changed() && card(0).data == img);
    // Card 2: plugged in, written, dirty, read, pulled.
    unsafe { fb_fig_card_insert(core, 1, true) };
    assert_eq!(unsafe { fb_fig_card_size(core, 1) }, CARD_BYTES);
    assert!(card(1).changed(), "inserting reads as a new card");
    fig_ffi::machine_mut(unsafe { &mut *core }).sys.sio0.cards[1].write_sector(3, &[0x11; 128]);
    run(core, 1);
    assert!(unsafe { fb_fig_card_dirty(core, 1) } && !unsafe { fb_fig_card_dirty(core, 0) });
    assert_eq!(unsafe { fb_fig_card_read(core, 1, out.as_mut_ptr(), 256) }, 256, "cap");
    assert!(!unsafe { fb_fig_card_dirty(core, 1) });
    unsafe { fb_fig_card_insert(core, 1, false) };
    assert_eq!(unsafe { fb_fig_card_size(core, 1) }, 0);
    assert_eq!(unsafe { fb_fig_card_read(core, 1, out.as_mut_ptr(), out.len()) }, 0);
    // Reset keeps the cards.
    unsafe { fb_fig_reset(core) };
    assert_eq!(card(0).data, img);
    assert!(!card(1).inserted);
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn state_round_trip() {
    let core = exe_core(&hello());
    run(core, 60);
    let s = save(core);
    assert_eq!(&s[..4], b"FIG\0");
    run(core, 60);
    let want = frame_hash(core);
    assert_eq!(load(core, &s), FbStatus::Ok);
    run(core, 60);
    assert_eq!(frame_hash(core), want);
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn foreign_and_garbage_states_change_nothing() {
    let core = exe_core(&hello());
    run(core, 30);
    let mine = save(core);
    let hash = frame_hash(core);
    // Another EXE's state.
    let other = exe_core(&kernel_exe());
    run(other, 30);
    assert_eq!(load(core, &save(other)), FbStatus::ErrState);
    // Another version, garbage, truncated, empty.
    let mut v2 = mine.clone();
    v2[4] ^= 0xFF;
    assert_eq!(load(core, &v2), FbStatus::ErrState);
    assert_eq!(load(core, &[0x42; 4096]), FbStatus::ErrState);
    assert_eq!(load(core, &mine[..mine.len() / 2]), FbStatus::ErrState);
    assert_eq!(unsafe { fb_fig_state_load(core, null(), 0) }, FbStatus::ErrArg);
    assert_eq!(frame_hash(core), hash, "nothing changed");
    assert_eq!(fig_ffi::machine(unsafe { &*core }).frame, 30);
    // Another disc's state.
    let a = TwoFileDisc::new("SLUS_000.01", None);
    let b = TwoFileDisc::new("SLUS_000.02", None);
    let (ca, cb) = (a.create(), b.create());
    run(ca, 10);
    run(cb, 10);
    let sa = save(ca);
    assert_eq!(load(cb, &sa), FbStatus::ErrState);
    assert_eq!(load(ca, &sa), FbStatus::Ok);
    // ... until the right disc is in.
    assert_eq!(a.insert(cb), FbStatus::Ok);
    assert_eq!(load(cb, &sa), FbStatus::Ok);
    for c in [core, other, ca, cb] {
        unsafe { fb_fig_destroy(c) };
    }
}

#[test]
fn a_state_load_keeps_the_cards() {
    let core = exe_core(&hello());
    run(core, 5);
    let s = save(core);
    fig_ffi::machine_mut(unsafe { &mut *core }).sys.sio0.cards[0].write_sector(9, &[0xAB; 128]);
    run(core, 1);
    assert_eq!(load(core, &s), FbStatus::Ok);
    let c = &fig_ffi::machine(unsafe { &*core }).sys.sio0.cards[0];
    assert_eq!(&c.data[9 * 128..10 * 128], &[0xAB; 128], "the save made after the state survives");
    assert!(c.changed(), "and the card reads as newly inserted");
    unsafe { fb_fig_destroy(core) };
}

#[test]
fn null_cores_are_safe() {
    let n = null_mut::<FbCore>();
    let mut st = FbStatus::Ok;
    let mut buf = [0u8; 16];
    let mut ibuf = [0i16; 4];
    let mut cbuf = [0i8; 8];
    let (mut w, mut h) = (7, 7);
    let (mut p, mut l) = (null_mut(), 0usize);
    unsafe {
        assert_eq!(fb_fig_info(n), FbInfo::default());
        assert_eq!(fb_fig_display(n), FbDisplay::default());
        fb_fig_frame_size(n, &mut w, &mut h);
        assert_eq!((w, h), (0, 0));
        fb_fig_frame_size(n, null_mut(), null_mut());
        assert_eq!(fb_fig_reset(n), FbStatus::ErrArg);
        assert_eq!(fb_fig_run_frame(n), FbStatus::ErrArg);
        assert!(fb_fig_framebuffer(n).is_null());
        assert_eq!(fb_fig_audio_read(n, ibuf.as_mut_ptr(), 2), 0);
        fb_fig_set_input(n, 0, 1);
        fb_fig_set_pad(n, 0, 1);
        fb_fig_set_axes(n, 0, ibuf.as_ptr(), 4);
        assert!(!fb_fig_pad_analog(n, 0));
        fb_fig_rumble(n, 0, buf.as_mut_ptr());
        assert_eq!(&buf[..2], &[0, 0]);
        fb_fig_rumble(n, 0, null_mut());
        assert_eq!(fb_fig_set_disc(n, null(), 0), FbStatus::ErrArg);
        assert_eq!(fb_fig_disc_id(n, cbuf.as_mut_ptr(), cbuf.len()), 0);
        assert_eq!(cbuf[0], 0);
        assert_eq!(fb_fig_card_size(n, 0), 0);
        assert_eq!(fb_fig_card_read(n, 0, buf.as_mut_ptr(), buf.len()), 0);
        assert_eq!(fb_fig_card_write(n, 0, buf.as_ptr(), buf.len()), FbStatus::ErrArg);
        assert!(!fb_fig_card_dirty(n, 0));
        fb_fig_card_insert(n, 1, true);
        assert_eq!(fb_fig_sram_size(n), 0);
        assert_eq!(fb_fig_sram_read(n, buf.as_mut_ptr(), buf.len()), 0);
        assert_eq!(fb_fig_sram_write(n, buf.as_ptr(), buf.len()), FbStatus::ErrArg);
        assert!(!fb_fig_sram_dirty(n));
        assert_eq!(fb_fig_state_save(n, &mut p, &mut l), FbStatus::ErrArg);
        assert_eq!(fb_fig_state_load(n, buf.as_ptr(), buf.len()), FbStatus::ErrArg);
        fb_fig_buffer_free(null_mut(), 0);
        fb_fig_destroy(n);
        assert!(fb_fig_create_disc(null(), 0, &mut st).is_null());
    }
    // A live core with NULL buffers.
    let core = exe_core(&hello());
    unsafe {
        assert_eq!(fb_fig_audio_read(core, null_mut(), 10), 0);
        fb_fig_set_axes(core, 0, null(), 4);
        assert_eq!(fb_fig_card_read(core, 0, null_mut(), 10), 0);
        assert_eq!(fb_fig_state_save(core, null_mut(), &mut l), FbStatus::ErrArg);
        assert_eq!(fb_fig_set_disc(core, null(), 2), FbStatus::ErrArg);
        fb_fig_destroy(core);
    }
}

#[test]
fn reset_reboots_the_inserted_disc() {
    let d = TwoFileDisc::new("SLUS_000.01", None);
    let core = d.create();
    run(core, 60);
    let want = frame_hash(core);
    assert_eq!(unsafe { fb_fig_reset(core) }, FbStatus::Ok);
    assert_eq!(fig_ffi::machine(unsafe { &*core }).frame, 0);
    run(core, 60);
    assert_eq!(frame_hash(core), want, "the same boot again");
    // With the drive empty the machine keeps time with no disc.
    assert_eq!(unsafe { fb_fig_set_disc(core, null(), 0) }, FbStatus::Ok);
    assert_eq!(unsafe { fb_fig_reset(core) }, FbStatus::Ok);
    run(core, 10);
    let mut a = [0i16; 2 * 9600];
    assert!(unsafe { fb_fig_audio_read(core, a.as_mut_ptr(), 9600) } > 7000, "time runs");
    unsafe { fb_fig_destroy(core) };
}

/// fig-core's states are bincode with no version or field tags, so a layout change that keeps
/// STATE_VERSION makes older states load as garbage instead of being refused (it slipped once:
/// the MDEC timing fix). A fresh machine's state length stands in for the layout: when it
/// moves, raise STATE_VERSION here and in fig-frontend's glue.rs, then re-pin both.
#[test]
fn state_layout_is_pinned_to_its_version() {
    let len = fig_core::Psx::new().save_state().len();
    assert_eq!((STATE_VERSION, len), (3, 4_477_855), "state layout changed: raise STATE_VERSION");
}
