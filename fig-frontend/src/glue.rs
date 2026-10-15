//! How `fig_core` plugs into the generic frontend traits: [`Console`] (the machine plus the
//! host's buttons, the picture and the silence the core makes until M6), the slot and save
//! traits through [`Machine`], and the library's [`PsxPlatform`].
//!
//! The PS1's frame has the display mode's size (256 to 640 dots across, 240 or 480 lines). The
//! game window stretches it to 4:3, whatever its size (CORE-ABI v1.3's picture rule); everything
//! else (slot pictures, thumbnails, the library) works on a fixed 4:3 copy, 256x192 BGR555,
//! [`Console::picture`]: each of its dots is the average of the frame's dots under it.
//!
//! Memory card 1 is a raw 128 KB `.mcd` per game (`<data dir>/fig/cards/<game>.mcd`, never
//! beside the disc), the `SaveRam` of [`Machine`]; slot 2 stays empty. A game is the disc's file
//! stem without its `(Disc N)`, so every disc of a set shares one card. A state keeps the live
//! cards (`Psx::load_state`): loading a slot never rolls a save back.

use crate::library::{Art, Platform, RomInfo};
use crate::saves::SaveRam;
use crate::slots::{SlotFormat, Snapshot};
use anyhow::{Context, Result};
use fig_core::Psx;
use fig_core::sio::Card;
use std::path::{Path, PathBuf};

/// The fixed picture of the frontend (slots, library art, thumbnails): 4:3.
pub const PIC_W: usize = 256;
pub const PIC_H: usize = 192;

/// fig-core's save-state format. `Psx::save_state` is bincode of the machine with no version
/// field of its own, so the frontend's slot header carries this number: raise it whenever
/// fig-core's state layout changes, so older slots are listed as an older version, not loaded.
pub const STATE_VERSION: u32 = 3;

/// Fig's slot files: `FIG `, [`STATE_VERSION`], a 256x192 BGR555 picture.
pub const PSX_SLOTS: SlotFormat =
    SlotFormat { magic: *b"FIG ", core_version: STATE_VERSION, emulator: env!("CARGO_PKG_VERSION"), frame_w: PIC_W, frame_h: PIC_H };

/// Where a session that quits mid-game keeps its place (`<disc>.s9.state`): past the eight
/// slots, so the slot lists never show it.
pub const RESUME_SLOT: u8 = 9;

/// The library's only system tag.
pub const SYSTEM_PSX: &str = "psx";

