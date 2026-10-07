//! The kernel's file functions for the CD-ROM device (psx-spx "File Functions"): open, lseek,
//! read, close on "cdrom:" paths, read straight from the disc's ISO9660 filesystem. Memory card
//! devices ("bu00:" etc.) come with the memory cards (M4) and fail until then.
//!
//! The BIOS reads synchronously through the drive; Fig charges the time that takes (double
//! speed, one sector at a time) so the guest clock moves as it would.

use super::*;
use crate::disc::{DATA, iso9660};

/// Handles 0 and 1 are std_io; files get 2..15 (psx-spx: 16 handles, 2 reserved).
pub const MAX_FILES: usize = 16;

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct OpenFile {
    /// First sector (absolute LBA) and size in bytes.
    pub lba: u32,
    pub size: u32,
    /// The file pointer.
    pub pos: u32,
}

/// Splits "cdrom:\PATH;1" (or "cdrom0:...") into the device and the path.
fn split(name: &[u8]) -> Option<(String, String)> {
    let s = String::from_utf8_lossy(name);
    let (dev, path) = s.split_once(':')?;
    Some((dev.to_ascii_lowercase(), path.to_string()))
}

/// B(32h) open(filename, accessmode): a handle (2..15) or -1.
pub fn open(sys: &mut System, name_at: u32, _mode: u32) -> u32 {
    let name = rd_str(sys, name_at, 128);
    if sys.kernel.trace {
        let line = format!("[fig] open {} @{}\n", String::from_utf8_lossy(&name), sys.now);
        sys.tty.push_str(&line);
    }
    let Some((dev, path)) = split(&name) else { return u32::MAX };
    if !dev.starts_with("cdrom") {
        note(sys, &format!("open({}) on a device Fig does not have yet", String::from_utf8_lossy(&name)));
        return u32::MAX;
    }
    let Some(disc) = sys.cdrom.disc.as_mut() else { return u32::MAX };
    let Ok(entry) = iso9660::find(disc, &path) else { return u32::MAX };
    if entry.is_dir {
        return u32::MAX;
    }
    let files = &mut sys.kernel.files;
    files.resize(MAX_FILES, None);
    let Some(fd) = (2..MAX_FILES).find(|&i| files[i].is_none()) else { return u32::MAX };
    files[fd] = Some(OpenFile { lba: entry.lba, size: entry.size, pos: 0 });
    fd as u32
}

fn file(sys: &mut System, fd: u32) -> Option<&mut OpenFile> {
    sys.kernel.files.get_mut(fd as usize).and_then(|f| f.as_mut())
}

/// B(33h) lseek(fd, offset, seektype): the new position, or -1.
pub fn lseek(sys: &mut System, fd: u32, offset: u32, kind: u32) -> u32 {
    let Some(f) = file(sys, fd) else { return u32::MAX };
    f.pos = match kind {
        0 => offset,
        1 => f.pos.wrapping_add(offset),
        // psx-spx: "Bugs. Should be from end of file." Fig takes the end, as intended.
        _ => f.size.wrapping_add(offset),
    };
    f.pos
}

/// B(34h) read(fd, dst, length): bytes read, or -1. The CD-ROM reads whole sectors, so a read
/// may run on past the file's size to the end of its last sector.
pub fn read(sys: &mut System, fd: u32, dst: u32, len: u32) -> u32 {
    let Some(f) = file(sys, fd).cloned() else { return u32::MAX };
    if len == 0 || len as i32 <= 0 {
        return u32::MAX;
    }
    let end = f.size.div_ceil(DATA as u32) * DATA as u32;
    let n = len.min(end.saturating_sub(f.pos));
    if sys.cdrom.disc.is_none() {
        return u32::MAX;
    }
    let mut buf = [0u8; DATA];
    let mut done = 0u32;
    let mut sectors = 0u64;
    while done < n {
        let p = f.pos + done;
        let disc = sys.cdrom.disc.as_mut().unwrap();
        if disc.read_data(f.lba + p / DATA as u32, &mut buf).is_err() {
            break;
        }
        sectors += 1;
        let at = (p % DATA as u32) as usize;
        let take = (DATA - at).min((n - done) as usize);
        for (i, &b) in buf[at..at + take].iter().enumerate() {
            wr8(sys, dst.wrapping_add(done + i as u32), b);
        }
        done += take as u32;
    }
    if let Some(f) = file(sys, fd) {
        f.pos += done;
    }
    // Double speed: 150 sectors a second.
    sys.advance_bulk(sectors * (crate::CPU_HZ as u64 / 150));
    done
}

/// B(36h) close(fd): fd, or -1.
pub fn close(sys: &mut System, fd: u32) -> u32 {
    match sys.kernel.files.get_mut(fd as usize) {
        Some(slot @ Some(_)) => {
            *slot = None;
            fd
        }
        _ => u32::MAX,
    }
}

/// Logs `msg` once.
fn note(sys: &mut System, msg: &str) {
    if !sys.kernel.noted.iter().any(|m| m == msg) {
        sys.kernel.noted.push(msg.to_string());
        sys.tty.push_str(&format!("[fig] kernel: {msg}\n"));
    }
}
