//! Builds small single-track Mode2/2352 discs in memory, for tests: an ISO9660 volume holding the
//! given files (paths like `DIR\NAME.EXT;1`). Each directory must fit one sector.

use super::{DATA, Disc, LEAD_IN, MemSource, SECTOR, SYNC, Track, TrackKind};
use std::collections::BTreeMap;

fn both16(v: u16) -> [u8; 4] {
    let [a, b] = v.to_le_bytes();
    [a, b, b, a]
}

fn both32(v: u32) -> [u8; 8] {
    let l = v.to_le_bytes();
    [l[0], l[1], l[2], l[3], l[3], l[2], l[1], l[0]]
}

fn dir_record(name: &[u8], lba: u32, size: u32, dir: bool) -> Vec<u8> {
    let mut r = vec![0u8; 33];
    r[2..10].copy_from_slice(&both32(lba));
    r[10..18].copy_from_slice(&both32(size));
    r[25] = if dir { 2 } else { 0 };
    r[28..32].copy_from_slice(&both16(1));
    r[32] = name.len() as u8;
    r.extend_from_slice(name);
    if r.len() % 2 == 1 {
        r.push(0);
    }
    r[0] = r.len() as u8;
    r
}

/// Encodes a Mode2 Form1 sector at absolute `lba` holding `data` (EDC/ECC left zero).
fn sector(lba: u32, data: &[u8]) -> [u8; SECTOR] {
    let mut s = [0u8; SECTOR];
    s[..12].copy_from_slice(&SYNC);
    let (m, sec, f) = super::lba_to_msf(lba);
    let bcd = |v: u8| (v / 10) << 4 | (v % 10);
    s[12..16].copy_from_slice(&[bcd(m), bcd(sec), bcd(f), 2]);
    s[18] = 0x08; // submode: data
    s[22] = 0x08;
    s[24..24 + data.len()].copy_from_slice(data);
    s
}

/// Builds the disc. Files are `(path, contents)`.
pub fn build(files: &[(&str, Vec<u8>)]) -> Disc {
    let image = image(files);
    let total = (image.len() / SECTOR) as u32;
    let track = Track {
        number: 1,
        kind: TrackKind::Mode2,
        sector_size: SECTOR as u16,
        gap_start: LEAD_IN,
        stored_start: LEAD_IN,
        start: LEAD_IN,
        end: LEAD_IN + total,
        file: 0,
        file_offset: 0,
    };
    Disc::new(vec![track], Box::new(MemSource(vec![image])))
}

