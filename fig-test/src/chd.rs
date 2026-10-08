//! CHD disc images (MAME's "Compressed Hunks of Data", as `chdman createcd` makes them), read
//! through the `chd` crate (pure Rust, BSD-3-Clause; CLEAN-ROOM) behind fig-core's
//! [`SectorSource`], so the core stays dependency-free.
//!
//! A CD CHD holds frames of 2352 sector bytes plus 96 subcode bytes, in hunks of a few frames.
//! Its tracks are metadata entries (`CHT2`, or the older `CHTR`): `TRACK:n TYPE:t SUBTYPE:s
//! FRAMES:f` and, in `CHT2`, `PREGAP:p PGTYPE:g PGSUB:s POSTGAP:q`. In the frame space each track
//! is padded to a multiple of four frames; a pregap is stored in it when its type starts with
//! `V` (then it counts in `FRAMES`), else it is silence the image does not hold. Audio is stored
//! big-endian. The crate decodes every codec chdman writes (zlib, LZMA, zstd, FLAC and the CD
//! variants) and rebuilds data sectors' sync, header and ECC.
//!
//! [`chd_from_disc`] writes an uncompressed CHD of any disc, for tests: the same frame layout and
//! track metadata, no codec.

use fig_core::disc::{DATA, Disc, DiscError, LEAD_IN, SECTOR, SectorSource, Track, TrackKind};
use std::io::{Read, Seek};
use std::path::Path;

/// Bytes in a CHD CD frame: the sector, then its subcode.
pub const FRAME: usize = SECTOR + 96;
/// Tracks start on a multiple of this many frames.
const TRACK_PADDING: u32 = 4;
/// `CHT2` and `CHTR`, the CD track metadata tags.
const CHT2: u32 = u32::from_be_bytes(*b"CHT2");
const CHTR: u32 = u32::from_be_bytes(*b"CHTR");

/// Opens a `.chd` as a disc.
pub fn open_chd(path: &Path) -> anyhow::Result<Disc> {
    let f = std::io::BufReader::new(std::fs::File::open(path)?);
    open_chd_reader(f).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}

/// Opens a CHD from any reader (a file, or bytes in memory).
pub fn open_chd_reader<F: Read + Seek + Send + 'static>(f: F) -> Result<Disc, DiscError> {
    let err = |e: chd::Error| DiscError::Io(format!("CHD: {e}"));
    let mut chd = chd::Chd::open(f, None).map_err(err)?;
    let unit = chd.header().unit_bytes() as usize;
    let hunk_bytes = chd.header().hunk_size() as usize;
    if unit != FRAME || !hunk_bytes.is_multiple_of(FRAME) {
        return Err(DiscError::Io(format!("CHD: not a CD image (unit {unit} bytes, hunk {hunk_bytes})")));
    }
    let refs: Vec<_> = chd.metadata_refs().collect();
    let mut texts = Vec::new();
    for r in refs {
        let m = r.read(chd.inner()).map_err(err)?;
        if m.metatag == CHT2 || m.metatag == CHTR {
            let end = m.value.iter().position(|&b| b == 0).unwrap_or(m.value.len());
            texts.push(String::from_utf8_lossy(&m.value[..end]).into_owned());
        }
    }
    if texts.is_empty() {
        return Err(DiscError::Io("CHD: no CD track metadata".into()));
    }
    let (tracks, layout) = tracks_from_metadata(&texts)?;
    let source = ChdSource { chd, layout, frames_per_hunk: hunk_bytes / FRAME, hunk: vec![0; hunk_bytes], cmp: Vec::new(), cur: None };
    Ok(Disc::new(tracks, Box::new(source)))
}

/// Where a track's stored sectors sit in the CHD's frame space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    first_frame: u32,
    sector_size: u16,
    audio: bool,
}

/// The value of `KEY:value` in a track line.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|w| w.strip_prefix(key).and_then(|r| r.strip_prefix(':')))
}

/// A track type's kind and the sector bytes each frame holds.
fn track_type(t: &str) -> Result<(TrackKind, u16), DiscError> {
    Ok(match t {
        "MODE1" | "MODE2_FORM1" => (if t == "MODE1" { TrackKind::Mode1 } else { TrackKind::Mode2 }, DATA as u16),
        "MODE1_RAW" => (TrackKind::Mode1, SECTOR as u16),
        "MODE2" | "MODE2_FORM_MIX" => (TrackKind::Mode2, 2336),
        "MODE2_RAW" => (TrackKind::Mode2, SECTOR as u16),
        "AUDIO" => (TrackKind::Audio, SECTOR as u16),
        _ => return Err(DiscError::Cue(format!("CHD track type {t} is not supported"))),
    })
}

