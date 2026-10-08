//! Disc images: a table of tracks over one or more image files, read sector by sector.
//!
//! Addresses are absolute LBAs: sector 0 is 00:00:00, so the first data sector of a disc (the
//! first sector of a `.bin`) is LBA 150 (00:02:00), psx-spx "CDROM Disk Images CUE/BIN". Every
//! read returns a full 2352-byte (930h) sector; images that store less (`MODE1/2048`,
//! `MODE2/2336`, plain `.iso`) get their sync and header synthesized.
//!
//! The bytes come through [`SectorSource`], so a frontend can supply other containers (CHD lives
//! in the frontend and test crates; the core stays dependency-free).

pub mod cue;
pub mod iso9660;
pub mod testdisc;

use std::fmt;

/// Bytes in a raw sector.
pub const SECTOR: usize = 2352;
/// User data bytes in a Mode1 or Mode2/Form1 sector.
pub const DATA: usize = 2048;
/// LBA of 00:02:00, where the first track's data begins.
pub const LEAD_IN: u32 = 150;

/// The 12 sync bytes that start every data sector.
pub const SYNC: [u8; 12] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];

#[derive(Debug)]
pub enum DiscError {
    Io(String),
    Cue(String),
    /// The sector is outside every track.
    OutOfRange(u32),
    /// Not an ISO9660 volume, or a broken directory.
    Filesystem(String),
    NotFound(String),
}

impl fmt::Display for DiscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiscError::Io(s) => write!(f, "disc I/O: {s}"),
            DiscError::Cue(s) => write!(f, "cue sheet: {s}"),
            DiscError::OutOfRange(l) => write!(f, "sector {l} is outside the disc"),
            DiscError::Filesystem(s) => write!(f, "ISO9660: {s}"),
            DiscError::NotFound(s) => write!(f, "{s}: not on the disc"),
        }
    }
}

impl std::error::Error for DiscError {}

/// Where an image's bytes come from: file `file` of the image (a cue sheet may name several).
pub trait SectorSource: Send {
    /// Fills `buf` from byte `offset` of file `file`.
    fn read_at(&mut self, file: usize, offset: u64, buf: &mut [u8]) -> Result<(), DiscError>;
}

/// Image files held in memory (tests, and small homebrew discs).
pub struct MemSource(pub Vec<Vec<u8>>);

impl SectorSource for MemSource {
    fn read_at(&mut self, file: usize, offset: u64, buf: &mut [u8]) -> Result<(), DiscError> {
        let data = self.0.get(file).ok_or_else(|| DiscError::Io(format!("no file {file}")))?;
        let start = usize::try_from(offset).map_err(|_| DiscError::Io("offset".into()))?;
        let src = data.get(start..start + buf.len()).ok_or_else(|| DiscError::Io(format!("short read in file {file}")))?;
        buf.copy_from_slice(src);
        Ok(())
    }
}

/// Image files read from the host filesystem as needed (nothing is loaded whole).
pub struct FileSource(pub Vec<std::fs::File>);

impl SectorSource for FileSource {
    fn read_at(&mut self, file: usize, offset: u64, buf: &mut [u8]) -> Result<(), DiscError> {
        use std::io::{Read, Seek, SeekFrom};
        let f = self.0.get_mut(file).ok_or_else(|| DiscError::Io(format!("no file {file}")))?;
        f.seek(SeekFrom::Start(offset)).map_err(|e| DiscError::Io(e.to_string()))?;
        f.read_exact(buf).map_err(|e| DiscError::Io(e.to_string()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Mode1,
    Mode2,
}

/// One track. `start` is INDEX 01; `stored_start..start` is a pregap present in the image
/// (INDEX 00), and `gap_start..stored_start` one that is not (a cue `PREGAP`), read as zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub number: u8,
    pub kind: TrackKind,
    /// Bytes per sector in the image: 2352, 2336 or 2048.
    pub sector_size: u16,
    pub gap_start: u32,
    pub stored_start: u32,
    pub start: u32,
    /// One past the last sector.
    pub end: u32,
    pub file: usize,
    /// Byte offset of `stored_start` in its file.
    pub file_offset: u64,
}

/// A disc: its tracks and the bytes behind them.
pub struct Disc {
    pub tracks: Vec<Track>,
    source: Box<dyn SectorSource>,
}

impl fmt::Debug for Disc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Disc").field("tracks", &self.tracks).finish_non_exhaustive()
    }
}

/// Converts an LBA to minute, second and frame (binary, not BCD).
pub fn lba_to_msf(lba: u32) -> (u8, u8, u8) {
    ((lba / 75 / 60) as u8, (lba / 75 % 60) as u8, (lba % 75) as u8)
}

pub fn msf_to_lba(m: u8, s: u8, f: u8) -> u32 {
    (m as u32 * 60 + s as u32) * 75 + f as u32
}

fn bcd(v: u8) -> u8 {
    (v / 10) << 4 | (v % 10)
}

impl Disc {
    pub fn new(tracks: Vec<Track>, source: Box<dyn SectorSource>) -> Disc {
        Disc { tracks, source }
    }

