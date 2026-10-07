//! The kernel's memory card driver (psx-spx "Memory Card Functions", "File Functions", "Event
//! Summary" and "Memory Card Data Format"): the low-level sector functions (_card_info,
//! _card_read, _card_write, _card_status/_card_wait, _card_load, card_write_test), their
//! events, and the "bu00:"/"bu10:" file device (open/create, read, write, firstfile2/nextfile,
//! erase, rename, format).
//!
//! Fig's driver reaches the cards through the SIO0 device models directly (the BIOS clocks the
//! same frames through SIO0). Synchronous file I/O charges the guest clock the time the transfer
//! takes; asynchronous I/O and the low-level functions complete, with their events, on the next
//! PadCardIrq (VBlank), as the BIOS's own completions arrive on interrupt level.

use super::file::OpenFile;
use super::*;
use crate::sio::Card;

/// Event classes and specs (psx-spx "Event Summary").
pub const SW_CARD: u32 = 0xF400_0001;
pub const HW_CARD: u32 = 0xF000_0011;
pub const IOE: u32 = 0x0004;
pub const TIMEOUT: u32 = 0x0100;
pub const NEW: u32 = 0x2000;

/// _card_status values.
const READY: u8 = 0x01;
const BUSY_READ: u8 = 0x02;
const BUSY_WRITE: u8 = 0x04;
const BUSY_INFO: u8 = 0x08;
const FAIL_TIMEOUT: u8 = 0x11;
const FAIL: u8 = 0x21;

/// File error numbers (B(54h) _get_errno).
pub const ENOENT: u32 = 0x02;
pub const EBADF: u32 = 0x09;
pub const EIO: u32 = 0x10;
pub const EEXIST: u32 = 0x11;
pub const EXDEV: u32 = 0x12;
pub const ENODEV: u32 = 0x13;
pub const EINVAL: u32 = 0x16;
pub const ENOSPC: u32 = 0x1C;

/// One sector over the wire: 140 bytes at 250 kHz.
const SECTOR_CYCLES: u64 = crate::CPU_HZ as u64 * 140 * 8 / 250_000;
const SECTOR: usize = 0x80;
const BLOCK: u32 = 0x2000;

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct CardState {
    /// Per slot: the last command's result (0 reads as ready) and its busy code while in flight.
    status: [u8; 2],
    busy: [u8; 2],
    /// Events (class, spec) for the next PadCardIrq.
    pending: Vec<(u32, u32)>,
    /// _card_chan: the port of the last command.
    chan: u32,
    /// _new_card: ignore the card-changed flag on the next command.
    new_card: bool,
    /// _card_auto (stored; Fig never formats on its own).
    pub auto_format: bool,
    /// set_card_find_mode (0 = files, 1 = deleted files).
    find_mode: u32,
    /// The firstfile2/nextfile search: slot, pattern, next directory frame.
    find: Option<(u8, Vec<u8>, u8)>,
}

// ---- the card image ---------------------------------------------------------------------------

fn card(sys: &mut System, slot: usize) -> Option<&mut Card> {
    sys.sio0.cards.get_mut(slot).filter(|c| c.inserted)
}

fn formatted(c: &Card) -> bool {
    &c.data[..2] == b"MC"
}

/// The sector that holds `sector`'s data: its replacement when the broken-sector list names it.
fn remap(c: &Card, sector: usize) -> usize {
    for n in 0..20 {
        let f = &c.data[(16 + n) * SECTOR..];
        if u32::from_le_bytes([f[0], f[1], f[2], f[3]]) as usize == sector {
            return 36 + n;
        }
    }
    sector
}

fn read_sector(c: &Card, sector: usize, out: &mut [u8; SECTOR]) {
    let s = remap(c, sector);
    out.copy_from_slice(&c.data[s * SECTOR..s * SECTOR + SECTOR]);
}

fn write_sector(c: &mut Card, sector: usize, src: &[u8]) {
    let s = remap(c, sector);
    c.write_sector(s, src);
}

