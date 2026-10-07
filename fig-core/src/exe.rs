//! PS-X EXE files (psx-spx "CDROM File Playstation EXE and SYSTEM.CNF"): an 800h-byte header,
//! then the code and data, loaded unrelocated at the destination address.

use std::fmt;

pub const HEADER: usize = 0x800;

#[derive(Debug, PartialEq, Eq)]
pub enum ExeError {
    TooShort(usize),
    BadMagic,
    /// The text section does not fit the file.
    Truncated {
        want: usize,
        have: usize,
    },
}

impl fmt::Display for ExeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExeError::TooShort(n) => write!(f, "PS-X EXE: {n} bytes is shorter than the 800h-byte header"),
            ExeError::BadMagic => write!(f, "not a PS-X EXE (no \"PS-X EXE\" at offset 0)"),
            ExeError::Truncated { want, have } => write!(f, "PS-X EXE: header asks for {want:#x} bytes of text, file has {have:#x}"),
        }
    }
}

impl std::error::Error for ExeError {}

/// The header fields the loader uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExeHeader {
    pub pc: u32,
    pub gp: u32,
    /// Destination address of the text (the bytes after the header).
    pub t_addr: u32,
    pub t_size: u32,
    pub d_addr: u32,
    pub d_size: u32,
    /// The BSS ("memfill") region, zeroed before the jump.
    pub b_addr: u32,
    pub b_size: u32,
    /// Initial SP/FP base and offset (base 0 = keep the caller's stack).
    pub s_addr: u32,
    pub s_size: u32,
    /// The ASCII marker at 04Ch (the region string, often empty in homebrew).
    pub marker: String,
}

/// A parsed executable: its header and text bytes.
#[derive(Clone, Debug)]
pub struct Exe {
    pub header: ExeHeader,
    pub text: Vec<u8>,
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl Exe {
    pub fn parse(bytes: &[u8]) -> Result<Exe, ExeError> {
        if bytes.len() < HEADER {
            return Err(ExeError::TooShort(bytes.len()));
        }
        if &bytes[..8] != b"PS-X EXE" {
            return Err(ExeError::BadMagic);
        }
        let marker_bytes = &bytes[0x4C..HEADER];
        let end = marker_bytes.iter().position(|&b| b == 0).unwrap_or(marker_bytes.len());
        let header = ExeHeader {
            pc: le32(bytes, 0x10),
            gp: le32(bytes, 0x14),
            t_addr: le32(bytes, 0x18),
            t_size: le32(bytes, 0x1C),
            d_addr: le32(bytes, 0x20),
            d_size: le32(bytes, 0x24),
            b_addr: le32(bytes, 0x28),
            b_size: le32(bytes, 0x2C),
            s_addr: le32(bytes, 0x30),
            s_size: le32(bytes, 0x34),
            marker: String::from_utf8_lossy(&marker_bytes[..end]).into_owned(),
        };
        let want = header.t_size as usize;
        let have = bytes.len() - HEADER;
        // psx-spx: the size "must be N*800h"; some homebrew files are cut short of their last
        // padding, so only a text that needs bytes the file lacks entirely is refused.
        if want > have && want - have >= 0x800 {
            return Err(ExeError::Truncated { want, have });
        }
        let mut text = bytes[HEADER..HEADER + want.min(have)].to_vec();
        text.resize(want, 0);
        Ok(Exe { header, text })
    }
}

#[cfg(test)]
pub(crate) fn build(pc: u32, t_addr: u32, text: &[u8], bss: (u32, u32), stack: (u32, u32), gp: u32) -> Vec<u8> {
    let mut b = vec![0u8; HEADER];
    b[..8].copy_from_slice(b"PS-X EXE");
    let size = text.len().div_ceil(0x800) * 0x800;
    for (at, v) in
        [(0x10, pc), (0x14, gp), (0x18, t_addr), (0x1C, size as u32), (0x28, bss.0), (0x2C, bss.1), (0x30, stack.0), (0x34, stack.1)]
    {
        b[at..at + 4].copy_from_slice(&u32::to_le_bytes(v));
    }
    b[0x4C..0x4C + 15].copy_from_slice(b"Fig test region");
    b.extend_from_slice(text);
    b.resize(HEADER + size, 0);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_header_fields() {
        let f = build(0x8001_0040, 0x8001_0000, &[1, 2, 3, 4], (0x8002_0000, 0x100), (0x801F_FFF0, 0), 0x8003_0000);
        let e = Exe::parse(&f).unwrap();
        assert_eq!(e.header.pc, 0x8001_0040);
        assert_eq!(e.header.gp, 0x8003_0000);
        assert_eq!((e.header.t_addr, e.header.t_size), (0x8001_0000, 0x800));
        assert_eq!((e.header.b_addr, e.header.b_size), (0x8002_0000, 0x100));
        assert_eq!((e.header.s_addr, e.header.s_size), (0x801F_FFF0, 0));
        assert_eq!(e.header.marker, "Fig test region");
        assert_eq!(&e.text[..4], &[1, 2, 3, 4]);
        assert_eq!(e.text.len(), 0x800);
    }

    #[test]
    fn rejects_bad_files() {
        assert_eq!(Exe::parse(&[0; 16]).unwrap_err(), ExeError::TooShort(16));
        assert_eq!(Exe::parse(&[0; 0x800]).unwrap_err(), ExeError::BadMagic);
        let mut f = build(0, 0x8001_0000, &[0; 0x1000], (0, 0), (0, 0), 0);
        f.truncate(0x1000);
        assert!(matches!(Exe::parse(&f), Err(ExeError::Truncated { .. })));
    }
}