/// The game a disc belongs to, for its memory card: the file stem without `(Disc N)`, so the
/// discs of a set share their card. `Final Fantasy VII (USA) (Disc 2).cue` -> `Final Fantasy VII
/// (USA)`.
pub fn game_key(rom: &Path) -> String {
    let stem = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "game".into());
    let mut out = String::with_capacity(stem.len());
    let mut rest = stem.as_str();
    while let Some(i) = rest.find("(Disc ") {
        let tail = &rest[i..];
        match tail.find(')') {
            Some(j) if tail[6..j].trim().chars().all(|c| c.is_ascii_alphanumeric()) => {
                out.push_str(&rest[..i]);
                rest = &tail[j + 1..];
            }
            _ => {
                out.push_str(&rest[..i + 1]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    let key = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if key.is_empty() { stem } else { key }
}

/// Memory card 1 of `rom`'s game in `cards_dir`.
pub fn card_path(cards_dir: &Path, rom: &Path) -> PathBuf {
    cards_dir.join(format!("{}.mcd", game_key(rom)))
}

/// A stick axis (-32768..32767, 0 = centre) as the pad's byte (00h..FFh, 80h = centre), as
/// fig-ffi's `axis_byte` makes it.
pub fn axis_byte(v: i16) -> u8 {
    ((v >> 8) + 128) as u8
}

/// 0RGB -> BGR555 (the top 5 of each 8 bits).
pub fn bgr555(p: u32) -> u16 {
    (((p >> 19) & 31) | ((p >> 11) & 31) << 5 | ((p >> 3) & 31) << 10) as u16
}

/// A game in the frontend: the machine, the disc image it plays, the host's inputs for it (the
/// buttons, the controller kind and its analog mode, re-applied after every reset and state
/// load, CORE-ABI's rule (d)) and its last picture.
pub struct Console {
    pub psx: Psx,
    /// The disc image (or EXE) in the drive.
    pub image: PathBuf,
    buttons: u16,
    /// Port 1 holds a DualShock (else the digital pad, fig-core's default, which the headless
    /// runs, the bench and the compat checkpoints keep), and its analog mode is on.
    dualshock: bool,
    analog: bool,
    /// The DualShock's sticks as the host holds them: left X, left Y, right X, right Y,
    /// -32768..32767, 0 = centre, Y positive down (basket-app's `Gamepads::axes`, CORE-ABI's
    /// convention).
    axes: [i16; 4],
    /// The last frame, 0RGB, `frame_w` x `frame_h`.
    frame: Vec<u32>,
    frame_w: usize,
    frame_h: usize,
    rgba: Vec<u8>,
}

impl Console {
    pub fn new(psx: Psx, image: &Path) -> Console {
        let mut c = Console {
            psx,
            image: image.to_path_buf(),
            buttons: 0,
            dualshock: false,
            analog: false,
            axes: [0; 4],
            frame: Vec::new(),
            frame_w: 0,
            frame_h: 0,
            rgba: Vec::new(),
        };
        c.refresh_frame();
        c
    }

    /// Opens a disc image (.cue, .chd, .iso, .bin), a playlist (.m3u: its first disc goes in the
    /// drive) or a PS-X EXE and direct-boots it.
    pub fn open(image: &Path) -> Result<Console> {
        let psx = fig_test::open(image)?;
        let disc = if is_playlist(image) { fig_test::playlist(image)?.remove(0) } else { image.to_path_buf() };
        Ok(Console::new(psx, &disc))
    }

    pub fn run_frame(&mut self) {
        self.psx.run_frame();
        // The game may switch the mode (config command 44h): the host's copy follows the pad.
        self.analog = self.psx.sys.sio0.pads[0].analog;
        self.refresh_frame();
    }

    /// Hands the host's inputs to pad 1.
    fn apply_pad(&mut self) {
        let pad = &mut self.psx.sys.sio0.pads[0];
        pad.dualshock = self.dualshock;
        pad.analog = self.dualshock && self.analog;
        // The pad's byte order: right X, right Y, left X, left Y (centred axes give 80h, the
        // core's default, so a host that never moves them changes nothing).
        let [lx, ly, rx, ry] = self.axes.map(axis_byte);
        pad.axes = [rx, ry, lx, ly];
        self.psx.set_buttons(self.buttons);
    }

    /// The sticks (`axes`' order and range). The pad reports them in analog mode.
    pub fn set_axes(&mut self, axes: [i16; 4]) {
        if self.axes != axes {
            self.axes = axes;
            self.apply_pad();
        }
    }

    /// The DualShock's analog mode is on (the game's choice or the Analog button's).
    pub fn analog(&self) -> bool {
        self.dualshock && self.analog
    }

    /// Plugs a DualShock (true) or the digital pad into port 1. A new pad starts in digital mode.
    pub fn set_dualshock(&mut self, on: bool) {
        if self.dualshock != on {
            self.dualshock = on;
            self.analog = false;
            self.apply_pad();
        }
    }

    /// The DualShock's Analog button: switches its mode unless the game locked it. Returns
    /// whether the analog mode is on afterwards, or `None` without a DualShock.
    pub fn press_analog(&mut self) -> Option<bool> {
        if !self.dualshock {
            return None;
        }
        let pad = &mut self.psx.sys.sio0.pads[0];
        pad.press_analog();
        self.analog = pad.analog;
        Some(self.analog)
    }

    /// The DualShock's motors as the game left them: small (0 or 255), large (0-255); zero for
    /// the digital pad.
    pub fn motors(&self) -> [u8; 2] {
        if self.dualshock { self.psx.sys.sio0.pads[0].motors } else { [0, 0] }
    }

    /// Take the displayed picture from VRAM.
    fn refresh_frame(&mut self) {
        let (w, h) = self.psx.display_size();
        self.psx.display_rgba(&mut self.rgba);
        self.frame_w = w as usize;
        self.frame_h = h as usize;
        self.frame.clear();
        self.frame.extend(self.rgba.as_chunks::<4>().0.iter().map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32));
    }

    /// Audio made since the last call, the SPU's stereo frames at `config::AUDIO_RATE` (44.1 kHz,
    /// one per 768 CPU cycles), appended to `out`.
    pub fn drain_audio(&mut self, out: &mut Vec<[i16; 2]>) {
        self.psx.drain_audio(out);
    }

    /// The buttons held (pad 1, `input::PSX_BUTTONS` order).
    pub fn set_buttons(&mut self, mask: u16) {
        self.buttons = mask & crate::input::ALL;
        self.apply_pad();
    }

    /// Power cycle: the same disc booted afresh; the memory cards (contents and dirty flags) and
    /// the host's buttons stay. A card reads as newly inserted after the power-on, as on the
    /// console.
    pub fn reset(&mut self) -> Result<()> {
        let mut psx = fig_test::open(&self.image)?;
        for (new, old) in psx.sys.sio0.cards.iter_mut().zip(&self.psx.sys.sio0.cards) {
            let mut c = Card::with_data(&old.data);
            c.inserted = old.inserted;
            c.dirty = old.dirty;
            *new = c;
        }
        self.psx = psx;
        self.analog = false;
        self.apply_pad();
        self.refresh_frame();
        Ok(())
    }

    /// Put another disc in the drive (multi-disc games): the machine runs on with it.
    pub fn swap_disc(&mut self, image: &Path) -> Result<()> {
        let disc = fig_test::open_disc(image)?;
        // The door opens, stays open for fig_core::SWAP_OPEN_FRAMES, then closes on the new disc.
        self.psx.swap_disc(disc);
        self.image = image.to_path_buf();
        Ok(())
    }

    pub fn frame_count(&self) -> u64 {
        self.psx.frame
    }

    pub fn save_state(&self) -> Vec<u8> {
        self.psx.save_state()
    }

    /// Load a state (the machine is untouched on failure); the live memory cards stay (fig-core
    /// keeps them), the host's buttons are re-applied and the picture is the state's.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.load_state_keep_picture(data)?;
        self.refresh_frame();
        Ok(())
    }

    /// [`Console::load_state`] without taking the state's picture (run-ahead shows the later one).
    pub fn load_state_keep_picture(&mut self, data: &[u8]) -> Result<(), String> {
        self.psx.load_state(data)?;
        // The state's analog mode is the game's (it may have set it); the kind is the host's.
        self.analog = self.psx.sys.sio0.pads[0].analog;
        self.apply_pad();
        Ok(())
    }

    /// The last frame as the console shows it: 0RGB, at its own size.
    pub fn frame(&self) -> (&[u32], usize, usize) {
        (&self.frame, self.frame_w, self.frame_h)
    }

    /// The frontend's picture: the frame filled into 256x192 (each dot the average of the
    /// frame's dots it covers), 0RGB.
    pub fn picture_0rgb(&self) -> Vec<u32> {
        fit_4_3(&self.frame, self.frame_w, self.frame_h)
    }

    /// The frontend's picture as BGR555 (slot files).
    pub fn picture(&self) -> Vec<u16> {
        self.picture_0rgb().into_iter().map(bgr555).collect()
    }

    /// The frontend's picture as packed RGB8 (the launcher's slot `.png`, title captures).
    pub fn picture_rgb(&self) -> Vec<u8> {
        self.picture_0rgb().into_iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, p as u8]).collect()
    }

    /// The disc's serial (`SLUS-00067`) from its boot file, else `EXE`.
    pub fn code(&self) -> String {
        code_of(self.psx.boot.as_ref().and_then(|b| b.path.as_deref()))
    }

    /// Card 1 changed since the last call.
    pub fn save_dirty(&mut self) -> bool {
        std::mem::take(&mut self.psx.sys.sio0.cards[0].dirty)
    }

    /// Card 1's contents, while it is inserted.
    pub fn save_data(&self) -> Option<Vec<u8>> {
        let c = &self.psx.sys.sio0.cards[0];
        c.inserted.then(|| c.data.clone())
    }

    /// Insert a card image in slot 1 (short images are padded, long ones cut at 128 KB).
    pub fn load_save(&mut self, data: &[u8]) {
        if data.len() != fig_core::sio::CARD_SIZE {
            eprintln!("warning: a {}-byte card image is not 128 KB; using it padded or cut", data.len());
        }
        self.psx.sys.sio0.cards[0] = Card::with_data(data);
    }
}