/// Directory frame `n` (1..15) for block `n`.
fn dir(c: &Card, n: u8) -> [u8; SECTOR] {
    let mut f = [0u8; SECTOR];
    read_sector(c, n as usize, &mut f);
    f
}

/// Rewrites directory frame `n` with its checksum.
fn put_dir(c: &mut Card, n: u8, mut f: [u8; SECTOR]) {
    f[127] = f[..127].iter().fold(0, |a, b| a ^ b);
    write_sector(c, n as usize, &f);
}

fn name_of(f: &[u8; SECTOR]) -> &[u8] {
    let n = &f[0x0A..0x1F];
    &n[..n.iter().position(|&b| b == 0).unwrap_or(n.len())]
}

/// psx-spx's wildcards: "?" matches one character (and, a documented bug, the end of the name,
/// which ends the match), "*" matches the rest.
fn matches(pat: &[u8], name: &[u8]) -> bool {
    for i in 0.. {
        let p = pat.get(i).copied().unwrap_or(0);
        let n = name.get(i).copied().unwrap_or(0);
        match p {
            b'*' => return true,
            0 => return n == 0,
            b'?' if n == 0 => return true,
            b'?' => {}
            _ if p != n => return false,
            _ => {}
        }
    }
    unreachable!()
}

/// The first directory frame from `start` whose name matches, among files (state 51h) or
/// deleted files (A1h).
fn find(c: &Card, pat: &[u8], deleted: bool, start: u8) -> Option<u8> {
    let state = if deleted { 0xA1 } else { 0x51 };
    (start..16).find(|&n| {
        let f = dir(c, n);
        f[0] == state && matches(pat, name_of(&f))
    })
}

/// A file's blocks, from its first directory frame along the next pointers.
fn chain(c: &Card, first: u8) -> Vec<u8> {
    let mut v = vec![first];
    let mut n = first;
    while v.len() < 15 {
        let f = dir(c, n);
        let next = u16::from_le_bytes([f[8], f[9]]);
        if next >= 15 {
            break;
        }
        n = next as u8 + 1;
        v.push(n);
    }
    v
}

/// "bu00:NAME" -> (slot, NAME); None for another device or a multitap port.
fn split(name: &[u8]) -> Option<(usize, Vec<u8>)> {
    let colon = name.iter().position(|&b| b == b':')?;
    let dev = name[..colon].to_ascii_lowercase();
    match dev.as_slice() {
        [b'b', b'u', s @ (b'0' | b'1'), b'0'] => Some(((s - b'0') as usize, name[colon + 1..].to_vec())),
        _ => None,
    }
}

pub fn is_card_device(name: &[u8]) -> bool {
    name.len() >= 2 && name[..2].eq_ignore_ascii_case(b"bu")
}

// ---- completion -----------------------------------------------------------------------------

fn slot_of(port: u32) -> usize {
    (port >> 4 & 1) as usize
}

/// Starts a low-level command on `slot`; it completes with `events` on the next PadCardIrq.
fn command(sys: &mut System, slot: usize, busy: u8, result: u8, events: &[(u32, u32)]) {
    let st = &mut sys.kernel.card;
    st.chan = (slot as u32) << 4;
    st.busy[slot] = busy;
    st.status[slot] = result;
    st.pending.extend_from_slice(events);
}

/// PadCardIrq's card half: finishes the commands in flight and delivers their events (pushed
/// as tasks; the bottom task hands the element's 0 back to the chain).
pub fn complete(sys: &mut System) {
    let st = &mut sys.kernel.card;
    st.busy = [0; 2];
    if st.pending.is_empty() {
        return;
    }
    let events = std::mem::take(&mut st.pending);
    sys.kernel.tasks.push(Task::IrqTail { ack: 0, exit: false });
    for &(class, spec) in events.iter().rev() {
        sys.kernel.tasks.push(Task::Deliver { class, spec, next: 0 });
    }
}

