//! CDRWIN cue sheets (psx-spx "CDROM Disk Images CUE/BIN/CDT"), single-file and one file per
//! track (the Redump layout).
//!
//! Cue times are positions inside each FILE. The first file starts at 00:02:00 (LBA 150); each
//! later file starts where the previous one ended. `PREGAP` sectors are not stored and push every
//! later position back; an `INDEX 00` pregap is stored. A `POSTGAP` is not stored either: it
//! becomes part of the next track's unstored gap (or is dropped after the last track).

use super::{DiscError, LEAD_IN, Track, TrackKind};

/// A parsed cue sheet: the files it names (in order) and the tracks laid out over them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueSheet {
    pub files: Vec<String>,
    pub tracks: Vec<Track>,
}

struct Raw {
    number: u8,
    kind: TrackKind,
    size: u16,
    file: usize,
    pregap: u32,
    postgap: u32,
    index0: Option<u32>,
    index1: Option<u32>,
}

fn err(line: usize, msg: impl std::fmt::Display) -> DiscError {
    DiscError::Cue(format!("line {}: {msg}", line + 1))
}

fn parse_msf(line: usize, s: &str) -> Result<u32, DiscError> {
    let p: Vec<&str> = s.split(':').collect();
    let n = |v: &str| v.parse::<u32>().map_err(|_| err(line, format!("bad time {s}")));
    match p.as_slice() {
        [m, s2, f] => {
            let (m, s2, f) = (n(m)?, n(s2)?, n(f)?);
            if s2 >= 60 || f >= 75 {
                return Err(err(line, format!("bad time {s}")));
            }
            Ok((m * 60 + s2) * 75 + f)
        }
        _ => Err(err(line, format!("bad time {s}"))),
    }
}

fn track_kind(line: usize, t: &str) -> Result<(TrackKind, u16), DiscError> {
    Ok(match t.to_ascii_uppercase().as_str() {
        "AUDIO" => (TrackKind::Audio, 2352),
        "MODE1/2048" => (TrackKind::Mode1, 2048),
        "MODE1/2352" => (TrackKind::Mode1, 2352),
        "MODE2/2048" => (TrackKind::Mode2, 2048),
        "MODE2/2336" | "CDI/2336" => (TrackKind::Mode2, 2336),
        "MODE2/2352" | "CDI/2352" => (TrackKind::Mode2, 2352),
        other => return Err(err(line, format!("unsupported track type {other}"))),
    })
}

/// The file name of a `FILE` line: quoted (may hold spaces) or a single word.
fn file_name(line: usize, rest: &str) -> Result<String, DiscError> {
    let rest = rest.trim();
    if let Some(q) = rest.strip_prefix('"') {
        let end = q.find('"').ok_or_else(|| err(line, "unterminated file name"))?;
        Ok(q[..end].to_string())
    } else {
        rest.split_whitespace().next().map(str::to_string).ok_or_else(|| err(line, "FILE without a name"))
    }
}