/// `fw` x `fh` 0RGB -> 256x192 0RGB, each dot the box average of the source dots under it.
pub fn fit_4_3(src: &[u32], fw: usize, fh: usize) -> Vec<u32> {
    let mut out = vec![0u32; PIC_W * PIC_H];
    if fw == 0 || fh == 0 || src.len() < fw * fh {
        return out;
    }
    for y in 0..PIC_H {
        let (y0, y1) = (y * fh / PIC_H, ((y + 1) * fh / PIC_H).max(y * fh / PIC_H + 1));
        for x in 0..PIC_W {
            let (x0, x1) = (x * fw / PIC_W, ((x + 1) * fw / PIC_W).max(x * fw / PIC_W + 1));
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for sy in y0..y1.min(fh) {
                for &p in &src[sy * fw + x0..sy * fw + x1.min(fw)] {
                    r += p >> 16 & 0xFF;
                    g += p >> 8 & 0xFF;
                    b += p & 0xFF;
                    n += 1;
                }
            }
            let n = n.max(1);
            out[y * PIC_W + x] = ((r + n / 2) / n) << 16 | ((g + n / 2) / n) << 8 | ((b + n / 2) / n);
        }
    }
    out
}

/// A running machine as the generic save and slot code sees it (the traits are foreign, so a
/// local wrapper carries the impls).
pub struct Machine<'a> {
    pub c: &'a mut Console,
    /// The picture as BGR555, made when `Snapshot::picture` first asks for it.
    picture: std::cell::OnceCell<Vec<u16>>,
}

impl<'a> Machine<'a> {
    pub fn new(c: &'a mut Console) -> Self {
        Machine { c, picture: std::cell::OnceCell::new() }
    }
}

impl Snapshot for Machine<'_> {
    fn save_state(&self) -> Vec<u8> {
        self.c.save_state()
    }
    fn load_state(&mut self, body: &[u8]) -> Result<(), String> {
        self.c.load_state(body)
    }
    fn frame_count(&self) -> u64 {
        self.c.frame_count()
    }
    fn picture(&self) -> &[u16] {
        self.picture.get_or_init(|| self.c.picture())
    }
    /// The slot's `.png` for the Fruit Basket launcher: the 4:3 picture.
    fn picture_rgb(&self) -> Option<Vec<u8>> {
        Some(self.c.picture_rgb())
    }
}