/// The result of a command that found no card, a changed card, or a good one.
fn check(sys: &mut System, slot: usize) -> Result<(), (u8, u32)> {
    let new_card = std::mem::take(&mut sys.kernel.card.new_card);
    match card(sys, slot) {
        None => Err((FAIL_TIMEOUT, TIMEOUT)),
        Some(c) if c.changed() && !new_card => Err((READY, NEW)),
        Some(_) => Ok(()),
    }
}

// ---- low-level functions --------------------------------------------------------------------

/// A(55h)/A(70h) _bu_init.
pub fn bu_init(sys: &mut System) -> u32 {
    sys.kernel.card = CardState::default();
    0
}

/// A(ABh) _card_info(port) / B(4Dh): a dummy read that reports the card's state.
pub fn info(sys: &mut System, port: u32) -> u32 {
    let slot = slot_of(port);
    let (result, spec) = match check(sys, slot) {
        Ok(()) => (READY, IOE),
        Err(e) => e,
    };
    command(sys, slot, BUSY_INFO, result, &[(HW_CARD, spec), (SW_CARD, spec)]);
    1
}

/// A(ACh) _card_load(port): reads the directory (Fig's is always current); reports an
/// unformatted card as NEW, as the BIOS does for a bad "MC" ID.
pub fn load(sys: &mut System, port: u32) -> u32 {
    let slot = slot_of(port);
    let (result, spec) = match card(sys, slot) {
        None => (FAIL_TIMEOUT, TIMEOUT),
        Some(c) if !formatted(c) => (FAIL, NEW),
        Some(_) => (READY, IOE),
    };
    command(sys, slot, BUSY_READ, result, &[(HW_CARD, spec), (SW_CARD, spec)]);
    1
}

/// B(4Fh) _card_read / B(4Eh) _card_write (port, sector, buf): 1, or 0 for a sector past 400h.
pub fn rw(sys: &mut System, port: u32, sector: u32, buf: u32, write: bool) -> u32 {
    if sector > 0x400 {
        return 0;
    }
    let slot = slot_of(port);
    let busy = if write { BUSY_WRITE } else { BUSY_READ };
    if let Err((result, spec)) = check(sys, slot) {
        command(sys, slot, busy, result, &[(HW_CARD, spec)]);
        return 1;
    }
    let mut data = [0xFFu8; SECTOR];
    if write {
        for (i, b) in data.iter_mut().enumerate() {
            *b = rd8(sys, buf + i as u32);
        }
        let c = card(sys, slot).unwrap();
        c.write_sector(sector as usize, &data);
    } else {
        let c = card(sys, slot).unwrap();
        if sector < 0x400 {
            data.copy_from_slice(&c.data[sector as usize * SECTOR..][..SECTOR]);
        }
        for (i, &b) in data.iter().enumerate() {
            wr8(sys, buf + i as u32, b);
        }
    }
    command(sys, slot, busy, READY, &[(HW_CARD, IOE)]);
    1
}

/// A(AFh) card_write_test(port): a dummy write to sector 3Fh, which clears the changed flag.
pub fn write_test(sys: &mut System, port: u32) -> u32 {
    let slot = slot_of(port);
    match card(sys, slot) {
        None => command(sys, slot, BUSY_WRITE, FAIL_TIMEOUT, &[(HW_CARD, TIMEOUT)]),
        Some(c) => {
            let s: Vec<u8> = c.data[0x3F * SECTOR..][..SECTOR].to_vec();
            c.write_sector(0x3F, &s);
            command(sys, slot, BUSY_WRITE, READY, &[(HW_CARD, IOE)]);
        }
    }
    1
}

/// B(50h) _new_card.
pub fn new_card(sys: &mut System) -> u32 {
    sys.kernel.card.new_card = true;
    0
}

/// B(5Ch) _card_status(slot) / B(5Dh) _card_wait(slot): the busy code while a command is in
/// flight (status only; wait returns its result).
pub fn status(sys: &System, slot: u32, wait: bool) -> u32 {
    let s = (slot & 1) as usize;
    let st = &sys.kernel.card;
    if st.busy[s] != 0 && !wait {
        return st.busy[s] as u32;
    }
    if st.status[s] == 0 { READY as u32 } else { st.status[s] as u32 }
}