/// The disc's tracks (as a cue sheet would give them: LBAs from 00:02:00) and each one's place
/// in the frame space. Each track is its own virtual file of the source, from its first stored
/// sector.
fn tracks_from_metadata(texts: &[String]) -> Result<(Vec<Track>, Vec<Layout>), DiscError> {
    let bad = |s: &str| DiscError::Cue(format!("CHD track metadata: {s}"));
    let mut lines: Vec<(u8, &String)> = Vec::new();
    for t in texts {
        let n: u8 = field(t, "TRACK").and_then(|v| v.parse().ok()).ok_or_else(|| bad(t))?;
        lines.push((n, t));
    }
    lines.sort_by_key(|(n, _)| *n);
    let (mut tracks, mut layout) = (Vec::new(), Vec::new());
    let (mut lba, mut frame) = (LEAD_IN, 0u32);
    for (i, (number, t)) in lines.into_iter().enumerate() {
        let (kind, sector_size) = track_type(field(t, "TYPE").ok_or_else(|| bad(t))?)?;
        let frames: u32 = field(t, "FRAMES").and_then(|v| v.parse().ok()).ok_or_else(|| bad(t))?;
        let pregap: u32 = field(t, "PREGAP").and_then(|v| v.parse().ok()).unwrap_or(0);
        let stored_gap = field(t, "PGTYPE").is_some_and(|g| g.starts_with('V'));
        let gap_start = lba;
        let (stored_start, start) = if stored_gap { (lba, lba + pregap) } else { (lba + pregap, lba + pregap) };
        // FRAMES counts what the image stores, a stored pregap included
        let end = stored_start + frames;
        if end <= start {
            return Err(bad(t));
        }
        tracks.push(Track { number, kind, sector_size, gap_start, stored_start, start, end, file: i, file_offset: 0 });
        layout.push(Layout { first_frame: frame, sector_size, audio: kind == TrackKind::Audio });
        frame += frames.div_ceil(TRACK_PADDING) * TRACK_PADDING;
        lba = end;
    }
    Ok((tracks, layout))
}

/// A CHD's frames as fig-core's sector source: file `i` is track `i`'s stored sectors.
struct ChdSource<F: Read + Seek> {
    chd: chd::Chd<F>,
    layout: Vec<Layout>,
    frames_per_hunk: usize,
    /// The hunk last decoded (sector reads are mostly in order), and the codec's scratch.
    hunk: Vec<u8>,
    cmp: Vec<u8>,
    cur: Option<u32>,
}

impl<F: Read + Seek + Send> SectorSource for ChdSource<F> {
    fn read_at(&mut self, file: usize, offset: u64, buf: &mut [u8]) -> Result<(), DiscError> {
        let t = *self.layout.get(file).ok_or_else(|| DiscError::Io(format!("CHD: no track {file}")))?;
        let ss = t.sector_size as u64;
        let mut done = 0usize;
        while done < buf.len() {
            let pos = offset + done as u64;
            let frame = t.first_frame as usize + (pos / ss) as usize;
            let within = (pos % ss) as usize;
            let n = (ss as usize - within).min(buf.len() - done);
            let hunk = (frame / self.frames_per_hunk) as u32;
            if self.cur != Some(hunk) {
                self.cur = None;
                let mut h = self.chd.hunk(hunk).map_err(|e| DiscError::Io(format!("CHD hunk {hunk}: {e}")))?;
                h.read_hunk_in(&mut self.cmp, &mut self.hunk).map_err(|e| DiscError::Io(format!("CHD hunk {hunk}: {e}")))?;
                self.cur = Some(hunk);
            }
            let at = (frame % self.frames_per_hunk) * FRAME + within;
            buf[done..done + n].copy_from_slice(&self.hunk[at..at + n]);
            done += n;
        }
        if t.audio {
            // stored big-endian; sector reads start on even offsets
            for s in buf.as_chunks_mut::<2>().0 {
                s.swap(0, 1);
            }
        }
        Ok(())
    }
}

/// A track's `CHT2` type name.
fn type_name(t: &Track) -> &'static str {
    match (t.kind, t.sector_size as usize) {
        (TrackKind::Audio, _) => "AUDIO",
        (TrackKind::Mode1, SECTOR) => "MODE1_RAW",
        (TrackKind::Mode1, _) => "MODE1",
        (TrackKind::Mode2, SECTOR) => "MODE2_RAW",
        (TrackKind::Mode2, DATA) => "MODE2_FORM1",
        (TrackKind::Mode2, _) => "MODE2",
    }
}

