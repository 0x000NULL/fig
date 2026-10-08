//! Fig's test harness library: opening discs and EXEs, running, hashing and dumping the picture,
//! for the headless runner, the `fig-test` CLI and the integration tests.

pub mod chd;

use fig_core::Psx;
use fig_core::disc::{Disc, FileSource, cue};
use fig_core::gpu::{VRAM_H, VRAM_W};
use std::path::{Path, PathBuf};

/// A directory from env var `var`, relative paths taken from the workspace root. `None` when
/// unset (tests skip), unless `FIG_TESTS_REQUIRED=1`, which makes a missing test directory a
/// failure (CI sets it). `FIG_ROMS` (commercial discs) is never required.
fn env_dir(var: &str, required: bool) -> Option<PathBuf> {
    match std::env::var_os(var) {
        Some(d) => {
            let p = PathBuf::from(d);
            Some(if p.is_relative() { Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(p) } else { p })
        }
        None => {
            if required && std::env::var("FIG_TESTS_REQUIRED").as_deref() == Ok("1") {
                panic!("{var} is unset and FIG_TESTS_REQUIRED=1");
            }
            None
        }
    }
}

/// The test-program directory (`FIG_TESTS_DIR`, filled by `scripts/fetch-tests.ps1`).
pub fn tests_dir() -> Option<PathBuf> {
    env_dir("FIG_TESTS_DIR", true)
}

/// The commercial disc directory (`FIG_ROMS`). Read only: never write files beside the discs.
pub fn roms_dir() -> Option<PathBuf> {
    env_dir("FIG_ROMS", false)
}

/// Finds `name` in `dir`, falling back to a case-insensitive match (cue sheets written on
/// Windows often disagree with the files' case).
fn find_file(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let p = dir.join(name);
    if p.exists() {
        return Ok(p);
    }
    let base = Path::new(name).file_name().unwrap_or_default().to_string_lossy().to_string();
    let parent = dir.join(Path::new(name).parent().unwrap_or(Path::new("")));
    for e in std::fs::read_dir(&parent)? {
        let e = e?;
        if e.file_name().to_string_lossy().eq_ignore_ascii_case(&base) {
            return Ok(e.path());
        }
    }
    anyhow::bail!("{}: not found (named by the cue sheet)", p.display())
}

/// The discs of an `.m3u` playlist (a multi-disc game, the Android app's rule): one path a line,
/// relative to the playlist (backslashes allowed), `#` lines and blank lines skipped, a leading
/// BOM ignored. Every disc must exist; an empty playlist is an error.
pub fn playlist(m3u: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let text = std::fs::read_to_string(m3u).map_err(|e| anyhow::anyhow!("{}: {e}", m3u.display()))?;
    let dir = m3u.parent().unwrap_or(Path::new("."));
    let mut discs = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{FEFF}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let p = dir.join(line.replace('\\', "/"));
        if !p.is_file() {
            anyhow::bail!("{}: disc {} ({line}) is missing", m3u.display(), discs.len() + 1);
        }
        discs.push(p);
    }
    if discs.is_empty() {
        anyhow::bail!("{}: the playlist names no discs", m3u.display());
    }
    Ok(discs)
}

/// Opens a disc image: `.cue` (with its `.bin` files), `.chd`, `.iso`, an `.m3u` playlist (its
/// first disc), or a lone `.bin` (read as one
/// Mode2/2352 data track).
pub fn open_disc(path: &Path) -> anyhow::Result<Disc> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let ctx = |e: fig_core::disc::DiscError| anyhow::anyhow!("{}: {e}", path.display());
    match ext.as_str() {
        "cue" => {
            let dir = path.parent().unwrap_or(Path::new("."));
            let text = std::fs::read_to_string(path)?;
            let mut paths = Vec::new();
            let sheet = cue::parse(&text, |name| {
                let p = find_file(dir, &name.replace('\\', "/")).map_err(|e| fig_core::disc::DiscError::Io(e.to_string()))?;
                let len = std::fs::metadata(&p).map_err(|e| fig_core::disc::DiscError::Io(e.to_string()))?.len();
                paths.push(p);
                Ok(len)
            })
            .map_err(ctx)?;
            let files = paths.iter().map(std::fs::File::open).collect::<Result<Vec<_>, _>>()?;
            Ok(Disc::new(sheet.tracks, Box::new(FileSource(files))))
        }
        "iso" => {
            let len = std::fs::metadata(path)?.len();
            Ok(Disc::from_iso(len, Box::new(FileSource(vec![std::fs::File::open(path)?]))))
        }
        "bin" | "img" => {
            let len = std::fs::metadata(path)?.len();
            let text = "FILE \"x\" BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:00\n";
            let sheet = cue::parse(text, |_| Ok(len)).map_err(ctx)?;
            Ok(Disc::new(sheet.tracks, Box::new(FileSource(vec![std::fs::File::open(path)?]))))
        }
        "chd" => chd::open_chd(path),
        "m3u" => {
            let first = playlist(path)?.remove(0);
            if first.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u")) {
                anyhow::bail!("{}: a playlist of playlists", path.display());
            }
            open_disc(&first)
        }
        _ => anyhow::bail!("{}: not a disc image (.cue, .chd, .iso, .bin, .m3u)", path.display()),
    }
}