    /// A plain 2048-byte-per-sector image (`.iso`) of `len` bytes: one Mode1 track.
    pub fn from_iso(len: u64, source: Box<dyn SectorSource>) -> Disc {
        let sectors = (len / DATA as u64) as u32;
        let t = Track {
            number: 1,
            kind: TrackKind::Mode1,
            sector_size: DATA as u16,
            gap_start: LEAD_IN,
            stored_start: LEAD_IN,
            start: LEAD_IN,
            end: LEAD_IN + sectors,
            file: 0,
            file_offset: 0,
        };
        Disc::new(vec![t], source)
    }

    /// The region of the license string in sector 4 (LBA 154): `E` (Europe), `A` (America), or
    /// `I` (Japan, or no license string). psx-spx "CDROM Disk Format": line 2 at 20h reads
    /// "Sony Computer Entertainment Euro" + " pe", "... Amer" + "  ica" or "... Inc.".
    pub fn licence_region(&mut self) -> u8 {
        let mut raw = [0u8; SECTOR];
        if self.read_raw(LEAD_IN + 4, &mut raw).is_err() {
            return b'I';
        }
        let line2 = &raw[24 + 0x20..24 + 0x40];
        match line2 {
            b"Sony Computer Entertainment Euro" => b'E',
            b"Sony Computer Entertainment Amer" => b'A',
            _ => b'I',
        }
    }

    /// One past the last sector of the program area (the lead-out's LBA).
    pub fn lead_out(&self) -> u32 {
        self.tracks.last().map_or(LEAD_IN, |t| t.end)
    }

    /// The track holding `lba` (gaps belong to the track after them).
    pub fn track_at(&self, lba: u32) -> Option<&Track> {
        self.tracks.iter().find(|t| lba >= t.gap_start && lba < t.end)
    }

    /// Reads the raw 2352-byte sector at `lba`.
    pub fn read_raw(&mut self, lba: u32, out: &mut [u8; SECTOR]) -> Result<TrackKind, DiscError> {
        let t = self.track_at(lba).ok_or(DiscError::OutOfRange(lba))?.clone();
        if lba < t.stored_start {
            out.fill(0);
            if t.kind != TrackKind::Audio {
                write_header(out, lba, t.kind);
            }
            return Ok(t.kind);
        }
        let off = t.file_offset + (lba - t.stored_start) as u64 * t.sector_size as u64;
        match t.sector_size as usize {
            SECTOR => self.source.read_at(t.file, off, out)?,
            2336 => {
                self.source.read_at(t.file, off, &mut out[16..])?;
                write_header(out, lba, t.kind);
            }
            DATA => {
                out.fill(0);
                let at = if t.kind == TrackKind::Mode2 { 24 } else { 16 };
                self.source.read_at(t.file, off, &mut out[at..at + DATA])?;
                write_header(out, lba, t.kind);
            }
            n => return Err(DiscError::Cue(format!("unsupported sector size {n}"))),
        }
        Ok(t.kind)
    }

    /// Reads the 2048 user bytes of a data sector (Mode1, or Mode2 Form1).
    pub fn read_data(&mut self, lba: u32, out: &mut [u8; DATA]) -> Result<(), DiscError> {
        let mut raw = [0u8; SECTOR];
        let kind = self.read_raw(lba, &mut raw)?;
        let at = match (kind, raw[15]) {
            (TrackKind::Audio, _) => return Err(DiscError::Filesystem(format!("sector {lba} is audio"))),
            (_, 1) => 16,
            (_, 2) => 24,
            (_, m) => return Err(DiscError::Filesystem(format!("sector {lba} has mode {m}"))),
        };
        out.copy_from_slice(&raw[at..at + DATA]);
        Ok(())
    }
}

/// Writes sync and the BCD header (minute, second, sector, mode) for `lba`.
fn write_header(out: &mut [u8; SECTOR], lba: u32, kind: TrackKind) {
    out[..12].copy_from_slice(&SYNC);
    let (m, s, f) = lba_to_msf(lba);
    out[12] = bcd(m);
    out[13] = bcd(s);
    out[14] = bcd(f);
    out[15] = if kind == TrackKind::Mode1 { 1 } else { 2 };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msf_round_trip() {
        assert_eq!(lba_to_msf(150), (0, 2, 0));
        assert_eq!(msf_to_lba(8, 13, 29), (8 * 60 + 13) * 75 + 29);
        for lba in [0, 74, 75, 4499, 4500, 333_000] {
            let (m, s, f) = lba_to_msf(lba);
            assert_eq!(msf_to_lba(m, s, f), lba);
        }
    }

    #[test]
    fn iso_sectors_get_a_mode1_header() {
        let mut img = vec![0u8; DATA * 20];
        img[DATA * 16] = 0xAB;
        let mut disc = Disc::from_iso(img.len() as u64, Box::new(MemSource(vec![img])));
        let mut raw = [0u8; SECTOR];
        disc.read_raw(166, &mut raw).unwrap();
        assert_eq!(&raw[..12], &SYNC);
        assert_eq!(&raw[12..16], &[0x00, 0x02, 0x16, 0x01], "00:02:16 BCD, mode 1");
        assert_eq!(raw[16], 0xAB);
        let mut d = [0u8; DATA];
        disc.read_data(166, &mut d).unwrap();
        assert_eq!(d[0], 0xAB);
        assert!(matches!(disc.read_raw(170, &mut raw), Err(DiscError::OutOfRange(170))));
    }
}