/// An uncompressed CHD (v5) of `disc`, for tests: every stored sector of every track as chdman
/// lays them out (raw types, so each frame is the full 2352-byte sector `Disc::read_raw` gives;
/// audio big-endian; zero subcode; tracks padded to four frames; pregaps stored when the image
/// stores them), eight frames a hunk, `CHT2` metadata.
pub fn chd_from_disc(disc: &mut Disc) -> Result<Vec<u8>, DiscError> {
    const HEADER: usize = 124;
    const FRAMES_PER_HUNK: usize = 8;
    let hunk_bytes = FRAMES_PER_HUNK * FRAME;
    let mut frames: Vec<u8> = Vec::new();
    let mut meta: Vec<Vec<u8>> = Vec::new();
    let tracks = disc.tracks.clone();
    for t in &tracks {
        let kind = Track { sector_size: SECTOR as u16, ..t.clone() };
        let ty = type_name(&kind);
        let n = t.end - t.stored_start;
        let (pregap, pgtype) = if t.stored_start < t.start {
            (t.start - t.stored_start, format!("V{ty}"))
        } else {
            (t.start - t.gap_start, ty.to_string())
        };
        meta.push(
            format!("TRACK:{} TYPE:{ty} SUBTYPE:NONE FRAMES:{n} PREGAP:{pregap} PGTYPE:{pgtype} PGSUB:NONE POSTGAP:0\0", t.number)
                .into_bytes(),
        );
        let mut raw = [0u8; SECTOR];
        for lba in t.stored_start..t.end {
            disc.read_raw(lba, &mut raw)?;
            if t.kind == TrackKind::Audio {
                for s in raw.as_chunks_mut::<2>().0 {
                    s.swap(0, 1);
                }
            }
            frames.extend_from_slice(&raw);
            frames.extend_from_slice(&[0; 96]);
        }
        let padded = n.div_ceil(TRACK_PADDING) * TRACK_PADDING;
        frames.resize(frames.len() + (padded - n) as usize * FRAME, 0);
    }
    let hunks = frames.len().div_ceil(hunk_bytes);
    frames.resize(hunks * hunk_bytes, 0);
    // header | metadata chain | map | hunks (on hunk-size boundaries: the map counts in hunks)
    let mut meta_bytes = Vec::new();
    let meta_offset = HEADER;
    for (i, m) in meta.iter().enumerate() {
        let here = meta_offset + meta_bytes.len();
        let next = if i + 1 < meta.len() { (here + 16 + m.len()) as u64 } else { 0 };
        meta_bytes.extend_from_slice(&CHT2.to_be_bytes());
        meta_bytes.extend_from_slice(&(1u32 << 24 | m.len() as u32).to_be_bytes());
        meta_bytes.extend_from_slice(&next.to_be_bytes());
        meta_bytes.extend_from_slice(m);
    }
    let map_offset = meta_offset + meta_bytes.len();
    let data_start = (map_offset + hunks * 4).div_ceil(hunk_bytes) * hunk_bytes;
    let mut out = vec![0u8; data_start];
    out[..8].copy_from_slice(b"MComprHD");
    out[8..12].copy_from_slice(&(HEADER as u32).to_be_bytes());
    out[12..16].copy_from_slice(&5u32.to_be_bytes());
    // 16..32: four codecs, all none
    out[32..40].copy_from_slice(&(frames.len() as u64).to_be_bytes());
    out[40..48].copy_from_slice(&(map_offset as u64).to_be_bytes());
    out[48..56].copy_from_slice(&(meta_offset as u64).to_be_bytes());
    out[56..60].copy_from_slice(&(hunk_bytes as u32).to_be_bytes());
    out[60..64].copy_from_slice(&(FRAME as u32).to_be_bytes());
    out[meta_offset..map_offset].copy_from_slice(&meta_bytes);
    for h in 0..hunks {
        let at = map_offset + h * 4;
        out[at..at + 4].copy_from_slice(&((data_start / hunk_bytes + h) as u32).to_be_bytes());
    }
    out.extend_from_slice(&frames);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chdman_track_lines() {
        // a game disc as chdman writes it: data, then audio with its pregap stored
        let texts = [
            "TRACK:1 TYPE:MODE2_RAW SUBTYPE:NONE FRAMES:1001 PREGAP:0 PGTYPE:MODE1 PGSUB:RW POSTGAP:0".to_string(),
            "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:1150 PREGAP:150 PGTYPE:VAUDIO PGSUB:RW POSTGAP:0".to_string(),
            "TRACK:3 TYPE:AUDIO SUBTYPE:NONE FRAMES:500 PREGAP:150 PGTYPE:AUDIO PGSUB:RW POSTGAP:0".to_string(),
        ];
        let (t, l) = tracks_from_metadata(&texts).unwrap();
        let at = |i: usize| (t[i].gap_start, t[i].stored_start, t[i].start, t[i].end);
        assert_eq!(at(0), (150, 150, 150, 1151));
        assert_eq!(at(1), (1151, 1151, 1301, 2301), "a stored pregap counts in FRAMES");
        assert_eq!(at(2), (2301, 2451, 2451, 2951), "an unstored one does not");
        assert_eq!(l.iter().map(|x| x.first_frame).collect::<Vec<_>>(), vec![0, 1004, 2156], "tracks start on four-frame boundaries");
        assert!(!l[0].audio && l[1].audio);
        assert_eq!((t[0].kind, t[0].sector_size), (TrackKind::Mode2, SECTOR as u16));
        // the older CHTR form, and order by track number
        let old = ["TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:8".to_string(), "TRACK:1 TYPE:MODE1 SUBTYPE:NONE FRAMES:4".to_string()];
        let (t, l) = tracks_from_metadata(&old).unwrap();
        assert_eq!((t[0].number, t[0].sector_size, t[1].start, l[1].first_frame), (1, 2048, 154, 4));
        assert!(tracks_from_metadata(&["TRACK:1 TYPE:CDI SUBTYPE:NONE FRAMES:4".to_string()]).is_err());
    }
}
