//! Direct boot, the shell's job without the shell (psx-spx "CDROM File Playstation EXE and
//! SYSTEM.CNF", "A(43h) Exec", "A(51h) LoadExec"):
//!
//! 1. read the disc's ISO9660 filesystem;
//! 2. parse SYSTEM.CNF (`BOOT`, `TCB`, `EVENT`, `STACK`); with no SYSTEM.CNF, boot `PSX.EXE`;
//! 3. load the PS-X EXE's text at its destination;
//! 4. zero the BSS (memfill) area;
//! 5. set PC, GP, SP and FP as Exec does, with r4 = 1 and r5 = 0, and jump to the entry.
//!
//! On a disc the boot file's stack comes from SYSTEM.CNF (LoadExec replaces the header's stack
//! base with it, offset 0). A bare EXE (a test program) keeps its header stack; one whose stack
//! base is 0 gets the default stacktop 801FFF00h, as there is no caller's stack to keep.

use crate::cnf::{DEFAULT_STACK, SystemCnf};
use crate::cpu::reg;
use crate::disc::{Disc, DiscError, iso9660};
use crate::exe::{Exe, ExeError, ExeHeader};
use crate::{Psx, bios};
use std::fmt;

/// What provides the kernel. Fig only ever HLEs it (no BIOS file, in any frontend or test); the
/// boot path goes through this so an LLE image could be dropped in later without touching it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kernel {
    #[default]
    Hle,
}

/// Address of the SYSTEM.CNF argument string (psx-spx "Memory Map", 80h bytes).
pub const ARG_ADDR: u32 = 0x8000_0180;
pub const ARG_LEN: usize = 0x80;

#[derive(Debug)]
pub enum BootError {
    Exe(ExeError),
    Disc(DiscError),
    /// A section would land outside RAM and the scratchpad.
    Load {
        what: &'static str,
        addr: u32,
    },
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BootError::Exe(e) => e.fmt(f),
            BootError::Disc(e) => e.fmt(f),
            BootError::Load { what, addr } => write!(f, "boot: the {what} reaches {addr:08x}, outside RAM"),
        }
    }
}

impl std::error::Error for BootError {}

impl From<ExeError> for BootError {
    fn from(e: ExeError) -> BootError {
        BootError::Exe(e)
    }
}

impl From<DiscError> for BootError {
    fn from(e: DiscError) -> BootError {
        BootError::Disc(e)
    }
}

/// The registers Exec hands the entry point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryState {
    pub pc: u32,
    pub gp: u32,
    pub sp: u32,
    pub fp: u32,
    pub a0: u32,
    pub a1: u32,
    pub ra: u32,
}

/// What was booted.
#[derive(Clone, Debug)]
pub struct BootInfo {
    pub header: ExeHeader,
    /// SYSTEM.CNF as read (or its defaults when the disc has none); `None` for a bare EXE.
    pub cnf: Option<SystemCnf>,
    /// The disc path of the boot file, `None` for a bare EXE.
    pub path: Option<String>,
    pub entry: EntryState,
}

/// Loads `exe` and sets the CPU at its entry. `stack` overrides the header's SP/FP.
pub fn exec(psx: &mut Psx, exe: &Exe, stack: Option<u32>) -> Result<EntryState, BootError> {
    let h = &exe.header;
    psx.sys.mem.load(h.t_addr, &exe.text).map_err(|addr| BootError::Load { what: "text", addr })?;
    if h.b_size != 0 {
        psx.sys.mem.fill(h.b_addr, h.b_size, 0).map_err(|addr| BootError::Load { what: "BSS", addr })?;
    }
    let sp = match stack {
        Some(s) => s,
        None if h.s_addr != 0 => h.s_addr.wrapping_add(h.s_size),
        None => DEFAULT_STACK,
    };
    let e = EntryState { pc: h.pc, gp: h.gp, sp, fp: sp, a0: 1, a1: 0, ra: bios::BOOT_RETURN };
    let c = &mut psx.cpu;
    c.r = [0; 32];
    c.r[reg::GP] = e.gp;
    c.r[reg::SP] = e.sp;
    c.r[reg::FP] = e.fp;
    c.r[reg::A0] = e.a0;
    c.r[reg::A1] = e.a1;
    c.r[reg::RA] = e.ra;
    c.jump(e.pc);
    Ok(e)
}

/// Boots a bare PS-X EXE.
pub fn boot_exe(psx: &mut Psx, bytes: &[u8]) -> Result<BootInfo, BootError> {
    let exe = Exe::parse(bytes)?;
    crate::kernel::install(&mut psx.sys, &mut psx.cpu, &SystemCnf::default());
    let entry = exec(psx, &exe, None)?;
    Ok(BootInfo { header: exe.header, cnf: None, path: None, entry })
}

/// The disc's boot file as `boot_disc` would load it (SYSTEM.CNF's BOOT path, or PSX.EXE;1),
/// checked to be on the disc, without booting anything.
pub fn boot_file(disc: &mut Disc) -> Result<String, BootError> {
    let cnf = match iso9660::find(disc, "SYSTEM.CNF;1") {
        Ok(e) => SystemCnf::parse(&iso9660::read(disc, &e)?),
        Err(DiscError::NotFound(_)) => SystemCnf::default(),
        Err(e) => return Err(e.into()),
    };
    let path = cnf.boot_path().to_string();
    iso9660::find(disc, &path)?;
    Ok(path)
}

