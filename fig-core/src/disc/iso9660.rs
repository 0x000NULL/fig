//! The ISO9660 filesystem (ECMA-119), as far as the PlayStation uses it (psx-spx "CDROM Disk
//! Format"): the primary volume descriptor at volume sector 16, directories and 8.3 names with a
//! `;1` version. Volume sector 0 is the disc's LBA 150 (00:02:00).

use super::{DATA, Disc, DiscError, LEAD_IN};

/// A directory entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The name as recorded, including any `;1`.
    pub name: String,
    /// Absolute LBA of the first sector.
    pub lba: u32,
    pub size: u32,
    pub is_dir: bool,
}

fn fs(msg: impl Into<String>) -> DiscError {
    DiscError::Filesystem(msg.into())
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Decodes the directory record at the start of `r` (its length byte is `r[0]`).
fn record(r: &[u8]) -> Result<Entry, DiscError> {
    let len = r[0] as usize;
    if len < 34 || len > r.len() {
        return Err(fs("short directory record"));
    }
    let name_len = r[32] as usize;
    let name = r.get(33..33 + name_len).ok_or_else(|| fs("directory name past its record"))?;
    let name = match name {
        [0] => ".".to_string(),
        [1] => "..".to_string(),
        n => String::from_utf8_lossy(n).into_owned(),
    };
    Ok(Entry { name, lba: LEAD_IN + le32(r, 2), size: le32(r, 10), is_dir: r[25] & 2 != 0 })
}

/// The root directory, from the primary volume descriptor.
pub fn root(disc: &mut Disc) -> Result<Entry, DiscError> {
    let mut pvd = [0u8; DATA];
    disc.read_data(LEAD_IN + 16, &mut pvd)?;
    if pvd[0] != 1 || &pvd[1..6] != b"CD001" {
        return Err(fs("no primary volume descriptor at sector 16"));
    }
    let mut e = record(&pvd[156..190])?;
    e.name = "\\".into();
    Ok(e)
}

/// Lists a directory.
pub fn list(disc: &mut Disc, dir: &Entry) -> Result<Vec<Entry>, DiscError> {
    if !dir.is_dir {
        return Err(fs(format!("{} is not a directory", dir.name)));
    }
    let mut out = Vec::new();
    let mut buf = [0u8; DATA];
    for s in 0..dir.size.div_ceil(DATA as u32) {
        disc.read_data(dir.lba + s, &mut buf)?;
        let mut at = 0;
        // A record never crosses a sector; a zero length byte pads to the next one.
        while at < DATA && buf[at] != 0 {
            let e = record(&buf[at..])?;
            at += buf[at] as usize;
            if e.name != "." && e.name != ".." {
                out.push(e);
            }
        }
    }
    Ok(out)
}

/// Compares a recorded name with a wanted one, case-insensitively; a missing version in either
/// matches any version.
fn same_name(recorded: &str, want: &str) -> bool {
    let strip = |s: &str| s.split_once(';').map_or(s, |(n, _)| n).to_string();
    if want.contains(';') && recorded.contains(';') {
        recorded.eq_ignore_ascii_case(want)
    } else {
        // ISO9660 file names without an extension are recorded with a trailing dot ("FOO.;1").
        strip(recorded).trim_end_matches('.').eq_ignore_ascii_case(strip(want).trim_end_matches('.'))
    }
}

/// Finds `path` (`\DIR\FILE.EXT;1`, `/` also accepted, any case) from the root.
pub fn find(disc: &mut Disc, path: &str) -> Result<Entry, DiscError> {
    let mut cur = root(disc)?;
    for part in path.split(['\\', '/']).filter(|p| !p.is_empty()) {
        cur = list(disc, &cur)?.into_iter().find(|e| same_name(&e.name, part)).ok_or_else(|| DiscError::NotFound(path.to_string()))?;
    }
    Ok(cur)
}

/// Reads a whole file.
pub fn read(disc: &mut Disc, file: &Entry) -> Result<Vec<u8>, DiscError> {
    let mut out = Vec::with_capacity(file.size as usize);
    let mut buf = [0u8; DATA];
    let mut left = file.size as usize;
    let mut lba = file.lba;
    while left > 0 {
        disc.read_data(lba, &mut buf)?;
        let n = left.min(DATA);
        out.extend_from_slice(&buf[..n]);
        left -= n;
        lba += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disc::testdisc;

    #[test]
    fn finds_files_in_the_root_and_a_subdirectory() {
        let mut d = testdisc::build(&[("SYSTEM.CNF;1", b"BOOT = cdrom:\\MAIN.EXE;1\r\n".to_vec()), ("DATA\\A.BIN;1", vec![7; 5000])]);
        let r = root(&mut d).unwrap();
        let names: Vec<String> = list(&mut d, &r).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["DATA", "SYSTEM.CNF;1"]);
        let cnf = find(&mut d, "system.cnf").unwrap();
        assert_eq!(read(&mut d, &cnf).unwrap(), b"BOOT = cdrom:\\MAIN.EXE;1\r\n");
        let a = find(&mut d, "\\DATA\\A.BIN;1").unwrap();
        assert_eq!((a.size, a.is_dir), (5000, false));
        assert_eq!(read(&mut d, &a).unwrap(), vec![7; 5000]);
        assert!(matches!(find(&mut d, "NOPE.EXE"), Err(DiscError::NotFound(_))));
    }

    #[test]
    fn names_compare_without_versions_and_trailing_dots() {
        assert!(same_name("SLUS_007.67;1", "slus_007.67;1"));
        assert!(same_name("SLUS_007.67;1", "SLUS_007.67"));
        assert!(same_name("README.;1", "README"));
        assert!(!same_name("SLUS_007.67;2", "SLUS_007.67;1"));
    }
}