/// Parses `text`; `file_size(name)` gives each named file's length in bytes.
pub fn parse(text: &str, mut file_size: impl FnMut(&str) -> Result<u64, DiscError>) -> Result<CueSheet, DiscError> {
    let mut files: Vec<String> = Vec::new();
    let mut raws: Vec<Raw> = Vec::new();
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}');
        let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match cmd.to_ascii_uppercase().as_str() {
            "" | "REM" | "CATALOG" | "CDTEXTFILE" | "PERFORMER" | "SONGWRITER" | "TITLE" | "ISRC" | "FLAGS" => {}
            "FILE" => files.push(file_name(ln, rest)?),
            "TRACK" => {
                let mut w = rest.split_whitespace();
                let number = w.next().and_then(|n| n.parse().ok()).ok_or_else(|| err(ln, "bad track number"))?;
                let (kind, size) = track_kind(ln, w.next().unwrap_or(""))?;
                if files.is_empty() {
                    return Err(err(ln, "TRACK before FILE"));
                }
                raws.push(Raw { number, kind, size, file: files.len() - 1, pregap: 0, postgap: 0, index0: None, index1: None });
            }
            "INDEX" | "PREGAP" | "POSTGAP" => {
                let t = raws.last_mut().ok_or_else(|| err(ln, format!("{cmd} before TRACK")))?;
                let mut w = rest.split_whitespace();
                if cmd.eq_ignore_ascii_case("INDEX") {
                    let n: u32 = w.next().and_then(|n| n.parse().ok()).ok_or_else(|| err(ln, "bad index"))?;
                    let at = parse_msf(ln, w.next().unwrap_or(""))?;
                    match n {
                        0 => t.index0 = Some(at),
                        1 => t.index1 = Some(at),
                        _ => {} // sub-indices only matter to subchannel Q (later)
                    }
                } else {
                    let len = parse_msf(ln, w.next().unwrap_or(""))?;
                    if cmd.eq_ignore_ascii_case("PREGAP") {
                        t.pregap = len;
                    } else {
                        t.postgap = len;
                    }
                }
            }
            other => return Err(err(ln, format!("unknown command {other}"))),
        }
    }
    if raws.is_empty() {
        return Err(DiscError::Cue("no tracks".into()));
    }

    let sizes = files.iter().map(|f| file_size(f)).collect::<Result<Vec<u64>, _>>()?;
    let mut tracks: Vec<Track> = Vec::with_capacity(raws.len());
    let mut file_base = LEAD_IN; // LBA of the current file's first sector, gaps included
    let mut gap = 0u32; // unstored gap sectors so far in the current file
    let mut carry = 0u32; // a POSTGAP waiting to become the next track's gap
    for (i, r) in raws.iter().enumerate() {
        let index1 = r.index1.ok_or_else(|| DiscError::Cue(format!("track {} has no INDEX 01", r.number)))?;
        let first = r.index0.unwrap_or(index1);
        if first > index1 {
            return Err(DiscError::Cue(format!("track {}: INDEX 00 after INDEX 01", r.number)));
        }
        let new_file = i == 0 || raws[i - 1].file != r.file;
        if new_file && i > 0 {
            file_base = tracks[i - 1].end;
            gap = 0;
        }
        // The byte offset of this track's first stored sector in its file.
        let file_offset = if new_file {
            first as u64 * r.size as u64
        } else {
            let p = &raws[i - 1];
            let pfirst = p.index0.unwrap_or(p.index1.unwrap_or(0));
            if first < pfirst {
                return Err(DiscError::Cue(format!("track {} starts before track {}", r.number, p.number)));
            }
            tracks[i - 1].file_offset + (first - pfirst) as u64 * p.size as u64
        };
        let unstored = r.pregap + carry;
        carry = r.postgap;
        gap += unstored;
        let stored_start = file_base + gap + first;
        if !new_file {
            tracks[i - 1].end = stored_start - unstored;
        }
        let size = sizes[r.file];
        if file_offset > size {
            return Err(DiscError::Cue(format!("track {} starts past the end of {}", r.number, files[r.file])));
        }
        let end = stored_start + ((size - file_offset) / r.size as u64) as u32;
        tracks.push(Track {
            number: r.number,
            kind: r.kind,
            sector_size: r.size,
            gap_start: stored_start - unstored,
            stored_start,
            start: file_base + gap + index1,
            end,
            file: r.file,
            file_offset,
        });
    }
    Ok(CueSheet { files, tracks })
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 2352;

    #[test]
    fn psx_spx_example_single_file() {
        let cue = "FILE \"PATH\\FILENAME.BIN\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n\
                   TRACK 02 AUDIO\n PREGAP 00:02:00\n INDEX 01 08:09:29\n\
                   TRACK 03 AUDIO\n INDEX 00 14:00:29\n INDEX 01 14:02:29\n";
        let total = 20 * 60 * 75;
        let c = parse(cue, |_| Ok(total * S)).unwrap();
        let t = &c.tracks;
        assert_eq!(c.files, ["PATH\\FILENAME.BIN"]);
        assert_eq!((t[0].start, t[0].end), (150, msf(8, 11, 29)), "track 1 ends at track 2's unstored gap");
        // psx-spx: real address = 08:13:29 (+2 seconds + pregap)
        assert_eq!((t[1].gap_start, t[1].stored_start, t[1].start), (msf(8, 11, 29), msf(8, 13, 29), msf(8, 13, 29)));
        assert_eq!(t[1].file_offset, msf(8, 9, 29) as u64 * S);
        // INDEX 00 14:00:29 -> 14:04:29, INDEX 01 -> 14:06:29
        assert_eq!((t[2].stored_start, t[2].start), (msf(14, 4, 29), msf(14, 6, 29)));
        assert_eq!(t[1].end, t[2].stored_start);
        assert_eq!(t[2].file_offset, msf(14, 0, 29) as u64 * S);
        assert_eq!(t[2].end, t[2].stored_start + (total as u32 - msf(14, 0, 29)));
    }

    #[test]
    fn redump_one_file_per_track() {
        let cue = "FILE \"Game (Track 1).bin\" BINARY\r\n  TRACK 01 MODE2/2352\r\n    INDEX 01 00:00:00\r\n\
                   FILE \"Game (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:02:00\r\n";
        let c = parse(cue, |n| Ok(if n.contains("1)") { 1000 * S } else { 500 * S })).unwrap();
        let t = &c.tracks;
        assert_eq!((t[0].start, t[0].end, t[0].file), (150, 1150, 0));
        assert_eq!((t[1].stored_start, t[1].start, t[1].end, t[1].file, t[1].file_offset), (1150, 1300, 1650, 1, 0));
    }

    #[test]
    fn errors_name_the_line() {
        let e = parse("FILE x.bin BINARY\nTRACK 01 MODE3/1\n", |_| Ok(0)).unwrap_err();
        assert!(e.to_string().contains("line 2"), "{e}");
        assert!(parse("TRACK 01 AUDIO\n", |_| Ok(0)).is_err());
    }

    fn msf(m: u32, s: u32, f: u32) -> u32 {
        (m * 60 + s) * 75 + f
    }
}