/// The disc's one data track as a raw Mode2/2352 image (a `.bin`, starting at 00:02:00), for
/// tests that serve the bytes themselves (CORE-ABI v1.3 `FbFile` callbacks).
pub fn image(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    // Directory tree: dir path ("" = root) -> child names (dirs and files).
    let mut dirs: BTreeMap<String, Vec<(String, bool)>> = BTreeMap::new();
    dirs.insert(String::new(), Vec::new());
    for (path, _) in files {
        let parts: Vec<&str> = path.split('\\').collect();
        let mut parent = String::new();
        for (i, p) in parts.iter().enumerate() {
            let is_dir = i + 1 < parts.len();
            let entry = (p.to_string(), is_dir);
            let kids = dirs.entry(parent.clone()).or_default();
            if !kids.contains(&entry) {
                kids.push(entry);
            }
            if is_dir {
                parent = if parent.is_empty() { p.to_string() } else { format!("{parent}\\{p}") };
                dirs.entry(parent.clone()).or_default();
            }
        }
    }
    // Volume sectors: 16 PVD, 17 terminator, then one per directory, then the files.
    let mut next = 18u32;
    let dir_lba: BTreeMap<String, u32> = dirs.keys().map(|d| (d.clone(), (next, next += 1).0)).collect();
    let mut file_lba = BTreeMap::new();
    for (path, data) in files {
        file_lba.insert(path.to_string(), next);
        next += (data.len() as u32).div_ceil(DATA as u32).max(1);
    }
    let total = next as usize;
    let mut vol = vec![vec![0u8; DATA]; total];

    let mut pvd = vec![0u8; DATA];
    pvd[0] = 1;
    pvd[1..6].copy_from_slice(b"CD001");
    pvd[6] = 1;
    pvd[8..16].copy_from_slice(b"PLAYSTA ");
    pvd[80..88].copy_from_slice(&both32(total as u32));
    let root = dir_record(&[0], dir_lba[""], DATA as u32, true);
    pvd[156..156 + root.len()].copy_from_slice(&root);
    pvd[1024..1032].copy_from_slice(b"CD-XA001");
    vol[16] = pvd;
    vol[17][0] = 255;
    vol[17][1..6].copy_from_slice(b"CD001");

    for (d, kids) in &dirs {
        let me = dir_lba[d];
        let parent = d.rsplit_once('\\').map_or(String::new(), |(p, _)| p.to_string());
        let mut buf = dir_record(&[0], me, DATA as u32, true);
        buf.extend(dir_record(&[1], dir_lba[if d.is_empty() { "" } else { parent.as_str() }], DATA as u32, true));
        let mut kids = kids.clone();
        kids.sort();
        for (name, is_dir) in kids {
            let full = if d.is_empty() { name.clone() } else { format!("{d}\\{name}") };
            let (lba, size) = if is_dir {
                (dir_lba[&full], DATA as u32)
            } else {
                let data = &files.iter().find(|(p, _)| *p == full).unwrap().1;
                (file_lba[&full], data.len() as u32)
            };
            buf.extend(dir_record(name.as_bytes(), lba, size, is_dir));
        }
        assert!(buf.len() <= DATA, "test directory {d} overflows a sector");
        vol[me as usize][..buf.len()].copy_from_slice(&buf);
    }
    for (path, data) in files {
        let lba = file_lba[*path] as usize;
        for (i, chunk) in data.chunks(DATA).enumerate() {
            vol[lba + i][..chunk.len()].copy_from_slice(chunk);
        }
    }

    let mut image = Vec::with_capacity(total * SECTOR);
    for (i, s) in vol.iter().enumerate() {
        image.extend_from_slice(&sector(LEAD_IN + i as u32, s));
    }
    image
}

/// Writes `text` into sector 4's user data (LBA 154), where licensed discs carry "Licensed by
/// Sony Computer Entertainment ..." and the region (psx-spx; [`Disc::licence_region`]).
pub fn with_licence(mut image: Vec<u8>, text: &[u8]) -> Vec<u8> {
    let at = 4 * SECTOR + 24;
    image[at..at + text.len()].copy_from_slice(text);
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// psx-spx "CDROM Disk Format": line 1 is 32 bytes, line 2 starts at 20h.
    fn licence(line2: &[u8]) -> Vec<u8> {
        let mut t = b"          Licensed  by          ".to_vec();
        t.extend_from_slice(line2);
        t
    }

    #[test]
    fn the_licence_string_gives_the_region() {
        let files = [("PSX.EXE;1", vec![0u8; 16])];
        let disc = |img: Vec<u8>| {
            let track = build(&files).tracks[0].clone();
            Disc::new(vec![track], Box::new(MemSource(vec![img])))
        };
        assert_eq!(disc(image(&files)).licence_region(), b'I', "no licence string");
        assert_eq!(disc(with_licence(image(&files), &licence(b"Sony Computer Entertainment Euro pe   "))).licence_region(), b'E');
        assert_eq!(disc(with_licence(image(&files), &licence(b"Sony Computer Entertainment Amer  ica "))).licence_region(), b'A');
        assert_eq!(disc(with_licence(image(&files), &licence(b"Sony Computer Entertainment Inc.\n"))).licence_region(), b'I');
    }
}