/// B(58h) _card_chan.
pub fn chan(sys: &System) -> u32 {
    sys.kernel.card.chan
}

/// A(ADh) _card_auto(flag), C(1Ah)/C(1Dh) set/get_card_find_mode.
pub fn set_auto(sys: &mut System, flag: u32) -> u32 {
    sys.kernel.card.auto_format = flag != 0;
    0
}
pub fn set_find_mode(sys: &mut System, mode: u32) -> u32 {
    sys.kernel.card.find_mode = mode;
    0
}
pub fn find_mode(sys: &System) -> u32 {
    sys.kernel.card.find_mode
}

// ---- the bu: file device --------------------------------------------------------------------

fn fail(sys: &mut System, errno: u32) -> u32 {
    sys.kernel.errno = errno;
    u32::MAX
}

/// The same for the functions that return 1 = okay, 0 = failed.
fn fail0(sys: &mut System, errno: u32) -> u32 {
    sys.kernel.errno = errno;
    0
}

/// The card in `slot`, if it is there and formatted.
fn usable(sys: &mut System, slot: usize) -> Result<&mut Card, u32> {
    match card(sys, slot) {
        Some(c) if formatted(c) => Ok(c),
        _ => Err(EIO),
    }
}

/// open("bu00:NAME", mode): bit 9 creates the file with bits 16-31 blocks, bit 15 makes reads
/// and writes asynchronous. A handle, or -1.
pub fn open(sys: &mut System, name: &[u8], mode: u32) -> u32 {
    let Some((slot, path)) = split(name) else { return fail(sys, ENODEV) };
    if path.is_empty() {
        return fail(sys, ENOENT);
    }
    sys.advance_bulk(SECTOR_CYCLES); // the BIOS reads sector 0 on each open
    let c = match usable(sys, slot) {
        Ok(c) => c,
        Err(e) => return fail(sys, e),
    };
    let first = if mode & 0x200 != 0 {
        let blocks = (mode >> 16).max(1) as usize;
        if find(c, &path, false, 1).is_some() {
            return fail(sys, EEXIST);
        }
        let free: Vec<u8> = (1..16).filter(|&n| dir(c, n)[0] & 0xF0 == 0xA0).take(blocks).collect();
        if free.len() < blocks {
            return fail(sys, ENOSPC);
        }
        for (i, &n) in free.iter().enumerate() {
            let mut f = [0u8; SECTOR];
            f[0] = match (i, blocks) {
                (0, _) => 0x51,
                (i, b) if i + 1 == b => 0x53,
                _ => 0x52,
            };
            let next = free.get(i + 1).map_or(0xFFFF, |&m| m as u16 - 1);
            f[8..10].copy_from_slice(&next.to_le_bytes());
            if i == 0 {
                f[4..8].copy_from_slice(&(blocks as u32 * BLOCK).to_le_bytes());
                let len = path.len().min(20);
                f[0x0A..0x0A + len].copy_from_slice(&path[..len]);
            }
            put_dir(c, n, f);
        }
        sys.advance_bulk(blocks as u64 * SECTOR_CYCLES);
        free[0]
    } else {
        match find(c, &path, false, 1) {
            Some(n) => n,
            None => return fail(sys, ENOENT),
        }
    };
    let c = card(sys, slot).unwrap();
    let size = u32::from_le_bytes(dir(c, first)[4..8].try_into().unwrap());
    let files = &mut sys.kernel.files;
    files.resize(file::MAX_FILES, None);
    let Some(fd) = (2..file::MAX_FILES).find(|&i| files[i].is_none()) else { return fail(sys, 0x18) };
    files[fd] = Some(OpenFile { lba: first as u32, size, pos: 0, card: Some(slot as u8), mode });
    fd as u32
}