/// Boots the disc: SYSTEM.CNF (or PSX.EXE), the boot file, its argument at 00000180h.
pub fn boot_disc(psx: &mut Psx, disc: &mut Disc) -> Result<BootInfo, BootError> {
    let cnf = match iso9660::find(disc, "SYSTEM.CNF;1") {
        Ok(e) => SystemCnf::parse(&iso9660::read(disc, &e)?),
        Err(DiscError::NotFound(_)) => SystemCnf::default(),
        Err(e) => return Err(e.into()),
    };
    let path = cnf.boot_path().to_string();
    crate::kernel::install(&mut psx.sys, &mut psx.cpu, &cnf);
    let file = iso9660::find(disc, &path)?;
    let exe = Exe::parse(&iso9660::read(disc, &file)?)?;
    let mut arg = [0u8; ARG_LEN];
    let n = cnf.arg.len().min(ARG_LEN - 1);
    arg[..n].copy_from_slice(&cnf.arg.as_bytes()[..n]);
    psx.sys.mem.load(ARG_ADDR, &arg).map_err(|addr| BootError::Load { what: "argument", addr })?;
    let entry = exec(psx, &exe, Some(cnf.stack))?;
    Ok(BootInfo { header: exe.header, cnf: Some(cnf), path: Some(path), entry })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disc::testdisc;
    use crate::exe;

    fn sample() -> Vec<u8> {
        let text: Vec<u8> = (0..0x1000u32).map(|i| i as u8 ^ 0x5A).collect();
        exe::build(0x8001_0010, 0x8001_0000, &text, (0x8003_0000, 0x400), (0x801F_FFF0, 0x8), 0x8002_8000)
    }

    #[test]
    fn bare_exe_entry_state() {
        let mut psx = Psx::new();
        psx.sys.mem.fill(0x8003_0000, 0x400, 0xEE).unwrap();
        let info = psx.boot_exe(&sample()).unwrap().clone();
        let e = info.entry;
        assert_eq!(
            (e.pc, e.gp, e.sp, e.fp, e.a0, e.a1, e.ra),
            (0x8001_0010, 0x8002_8000, 0x801F_FFF8, 0x801F_FFF8, 1, 0, bios::BOOT_RETURN)
        );
        let c = &psx.cpu;
        assert_eq!(
            (c.pc, c.next_pc, c.r[reg::GP], c.r[reg::SP], c.r[reg::FP]),
            (0x8001_0010, 0x8001_0014, 0x8002_8000, 0x801F_FFF8, 0x801F_FFF8)
        );
        assert_eq!((c.r[reg::A0], c.r[reg::A1], c.r[reg::RA]), (1, 0, bios::BOOT_RETURN));
        assert_eq!(psx.sys.mem.peek32(0x8001_0000), Some(u32::from_le_bytes([0x5A, 0x5B, 0x58, 0x59])));
        assert_eq!(psx.sys.mem.ram[0x3_0000..0x3_0400].iter().filter(|&&b| b != 0).count(), 0, "BSS zeroed");
        assert_eq!(psx.sys.mem.ram[0x3_0400], 0, "past the BSS untouched (was never filled)");
    }

    #[test]
    fn disc_boot_uses_system_cnf() {
        let cnf = b"BOOT = cdrom:\\SLUS_000.01;1 hello world\r\nTCB = 4\r\nEVENT = 10\r\nSTACK = 801FFF00\r\n".to_vec();
        let mut disc = testdisc::build(&[("SYSTEM.CNF;1", cnf), ("SLUS_000.01;1", sample())]);
        let mut psx = Psx::new();
        let info = boot_disc(&mut psx, &mut disc).unwrap();
        assert_eq!(info.path.as_deref(), Some("SLUS_000.01;1"));
        assert_eq!((info.entry.sp, info.entry.fp), (0x801F_FF00, 0x801F_FF00), "SYSTEM.CNF STACK replaces the header's");
        assert_eq!(info.entry.pc, 0x8001_0010);
        assert_eq!(&psx.sys.mem.ram[0x180..0x18C], b"hello world\0");
    }

    #[test]
    fn boot_file_names_what_boot_disc_loads() {
        let cnf = b"BOOT = cdrom:\\SLUS_000.01;1\r\n".to_vec();
        let mut disc = testdisc::build(&[("SYSTEM.CNF;1", cnf), ("SLUS_000.01;1", sample())]);
        assert_eq!(boot_file(&mut disc).unwrap(), "SLUS_000.01;1");
        assert_eq!(boot_file(&mut testdisc::build(&[("PSX.EXE;1", sample())])).unwrap(), "PSX.EXE;1");
        assert!(boot_file(&mut testdisc::build(&[("README.TXT;1", vec![1])])).is_err(), "nothing to boot");
    }

    #[test]
    fn disc_without_system_cnf_boots_psx_exe() {
        let mut disc = testdisc::build(&[("PSX.EXE;1", sample())]);
        let mut psx = Psx::new();
        let info = boot_disc(&mut psx, &mut disc).unwrap();
        assert_eq!(info.path.as_deref(), Some("PSX.EXE;1"));
        assert_eq!(info.entry.sp, DEFAULT_STACK);
    }

    #[test]
    fn exe_outside_ram_is_refused() {
        let bad = exe::build(0x1F00_0000, 0x1F00_0000, &[0; 4], (0, 0), (0, 0), 0);
        assert!(matches!(Psx::new().boot_exe(&bad), Err(BootError::Load { what: "text", .. })));
    }
}