impl SaveRam for Machine<'_> {
    fn save_dirty(&mut self) -> bool {
        self.c.save_dirty()
    }
    fn save_data(&self) -> Option<Vec<u8>> {
        self.c.save_data()
    }
    fn load_save(&mut self, data: &[u8]) {
        self.c.load_save(data);
    }
}

/// The slots of `rom`.
pub fn scan_slots(rom: &Path) -> crate::slots::SlotSet {
    PSX_SLOTS.scan(rom)
}

/// The serial a boot file names (`cdrom:\SLUS_000.67;1` -> `SLUS-00067`), else `EXE` for a bare
/// PS-X EXE, else `DISC`.
pub fn code_of(boot_path: Option<&str>) -> String {
    let Some(p) = boot_path else { return "EXE".to_string() };
    let name = p.rsplit(['\\', '/', ':']).next().unwrap_or(p);
    let name = name.split(';').next().unwrap_or(name).to_ascii_uppercase();
    let mut parts = name.splitn(2, ['_', '-']);
    match (parts.next(), parts.next()) {
        (Some(pre), Some(num)) if pre.len() == 4 && pre.chars().all(|c| c.is_ascii_alphabetic()) => {
            let digits: String = num.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() { "DISC".to_string() } else { format!("{pre}-{digits}") }
        }
        _ => "DISC".to_string(),
    }
}

/// The library's save id: every disc may use memory card 1.
pub fn save_kind() -> String {
    "card".to_string()
}

/// Longer save name for the library details row.
pub fn save_name(save: &str) -> &'static str {
    match save {
        "card" => "memory card",
        _ => "no save",
    }
}

/// The system on a case's label.
pub fn system_tag() -> &'static str {
    "PS"
}

/// Frames a title capture runs (20 s of game time: past the licence screens and logos most
/// discs open with, before most attract modes).
pub const CAPTURE_FRAMES: u32 = 1200;

/// `path` is an `.m3u` playlist (one library entry for a multi-disc game).
pub fn is_playlist(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u"))
}

/// A path for comparing library entries with playlist lines: `.` and `..` resolved by name, and
/// lowercase on Windows (whose file names ignore case).
pub fn same_file_key(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    if cfg!(windows) { PathBuf::from(out.to_string_lossy().to_lowercase()) } else { out }
}

/// The discs every playlist among `entries` names: the library shows the playlist, not them.
pub fn discs_in_playlists(entries: &[crate::library::LibraryEntry]) -> std::collections::HashSet<PathBuf> {
    entries
        .iter()
        .filter(|e| is_playlist(&e.path))
        .filter_map(|e| fig_test::playlist(&e.path).ok())
        .flatten()
        .map(|p| same_file_key(&p))
        .collect()
}

/// The library's view of the PS1: `.cue`, `.chd`, `.iso`, `.m3u` playlists (a multi-disc game as
/// one entry, its discs hidden from the grid) and PS-X EXE files (a lone `.bin` is left out:
/// beside its cue sheet it would be listed twice), the boot file's serial, slot pictures, and
/// title captures run headless.
pub struct PsxPlatform;

/// A 256x192 BGR555 picture as art.
pub fn art_from_frame(fb: &[u16]) -> Art {
    Art::new(PIC_W, PIC_H, crate::pixels::bgr555_frame_rgb(&fb[..PIC_W * PIC_H]))
}

impl Platform for PsxPlatform {
    fn extensions(&self) -> &'static [&'static str] {
        &["cue", "chd", "iso", "m3u", "exe", "psx", "psexe"]
    }

    fn probe(&self, path: &Path) -> RomInfo {
        self.probe_system(path).0
    }

    /// The disc's boot file, tagged [`SYSTEM_PSX`]; an image that does not boot has no tag.
    fn probe_system(&self, path: &Path) -> (RomInfo, String) {
        let rom_len = image_len(path);
        match fig_test::open(path) {
            Ok(psx) => {
                let code = code_of(psx.boot.as_ref().and_then(|b| b.path.as_deref()));
                let info = RomInfo { rom_len, code, version: 0, save: save_kind(), header_title: String::new(), unreadable: None };
                (info, SYSTEM_PSX.to_string())
            }
            Err(e) => (RomInfo { rom_len, unreadable: Some(format!("{e:#}")), ..RomInfo::default() }, String::new()),
        }
    }

    fn slot_art(&self, rom: &Path) -> Option<Art> {
        PSX_SLOTS.scan(rom).latest().map(|m| art_from_frame(&m.frame_full[..]))
    }

    /// Run `rom` for [`CAPTURE_FRAMES`] and write the picture to `out` (temp file + rename).
    fn capture_title(&self, rom: &Path, out: &Path) -> Result<Art> {
        let mut c = Console::open(rom)?;
        for _ in 0..CAPTURE_FRAMES {
            c.psx.run_frame();
        }
        c.refresh_frame();
        let rgb = c.picture_rgb();
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let tmp = out.with_extension("png.tmp");
        std::fs::write(&tmp, crate::slots::encode_png(PIC_W, PIC_H, &rgb)?).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, out).with_context(|| format!("renaming {}", tmp.display()))?;
        Ok(Art::new(PIC_W, PIC_H, rgb))
    }
}