/// read/write on a card file from a sector-aligned position: bytes moved, or -1. The card moves
/// whole sectors; a length that is not a multiple of 80h (psx-spx asks for one, SotN reads 2B8h)
/// moves only its bytes of the last sector (a write keeps the rest of it), and the position
/// advances to the next sector (Fig's choice where psx-spx is silent).
pub fn transfer(sys: &mut System, fd: u32, f: &OpenFile, buf: u32, len: u32, write: bool) -> u32 {
    let slot = f.card.unwrap() as usize;
    if !f.pos.is_multiple_of(SECTOR as u32) || f.pos >= f.size {
        return fail(sys, EINVAL);
    }
    let n = len.min(f.size - f.pos);
    let c = match usable(sys, slot) {
        Ok(c) => c,
        Err(e) => return fail(sys, e),
    };
    let blocks = chain(c, f.lba as u8);
    let sectors = n.div_ceil(SECTOR as u32);
    let mut sector = [0u8; SECTOR];
    for k in 0..sectors {
        let p = f.pos + k * SECTOR as u32;
        let Some(&block) = blocks.get((p / BLOCK) as usize) else { break };
        let s = block as usize * 64 + (p % BLOCK) as usize / SECTOR;
        let at = buf.wrapping_add(k * SECTOR as u32);
        let take = (n - k * SECTOR as u32).min(SECTOR as u32) as usize;
        read_sector(card(sys, slot).unwrap(), s, &mut sector);
        if write {
            for (i, b) in sector[..take].iter_mut().enumerate() {
                *b = rd8(sys, at + i as u32);
            }
            write_sector(card(sys, slot).unwrap(), s, &sector);
        } else {
            for (i, &b) in sector[..take].iter().enumerate() {
                wr8(sys, at + i as u32, b);
            }
        }
    }
    if let Some(Some(of)) = sys.kernel.files.get_mut(fd as usize) {
        of.pos += sectors * SECTOR as u32;
    }
    if f.mode & 0x8000 != 0 {
        // Asynchronous: done on interrupt level, reported with the handle's event and SwCARD.
        let busy = if write { BUSY_WRITE } else { BUSY_READ };
        command(sys, slot, busy, READY, &[(HW_CARD, IOE), (fd, IOE), (SW_CARD, IOE)]);
        // Nothing has moved yet when the call returns, so the count is 0: Spyro loops on
        // `while (write(fd, buf, 1400h) != 0)` after an async open (COMPAT "Memory cards").
        return 0;
    }
    sys.advance_bulk(sectors as u64 * SECTOR_CYCLES);
    n
}

/// Fills a direntry (psx-spx "firstfile2") from directory frame `n`.
fn direntry(sys: &mut System, at: u32, slot: usize, n: u8) {
    let f = dir(card(sys, slot).unwrap(), n);
    for (i, &b) in f[0x0A..0x1E].iter().enumerate() {
        wr8(sys, at + i as u32, b);
    }
    wr32(sys, at + 0x14, if f[0] & 0xF0 == 0xA0 { 0xA0 } else { 0x50 });
    wr32(sys, at + 0x18, u32::from_le_bytes(f[4..8].try_into().unwrap()));
    wr32(sys, at + 0x1C, 0);
    wr32(sys, at + 0x20, n as u32 * 64);
    wr32(sys, at + 0x24, 0);
}

/// B(42h) firstfile2(name, direntry) / B(43h) nextfile(direntry) on bu:: the direntry, or 0.
/// A name without a path ("bu00:") lists every file (psx-spx: "if path is omitted after the
/// device, the current directory will be used"; SotN's file select relies on it).
pub fn first_file(sys: &mut System, name: &[u8], at: u32) -> u32 {
    let Some((slot, mut pat)) = split(name) else { return 0 };
    if pat.is_empty() {
        pat = b"*".to_vec();
    }
    sys.kernel.card.find = Some((slot as u8, pat, 1));
    next_file(sys, at)
}