/// True when `path` names a PS-X EXE (by extension: `.exe`, `.psx`, `.psexe`).
pub fn is_exe(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["exe", "psx", "psexe"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Opens and direct-boots a disc image or a bare PS-X EXE.
pub fn open(path: &Path) -> anyhow::Result<Psx> {
    let mut psx = Psx::new();
    if is_exe(path) {
        let bytes = std::fs::read(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        psx.boot_exe(&bytes).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    } else {
        let disc = open_disc(path)?;
        psx.boot_disc(disc).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    }
    Ok(psx)
}

/// Opens a disc or EXE and runs it for `frames` frames with no input.
pub fn run(path: &Path, frames: u32) -> anyhow::Result<Psx> {
    let mut psx = open(path)?;
    for _ in 0..frames {
        psx.run_frame();
    }
    Ok(psx)
}

/// The displayed picture: width, height, RGBA8.
pub fn picture(psx: &Psx) -> (u32, u32, Vec<u8>) {
    let (w, h) = psx.display_size();
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    psx.display_rgba(&mut px);
    (w, h, px)
}

/// xxh3-64 of the displayed picture (width and height as u32 LE, then RGBA8 rows), the
/// golden-file hash.
pub fn frame_hash(psx: &Psx) -> u64 {
    let (w, h, px) = picture(psx);
    let mut bytes = Vec::with_capacity(8 + px.len());
    bytes.extend_from_slice(&w.to_le_bytes());
    bytes.extend_from_slice(&h.to_le_bytes());
    bytes.extend_from_slice(&px);
    xxhash_rust::xxh3::xxh3_64(&bytes)
}

/// Writes the displayed picture as an RGB PNG at its native size.
pub fn write_png(psx: &Psx, path: &Path) -> anyhow::Result<()> {
    let (w, h, px) = picture(psx);
    let rgb: Vec<u8> = px.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

/// Writes all of VRAM (1024x512) as an RGB PNG, each 5-bit channel as `v << 3` (the format of
/// ps1-tests' hardware `vram.png` dumps; the mask bit is not shown).
pub fn write_vram_png(psx: &Psx, path: &Path) -> anyhow::Result<()> {
    let vram = &psx.sys.gpu.vram;
    let rgb: Vec<u8> = vram.iter().flat_map(|&p| [(p as u8 & 31) << 3, ((p >> 5) as u8 & 31) << 3, ((p >> 10) as u8 & 31) << 3]).collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, VRAM_W as u32, VRAM_H as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

/// A hardware VRAM dump (ps1-tests `vram.png`, 1024x512, any PNG colour type) as 15-bit
/// colours (each channel's top 5 bits).
pub fn load_vram_png(path: &Path) -> anyhow::Result<Vec<u16>> {
    let mut dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!("{}: too large", path.display()))?];
    let info = reader.next_frame(&mut buf)?;
    anyhow::ensure!(
        (info.width, info.height) == (VRAM_W as u32, VRAM_H as u32),
        "{}: {}x{}, want 1024x512",
        path.display(),
        info.width,
        info.height
    );
    let ch = info.color_type.samples();
    // Greyscale dumps (ps1-tests mdec/4bit, 8bit) carry one channel, plus alpha if any.
    let rgb = |p: &[u8]| if ch >= 3 { [p[0], p[1], p[2]] } else { [p[0]; 3] };
    Ok(buf[..info.buffer_size()]
        .chunks_exact(ch)
        .map(|p| {
            let [r, g, b] = rgb(p);
            (r >> 3) as u16 | ((g >> 3) as u16) << 5 | ((b >> 3) as u16) << 10
        })
        .collect())
}

/// Pixels whose 15-bit colour differs from `want` (the mask bit ignored), as (x, y, got, want).
pub fn vram_diff(psx: &Psx, want: &[u16]) -> Vec<(usize, usize, u16, u16)> {
    psx.sys
        .gpu
        .vram
        .iter()
        .zip(want)
        .enumerate()
        .filter(|(_, (g, w))| *g & 0x7FFF != *w & 0x7FFF)
        .map(|(i, (g, w))| (i % VRAM_W, i / VRAM_W, *g & 0x7FFF, *w & 0x7FFF))
        .collect()
}

/// The line `fig-test` prints about what it booted.
pub fn boot_line(path: &Path, psx: &Psx) -> String {
    let Some(b) = &psx.boot else { return format!("{}\tnot booted", path.display()) };
    let h = &b.header;
    let e = &b.entry;
    let cnf = b
        .cnf
        .as_ref()
        .map(|c| format!("\tboot={}\ttcb={}\tevent={:#x}\tstack={:08x}", c.boot, c.tcb, c.event, c.stack))
        .unwrap_or_default();
    format!(
        "{}\tpc={:08x}\tgp={:08x}\tsp={:08x}\ttext={:08x}+{:x}\tbss={:08x}+{:x}\t{:?}{cnf}",
        path.display(),
        e.pc,
        e.gp,
        e.sp,
        h.t_addr,
        h.t_size,
        h.b_addr,
        h.b_size,
        h.marker
    )
}

/// An input script: buttons held from frame `at` (0-based, the frame they are held during) for
/// `frames` frames. With `every = N` the step repeats every N frames until frame `until`
/// (exclusive), e.g. a tap that keeps advancing dialogue.
///
/// ```toml
/// [[step]]
/// at = 300
/// buttons = ["START"]
/// frames = 4
/// ```
#[derive(serde::Deserialize, Default, Clone)]
pub struct InputScript {
    #[serde(default)]
    pub step: Vec<Step>,
}

#[derive(serde::Deserialize, Clone)]
pub struct Step {
    pub at: u32,
    #[serde(default)]
    pub buttons: Vec<String>,
    #[serde(default = "one")]
    pub frames: u32,
    /// Repeat every this many frames ...
    pub every: Option<u32>,
    /// ... up to this frame (exclusive; required with `every`).
    pub until: Option<u32>,
}

impl Step {
    /// The step is held during `frame`.
    pub fn covers(&self, frame: u32) -> bool {
        match (self.every, self.until) {
            (Some(n), Some(end)) if n > 0 => frame >= self.at && frame < end && (frame - self.at) % n < self.frames,
            _ => frame >= self.at && frame < self.at + self.frames,
        }
    }
}

fn one() -> u32 {
    1
}

impl InputScript {
    pub fn load(path: &Path) -> anyhow::Result<InputScript> {
        let text = std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        Ok(toml::from_str(&text)?)
    }

    /// The pad buttons held during `frame` (see [`button_bit`]).
    pub fn buttons(&self, frame: u32) -> anyhow::Result<u16> {
        let mut held = 0;
        for s in &self.step {
            if s.covers(frame) {
                for b in &s.buttons {
                    held |= button_bit(b).ok_or_else(|| anyhow::anyhow!("unknown button {b}"))?;
                }
            }
        }
        Ok(held)
    }
}

/// The digital pad's 16 buttons in the controller's own bit order (psx-spx "Controllers"):
/// SELECT L3 R3 START UP RIGHT DOWN LEFT L2 R2 L1 R1 TRIANGLE CIRCLE CROSS SQUARE (bits 0-15).
/// The mask is active-high here; the pad inverts it on the wire.
pub fn button_bit(name: &str) -> Option<u16> {
    const NAMES: [&str; 16] =
        ["SELECT", "L3", "R3", "START", "UP", "RIGHT", "DOWN", "LEFT", "L2", "R2", "L1", "R1", "TRIANGLE", "CIRCLE", "CROSS", "SQUARE"];
    let i = NAMES.iter().position(|&n| n.eq_ignore_ascii_case(name))?;
    Some(1 << i)
}

/// Runs `frames` frames with an input script, calling `each(frame_number, psx)` after each one
/// (frame numbers start at 1).
pub fn run_with_input(psx: &mut Psx, script: &InputScript, frames: u32, each: impl FnMut(u32, &mut Psx)) -> anyhow::Result<()> {
    run_with_input_from(psx, script, 0, frames, each)
}

/// The same, from frame `start` (a machine that has already run `start` frames: a reboot or a
/// loaded state); frame numbers and the script's keep counting from there.
pub fn run_with_input_from(
    psx: &mut Psx,
    script: &InputScript,
    start: u32,
    frames: u32,
    mut each: impl FnMut(u32, &mut Psx),
) -> anyhow::Result<()> {
    for f in start..frames {
        psx.set_buttons(script.buttons(f)?);
        psx.run_frame();
        each(f + 1, psx);
    }
    Ok(())
}

/// The test disc's base name (`fig-make-test-disc`; docs/ffi-v1.3.md "The test disc").
pub const TEST_DISC: &str = "fig-test-disc";

/// Writes the test disc for the app CIs into `out` (a cue, two bins and a NOTICE) from `exe`,
/// Fig's own `tests/roms/bin/hello.exe`. Deterministic.
pub fn write_test_disc(out: &Path, exe: &[u8]) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out)?;
    let cnf = b"BOOT = cdrom:\\HELLO.EXE;1\r\nTCB = 4\r\nEVENT = 10\r\nSTACK = 801FFF00\r\n".to_vec();
    let mut disc = fig_core::disc::testdisc::build(&[("SYSTEM.CNF;1", cnf), ("HELLO.EXE;1", exe.to_vec())]);
    let t = disc.tracks[0].clone();
    let mut data = Vec::with_capacity(((t.end - t.stored_start) as usize) * fig_core::disc::SECTOR);
    let mut raw = [0u8; fig_core::disc::SECTOR];
    for lba in t.stored_start..t.end {
        disc.read_raw(lba, &mut raw).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        data.extend_from_slice(&raw);
    }
    // 5 s of 44.1 kHz stereo 16-bit: a 441 Hz triangle (100 samples a period) peaking at 2048
    // (-24 dBFS), the same on both channels. Integer maths, so every platform writes the same.
    let frames = 44_100 * 5;
    let mut audio = Vec::with_capacity(frames * 4);
    for n in 0..frames {
        let p = (n % 100) as i32;
        let t = if p < 50 { p } else { 100 - p };
        let v = (t * 4096 / 50 - 2048) as i16;
        audio.extend_from_slice(&v.to_le_bytes());
        audio.extend_from_slice(&v.to_le_bytes());
    }
    let (b1, b2) = (format!("{TEST_DISC}.track1.bin"), format!("{TEST_DISC}.track2.bin"));
    let cue = format!(
        "FILE \"{b1}\" BINARY\r\n  TRACK 01 MODE2/2352\r\n    INDEX 01 00:00:00\r\nFILE \"{b2}\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 01 00:00:00\r\n"
    );
    let notice = format!(
        "{TEST_DISC}: a test disc for Fig (a PlayStation emulator) and the Fruit Basket apps' CI.\r\n\
         \r\n\
         {TEST_DISC}.cue and its two bins: track 1 (MODE2/2352) is an ISO9660 volume holding\r\n\
         SYSTEM.CNF and HELLO.EXE; track 2 (audio) is 5 seconds of a 441 Hz tone. Built by\r\n\
         fig-test's fig-make-test-disc from Fig's tests/roms/bin/hello.exe.\r\n\
         \r\n\
         HELLO.EXE is Fig's own test program (tests/roms/hello), MIT licensed (LICENSE.txt). It\r\n\
         links libpsn00b from PSn00bSDK v0.24 unmodified; libpsn00b is under the Mozilla Public\r\n\
         License 2.0, and its source is at https://github.com/Lameguy64/PSn00bSDK (tag v0.24).\r\n\
         The disc contains no Sony software or data.\r\n"
    );
    let mut paths = Vec::new();
    for (name, bytes) in
        [(format!("{TEST_DISC}.cue"), cue.into_bytes()), (b1, data), (b2, audio), (format!("{TEST_DISC}.NOTICE.txt"), notice.into_bytes())]
    {
        let p = out.join(name);
        std::fs::write(&p, &bytes)?;
        paths.push(p);
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_steps() {
        let s: InputScript = toml::from_str(
            "[[step]]\nat = 10\nbuttons = [\"cross\"]\nframes = 2\nevery = 5\nuntil = 21\n\
             [[step]]\nat = 3\nbuttons = [\"START\", \"L2\"]\nframes = 2\n",
        )
        .unwrap();
        let held: Vec<u32> = (0..30).filter(|&f| s.buttons(f).unwrap() != 0).collect();
        assert_eq!(held, [3, 4, 10, 11, 15, 16, 20]);
        assert_eq!(s.buttons(3).unwrap(), 1 << 3 | 1 << 8);
        assert_eq!(s.buttons(10).unwrap(), 1 << 14);
    }
}