/// The bytes a disc image holds: a cue sheet's files together, a playlist's discs together,
/// else the file's own size.
fn image_len(path: &Path) -> u64 {
    if is_playlist(path) {
        return fig_test::playlist(path).map(|d| d.iter().map(|p| image_len(p)).sum()).unwrap_or(0);
    }
    let own = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
        return own;
    }
    let Ok(text) = std::fs::read_to_string(path) else { return own };
    let dir = path.parent().unwrap_or(Path::new("."));
    let files: u64 = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("FILE "))
        .filter_map(|rest| rest.split('"').nth(1))
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .map(|m| m.len())
        .sum();
    if files > 0 { files } else { own }
}

/// The discs of `rom`'s game: a playlist's own list, in its order; else the library entries
/// whose file stem gives the same [`game_key`], in name order (`(Disc 1)` before `(Disc 2)`),
/// `rom` among them.
pub fn discs_of(rom: &Path, entries: &[crate::library::LibraryEntry]) -> Vec<PathBuf> {
    if is_playlist(rom) {
        return fig_test::playlist(rom).unwrap_or_else(|_| vec![rom.to_path_buf()]);
    }
    let key = game_key(rom);
    let mut v: Vec<PathBuf> =
        entries.iter().filter(|e| e.unreadable.is_none() && game_key(&e.path) == key).map(|e| e.path.clone()).collect();
    if !v.iter().any(|p| p == rom) {
        v.push(rom.to_path_buf());
    }
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default());
    v
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::library::capture::read_png;
    use crate::library::scan::scan_collect;
    use crate::saves::SaveManager;
    use crate::slots::slot_path;
    use std::fs;

    /// Fig's own "hello world" EXE (tests/roms, MIT): it fills the screen with Paper, uploads
    /// the text in Ink, turns the display on and prints.
    pub const HELLO: &[u8] = include_bytes!("../../tests/roms/bin/hello.exe");

    pub fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fig-frontend-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// `hello.exe` written as `<dir>/<name>`.
    pub fn hello_in(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, HELLO).unwrap();
        p
    }

    /// A disc (SYSTEM.CNF booting HELLO.EXE, built by fig-core's `testdisc`) written as a
    /// `.bin` and its `.cue` in `dir`. Returns the cue sheet.
    pub fn hello_disc(dir: &Path, stem: &str) -> PathBuf {
        let cnf = b"BOOT = cdrom:\\SLUS_123.45;1\r\nTCB = 4\r\nEVENT = 10\r\nSTACK = 801FFF00\r\n".to_vec();
        let mut disc = fig_core::disc::testdisc::build(&[("SYSTEM.CNF", cnf), ("SLUS_123.45", HELLO.to_vec())]);
        let mut bin = Vec::new();
        let mut s = [0u8; fig_core::disc::SECTOR];
        for lba in 150..disc.lead_out() {
            disc.read_raw(lba, &mut s).unwrap();
            bin.extend_from_slice(&s);
        }
        fs::write(dir.join(format!("{stem}.bin")), bin).unwrap();
        let cue = dir.join(format!("{stem}.cue"));
        fs::write(&cue, format!("FILE \"{stem}.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n")).unwrap();
        cue
    }

    pub fn console() -> Console {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = temp_dir(&format!("console-{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        Console::open(&hello_in(&dir, "hello.exe")).unwrap()
    }

    #[test]
    fn hello_shows_paper_after_a_while() {
        let mut c = console();
        for _ in 0..60 {
            c.run_frame();
        }
        let (f, w, h) = c.frame();
        assert!(w >= 256 && h >= 240, "{w}x{h}");
        let paper = f.iter().filter(|&&p| p == 0xF0E8E0 || p >> 16 > 0xE0).count();
        assert!(paper > f.len() / 2, "mostly Paper");
        let pic = c.picture_0rgb();
        assert_eq!(pic.len(), PIC_W * PIC_H);
    }

    #[test]
    fn fit_4_3_averages_and_fills() {
        // 512x240: pairs across average, lines double up
        let src: Vec<u32> = (0..512 * 240).map(|i| if i % 2 == 0 { 0xFF0000 } else { 0x000000 }).collect();
        let out = fit_4_3(&src, 512, 240);
        assert_eq!(out.len(), 256 * 192);
        assert_eq!(out[0], 0x800000, "two dots, one red one black");
        let one = fit_4_3(&[0x123456], 1, 1);
        assert!(one.iter().all(|&p| p == 0x123456), "a single dot fills the picture");
        assert!(fit_4_3(&[], 0, 0).iter().all(|&p| p == 0));
    }

    #[test]
    fn a_disc_boots_and_names_its_serial() {
        let dir = temp_dir("disc");
        let cue = hello_disc(&dir, "Hello (World)");
        let c = Console::open(&cue).expect("the test disc boots");
        assert_eq!(c.code(), "SLUS-12345");
        let (info, tag) = PsxPlatform.probe_system(&cue);
        assert_eq!((info.code.as_str(), tag.as_str(), info.save.as_str()), ("SLUS-12345", "psx", "card"));
        assert_eq!(info.rom_len, fs::metadata(dir.join("Hello (World).bin")).unwrap().len(), "the cue's files");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chd_is_listed_and_boots() {
        let dir = temp_dir("chd");
        let cue = hello_disc(&dir, "Hello (World)");
        let chd = fig_test::chd::chd_from_disc(&mut fig_test::open_disc(&cue).unwrap()).unwrap();
        let sub = dir.join("chd");
        fs::create_dir_all(&sub).unwrap();
        let path = sub.join("Hello (World).chd");
        fs::write(&path, &chd).unwrap();
        assert!(PsxPlatform.extensions().contains(&"chd"));
        let (info, tag) = PsxPlatform.probe_system(&path);
        assert_eq!((info.code.as_str(), tag.as_str()), ("SLUS-12345", "psx"), "the boot file's serial, as from the cue");
        assert_eq!(info.rom_len, chd.len() as u64, "the CHD's own size");
        assert_eq!(Console::open(&path).unwrap().code(), "SLUS-12345");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_playlist_is_one_game_with_its_discs() {
        let dir = temp_dir("m3u");
        let d1 = hello_disc(&dir, "Hello (World) (Disc 1)");
        let d2 = hello_disc(&dir, "Hello (World) (Disc 2)");
        let m3u = dir.join("Hello (World).m3u");
        // Android's rules: BOM, comments, blank lines, backslashes, relative paths
        fs::write(&m3u, "\u{FEFF}# the set\r\n\r\n.\\Hello (World) (Disc 1).cue\r\nHello (World) (Disc 2).cue\r\n").unwrap();
        assert_eq!(fig_test::playlist(&m3u).unwrap().iter().map(|p| same_file_key(p)).collect::<Vec<_>>(), vec![same_file_key(&d1), same_file_key(&d2)]);
        let (info, tag) = PsxPlatform.probe_system(&m3u);
        assert_eq!((info.code.as_str(), tag.as_str()), ("SLUS-12345", "psx"), "disc 1's serial");
        let two = fs::metadata(dir.join("Hello (World) (Disc 1).bin")).unwrap().len() * 2;
        assert_eq!(info.rom_len, two, "both discs' files");
        // the session's discs are the playlist's; disc 1 is in the drive
        let c = Console::open(&m3u).unwrap();
        assert_eq!(same_file_key(&c.image), same_file_key(&d1));
        assert_eq!(discs_of(&m3u, &[]).len(), 2);
        // the card is the playlist's game: the same as its discs' when they are named alike
        let cards = Path::new("D:/cards");
        assert_eq!(card_path(cards, &m3u), card_path(cards, &d2));
        // the library lists the playlist and hides the discs it names
        let lib = scan_collect(std::slice::from_ref(&dir), &[], &PsxPlatform);
        let hidden = discs_in_playlists(&lib);
        let shown: Vec<_> = lib.iter().filter(|e| !hidden.contains(&same_file_key(&e.path))).map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(shown, vec!["Hello (World).m3u".to_string()]);
        // a missing disc makes the playlist unreadable, and hides nothing
        fs::write(&m3u, "Hello (World) (Disc 1).cue\nHello (World) (Disc 3).cue\n").unwrap();
        assert!(fig_test::playlist(&m3u).is_err());
        assert!(PsxPlatform.probe_system(&m3u).0.unreadable.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn serials_from_boot_paths() {
        assert_eq!(code_of(Some("cdrom:\\SLUS_000.67;1")), "SLUS-00067");
        assert_eq!(code_of(Some("SCUS_949.00;1")), "SCUS-94900");
        assert_eq!(code_of(Some("TEKKEN3\\SLUS_004.02;1")), "SLUS-00402");
        assert_eq!(code_of(Some("slus_005.94;1")), "SLUS-00594");
        assert_eq!(code_of(Some("cdrom:\\MAIN.EXE;1")), "DISC");
        assert_eq!(code_of(None), "EXE");
    }

    #[test]
    fn discs_of_a_set_share_a_card() {
        assert_eq!(game_key(Path::new("C:/psx/Final Fantasy VII (USA) (Disc 2).cue")), "Final Fantasy VII (USA)");
        assert_eq!(game_key(Path::new("Metal Gear Solid (USA) (Disc 1) (v1.1).cue")), "Metal Gear Solid (USA) (v1.1)");
        assert_eq!(game_key(Path::new("Castlevania - Symphony of the Night (USA).cue")), "Castlevania - Symphony of the Night (USA)");
        assert_eq!(game_key(Path::new("(Disc 1).cue")), "(Disc 1)", "nothing else to name it by");
        let cards = Path::new("D:/data/fig/cards");
        assert_eq!(
            card_path(cards, Path::new("E:/a/Final Fantasy VII (USA) (Disc 1).cue")),
            card_path(cards, Path::new("E:/b/Final Fantasy VII (USA) (Disc 3).cue"))
        );
        assert_eq!(card_path(cards, Path::new("E:/a/Spyro the Dragon (USA).cue")), cards.join("Spyro the Dragon (USA).mcd"));
    }

    #[test]
    fn slot_format_is_fig_and_resume_is_slot_9() {
        assert_eq!(&PSX_SLOTS.magic, b"FIG ");
        assert_eq!((PSX_SLOTS.frame_w, PSX_SLOTS.frame_h), (256, 192));
        assert!(RESUME_SLOT as usize > crate::slots::SLOTS, "outside the eight slots");
        let p = slot_path(Path::new("C:/Games/Spyro the Dragon (USA).cue"), RESUME_SLOT);
        assert_eq!(p, PathBuf::from("C:/Games/Spyro the Dragon (USA).s9.state"));
    }

    #[test]
    fn probes_good_and_broken_images() {
        let dir = temp_dir("probe");
        hello_in(&dir, "Hello Test (World).exe");
        fs::write(dir.join("Tiny.iso"), [0u8; 16]).unwrap();
        fs::write(dir.join("Broken (USA).cue"), "FILE \"missing.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
        fs::write(dir.join("Track.bin"), [0u8; 2352]).unwrap();
        let got = scan_collect(std::slice::from_ref(&dir), &[], &PsxPlatform);
        assert_eq!(got.len(), 3, "the lone .bin is not listed: {got:?}");
        let good = got.iter().find(|e| e.title == "Hello Test").expect("the EXE");
        assert_eq!((good.subtitle.as_str(), good.code.as_str(), good.save.as_str()), ("World", "EXE", "card"));
        for bad in ["Tiny.iso", "Broken (USA).cue"] {
            assert!(got.iter().find(|e| e.path.ends_with(bad)).unwrap().unreadable.is_some(), "{bad}");
        }
        assert_eq!(PsxPlatform.probe_system(&dir.join("Tiny.iso")).1, "", "an unreadable image has no tag");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_card_round_trips_through_its_file() {
        let d = temp_dir("mcd");
        let mcd = d.join("Hello.mcd");
        let mut c = console();
        let mut mgr = SaveManager::new(mcd.clone());
        assert!(!mgr.load(&mut Machine::new(&mut c)).unwrap(), "no card file yet");
        assert!(c.psx.sys.sio0.cards[0].inserted && !c.psx.sys.sio0.cards[1].inserted, "slot 1 holds a card, slot 2 none");
        // what a game's save leaves: a written sector
        c.psx.sys.sio0.cards[0].write_sector(5, &[0x42; 128]);
        mgr.poll(&mut Machine::new(&mut c));
        assert!(mgr.is_pending());
        assert!(!c.psx.sys.sio0.cards[0].dirty, "the flag is the manager's now");
        assert!(mgr.flush(&mut Machine::new(&mut c)).unwrap());
        let on_disk = fs::read(&mcd).unwrap();
        assert_eq!((on_disk.len(), on_disk[5 * 128]), (128 * 1024, 0x42));
        let mut fresh = console();
        assert!(SaveManager::new(mcd.clone()).load(&mut Machine::new(&mut fresh)).unwrap());
        assert!(!fresh.save_dirty(), "loading does not dirty the card");
        assert_eq!(fresh.save_data().unwrap()[5 * 128], 0x42);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn slots_round_trip_a_real_machine_and_keep_the_card() {
        use crate::slots::SlotError;
        let rom = temp_dir("slots-rt").join("game.exe");
        let mut c = console();
        for _ in 0..3 {
            c.run_frame();
        }
        let frame = c.frame_count();
        let meta = PSX_SLOTS.save(&Machine::new(&mut c), &rom, 2, 458).unwrap();
        assert_eq!((meta.slot, meta.frame, meta.play_secs), (2, frame, 458));
        assert!(meta.broken.is_none());
        assert_eq!(meta.frame_full, c.picture(), "the picture is the 4:3 copy in BGR555");
        let pic = read_png(&rom.with_file_name("game.s2.png")).expect("slot picture");
        assert_eq!((pic.w, pic.h), (PIC_W, PIC_H));
        assert_eq!(pic.rgb, c.picture_rgb());
        // a save made after the state survives loading it
        c.psx.sys.sio0.cards[0].write_sector(9, &[7; 128]);
        for _ in 0..5 {
            c.run_frame();
        }
        let m2 = PSX_SLOTS.load(&mut Machine::new(&mut c), &rom, 2).unwrap();
        assert_eq!((c.frame_count(), m2.frame), (frame, frame));
        assert_eq!(c.psx.sys.sio0.cards[0].data[9 * 128], 7, "the live card stays");
        // a future state version is listed, not loaded
        let mut bytes = PSX_SLOTS.encode(10, 0, 1, &vec![0u16; PIC_W * PIC_H], &c.save_state());
        bytes[32..36].copy_from_slice(&(STATE_VERSION + 1).to_le_bytes());
        fs::write(slot_path(&rom, 3), &bytes).unwrap();
        assert!(PSX_SLOTS.read_meta(&rom, 3).unwrap().broken.unwrap().contains("state format"));
        fs::write(slot_path(&rom, 4), b"nonsense").unwrap();
        assert!(matches!(PSX_SLOTS.load(&mut Machine::new(&mut c), &rom, 4), Err(SlotError::Corrupt(_))));
    }

    /// fig-core's states carry no version or field tags: a layout change that keeps
    /// STATE_VERSION would load older slots as garbage. A fresh machine's state length stands in
    /// for the layout; when it moves, raise STATE_VERSION here and in fig-ffi (its abi.rs twin).
    #[test]
    fn state_layout_is_pinned_to_its_version() {
        let len = fig_core::Psx::new().save_state().len();
        assert_eq!((STATE_VERSION, len), (3, 4_477_855), "state layout changed: raise STATE_VERSION");
    }

    #[test]
    fn buttons_and_cards_survive_reset_and_load() {
        let mut c = console();
        c.set_buttons(crate::input::CROSS);
        c.run_frame();
        let s = c.save_state();
        c.psx.set_buttons(0);
        c.load_state(&s).unwrap();
        assert_eq!(c.psx.sys.sio0.pads[0].buttons, crate::input::CROSS, "the buttons as the host holds them");
        c.psx.sys.sio0.cards[0].write_sector(1, &[9; 128]);
        c.reset().unwrap();
        assert_eq!(c.frame_count(), 0, "a fresh boot");
        assert_eq!(c.psx.sys.sio0.pads[0].buttons, crate::input::CROSS);
        assert_eq!(c.psx.sys.sio0.cards[0].data[128], 9, "the card stays across a power cycle");
        assert!(c.psx.sys.sio0.cards[0].dirty, "and is still owed to its file");
    }

    #[test]
    fn the_dualshock_is_a_host_input() {
        let mut c = console();
        assert!(!c.psx.sys.sio0.pads[0].dualshock, "the digital pad until the app says otherwise");
        assert_eq!(c.press_analog(), None, "the digital pad has no Analog button");
        c.set_dualshock(true);
        assert!(c.psx.sys.sio0.pads[0].dualshock && !c.psx.sys.sio0.pads[0].analog, "a new DualShock is in digital mode");
        assert_eq!(c.press_analog(), Some(true));
        c.run_frame();
        assert!(c.psx.sys.sio0.pads[0].analog, "the mode holds across frames");
        // a state keeps the game's mode, the host keeps the kind
        let s = c.save_state();
        assert_eq!(c.press_analog(), Some(false));
        c.load_state(&s).unwrap();
        assert!(c.psx.sys.sio0.pads[0].dualshock && c.psx.sys.sio0.pads[0].analog);
        // the game locks the mode (44h, key 3): the button does nothing
        c.psx.sys.sio0.pads[0].locked = true;
        assert_eq!(c.press_analog(), Some(true));
        c.psx.sys.sio0.pads[0].locked = false;
        // a power cycle: still a DualShock, back in digital mode
        c.reset().unwrap();
        assert!(c.psx.sys.sio0.pads[0].dualshock && !c.psx.sys.sio0.pads[0].analog);
        // the motors as the game set them; none on the digital pad
        c.psx.sys.sio0.pads[0].motors = [0xFF, 0x40];
        assert_eq!(c.motors(), [0xFF, 0x40]);
        c.set_dualshock(false);
        assert!(!c.psx.sys.sio0.pads[0].dualshock);
        assert_eq!(c.motors(), [0, 0]);
    }

    #[test]
    fn audio_has_the_emulated_length() {
        let mut c = console();
        let mut out = Vec::new();
        for _ in 0..60 {
            c.run_frame();
            c.drain_audio(&mut out);
        }
        let want = c.psx.cycles() as f64 * crate::config::AUDIO_RATE as f64 / fig_core::CPU_HZ as f64;
        // The SPU runs on its own schedule, up to one batch behind the CPU (Psx::drain_audio).
        let lag = fig_core::spu::BATCH as f64;
        assert!(out.len() as f64 <= want + 1.0 && out.len() as f64 >= want - lag - 1.0, "{} vs {want}", out.len());
    }

    #[test]
    fn colours() {
        assert_eq!(bgr555(0xFF0000), 0x001F);
        assert_eq!(bgr555(0x0000FF), 0x7C00);
        assert_eq!((save_name("card"), save_name("none")), ("memory card", "no save"));
    }

    #[test]
    fn title_capture_and_cover_are_named_by_the_stem() {
        let dir = temp_dir("capture");
        let rom = hello_in(&dir, "Hello Test (World).exe");
        let captures = dir.join("cache").join("captures");
        let capture = captures.join("title.png");
        let art = PsxPlatform.capture_title(&rom, &capture).expect("title capture");
        assert_eq!((art.w, art.h), (PIC_W, PIC_H));
        crate::library::capture::write_cover(&captures, &rom, &capture);
        assert!(crate::library::capture::cover_path(&captures, &rom).is_file(), "the cover");
        let _ = fs::remove_dir_all(&dir);
    }
}