pub fn next_file(sys: &mut System, at: u32) -> u32 {
    let Some((slot, pat, start)) = sys.kernel.card.find.clone() else { return 0 };
    let deleted = sys.kernel.card.find_mode == 1;
    let Ok(c) = usable(sys, slot as usize) else { return 0 };
    let Some(n) = find(c, &pat, deleted, start) else {
        sys.kernel.card.find = None;
        return 0;
    };
    sys.kernel.card.find = Some((slot, pat, n + 1));
    direntry(sys, at, slot as usize, n);
    at
}

/// B(45h) erase(name) / B(46h) undelete(name): 1 or 0.
pub fn erase(sys: &mut System, name: &[u8], undelete: bool) -> u32 {
    let Some((slot, path)) = split(name) else { return fail0(sys, ENODEV) };
    let c = match usable(sys, slot) {
        Ok(c) => c,
        Err(e) => return fail0(sys, e),
    };
    let Some(first) = find(c, &path, undelete, 1) else { return fail0(sys, ENOENT) };
    if undelete && find(c, name_of(&dir(c, first)), false, 1).is_some() {
        return fail0(sys, EEXIST);
    }
    for n in chain(c, first) {
        let mut f = dir(c, n);
        f[0] = if undelete { f[0] - 0x50 } else { f[0] + 0x50 };
        put_dir(c, n, f);
    }
    sys.advance_bulk(SECTOR_CYCLES);
    1
}

/// B(44h) rename(old, new): 1 or 0.
pub fn rename(sys: &mut System, old: &[u8], new: &[u8]) -> u32 {
    let (Some((slot, from)), Some((slot2, to))) = (split(old), split(new)) else { return fail0(sys, ENODEV) };
    if slot != slot2 {
        return fail0(sys, EXDEV);
    }
    let c = match usable(sys, slot) {
        Ok(c) => c,
        Err(e) => return fail0(sys, e),
    };
    if find(c, &to, false, 1).is_some() {
        return fail0(sys, EEXIST);
    }
    let Some(n) = find(c, &from, false, 1) else { return fail0(sys, ENOENT) };
    let mut f = dir(c, n);
    f[0x0A..0x1F].fill(0);
    let len = to.len().min(20);
    f[0x0A..0x0A + len].copy_from_slice(&to[..len]);
    put_dir(c, n, f);
    sys.advance_bulk(SECTOR_CYCLES);
    1
}

/// B(41h) format("bu00:"): a fresh directory block. 1 or 0.
pub fn format(sys: &mut System, name: &[u8]) -> u32 {
    let Some((slot, _)) = split(name) else { return fail0(sys, ENODEV) };
    let Some(c) = card(sys, slot) else { return fail0(sys, EIO) };
    let fresh = crate::sio::formatted();
    for s in 0..64 {
        c.write_sector(s, &fresh[s * SECTOR..][..SECTOR]);
    }
    sys.advance_bulk(64 * SECTOR_CYCLES);
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_write_find_read_erase() {
        let mut sys = System::new();
        let name = b"bu00:BASLUS-00067DRAX00";
        // Two blocks, created and opened.
        let fd = open(&mut sys, name, 0x0002_0200);
        assert_eq!(fd, 2);
        assert_eq!(open(&mut sys, name, 0x0001_0200), u32::MAX, "exists");
        assert_eq!(sys.kernel.errno, EEXIST);
        let buf = 0x8001_0000;
        for i in 0..0x4000 {
            wr8(&mut sys, buf + i, ((i * 7) >> 3) as u8);
        }
        let f = sys.kernel.files[2].clone().unwrap();
        assert_eq!(transfer(&mut sys, 2, &f, buf, 0x4000, true), 0x4000);
        let f = sys.kernel.files[2].clone().unwrap();
        assert_eq!(transfer(&mut sys, 2, &f, buf, 0x80, true), u32::MAX, "at the end");
        sys.kernel.files[2] = None;
        // The directory: 51h then 53h, the next pointer, the size, the name, checksums.
        let c = &sys.sio0.cards[0];
        assert_eq!((dir(c, 1)[0], dir(c, 2)[0], dir(c, 3)[0]), (0x51, 0x53, 0xA0));
        assert_eq!(u16::from_le_bytes([dir(c, 1)[8], dir(c, 1)[9]]), 1);
        assert_eq!(&c.data[0x80 + 4..0x80 + 8], &0x4000u32.to_le_bytes());
        assert_eq!(c.data[0x80..0x100].iter().fold(0, |a, b| a ^ b), 0);
        assert_eq!(&c.data[0x4000..0x4004], &[0, 0, 1, 2]);
        assert!(!c.changed() && c.dirty);
        // firstfile2 with a wildcard, then nextfile runs out.
        let de = 0x8002_0000;
        assert_eq!(first_file(&mut sys, b"bu00:BASLUS-00067*", de), de);
        assert_eq!(rd_str(&sys, de, 0x14), b"BASLUS-00067DRAX00");
        assert_eq!((rd32(&sys, de + 0x14), rd32(&sys, de + 0x18)), (0x50, 0x4000));
        assert_eq!(next_file(&mut sys, de), 0);
        assert_eq!(first_file(&mut sys, b"bu00:", de), de, "no path lists every file");
        // Read the second block back through a fresh handle.
        let fd = open(&mut sys, b"bu00:BASLUS-00067DRAX0?", 0x1);
        let f = sys.kernel.files[fd as usize].clone().unwrap();
        lseek_to(&mut sys, fd, 0x2000);
        let f = OpenFile { pos: 0x2000, ..f };
        let out = 0x8003_0000;
        assert_eq!(transfer(&mut sys, fd, &f, out, 0x80, false), 0x80);
        assert_eq!(rd8(&sys, out + 5), ((0x2005 * 7) >> 3) as u8);
        // A length that is not a multiple of 80h moves only its bytes and skips to the next sector.
        wr8(&mut sys, out + 0x10, 0xEE);
        let f = sys.kernel.files[fd as usize].clone().unwrap();
        assert_eq!(transfer(&mut sys, fd, &OpenFile { pos: 0x2000, ..f }, out, 0x10, false), 0x10);
        assert_eq!(rd8(&sys, out + 0x10), 0xEE, "nothing past the length");
        assert_eq!(sys.kernel.files[fd as usize].as_ref().unwrap().pos, 0x2000 + 0x80 + 0x80);
        // Erase marks the chain deleted; the space is free again.
        assert_eq!(erase(&mut sys, name, false), 1);
        let c = &sys.sio0.cards[0];
        assert_eq!((dir(c, 1)[0], dir(c, 2)[0]), (0xA1, 0xA3));
        assert_eq!(first_file(&mut sys, b"bu00:*", de), 0);
        assert_eq!(open(&mut sys, b"bu10:X", 0x0001_0200), u32::MAX, "no card in slot 2");
    }

    fn lseek_to(sys: &mut System, fd: u32, pos: u32) {
        assert_eq!(file::lseek(sys, fd, pos, 0), pos);
    }

    #[test]
    fn info_reports_a_new_card_then_ok_and_no_card() {
        let mut sys = System::new();
        info(&mut sys, 0x00);
        info(&mut sys, 0x10);
        assert_eq!(sys.kernel.card.pending, [(HW_CARD, NEW), (SW_CARD, NEW), (HW_CARD, TIMEOUT), (SW_CARD, TIMEOUT)]);
        assert_eq!((status(&sys, 0, false), status(&sys, 1, true)), (BUSY_INFO as u32, FAIL_TIMEOUT as u32));
        complete(&mut sys);
        assert_eq!(status(&sys, 0, false), READY as u32);
        write_test(&mut sys, 0x00);
        sys.kernel.card.pending.clear();
        info(&mut sys, 0x00);
        assert_eq!(sys.kernel.card.pending, [(HW_CARD, IOE), (SW_CARD, IOE)]);
    }
}
