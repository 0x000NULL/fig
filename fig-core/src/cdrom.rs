//! The CD-ROM controller (psx-spx "CDROM Drive"): the decoder's host interface at
//! 1F801800h-1F801803h (four banks), the HC05's command handling with its acknowledge/complete
//! responses and queued interrupt causes, sector reading at 75/150 per second into a data FIFO
//! (RDDATA and DMA3), and IRQ2.
//!
//! Timings are psx-spx's measured averages where it gives them (first response, GetID, Pause,
//! Stop, the sector rate); seek and spin-up times are unknown there, and Init's second response
//! is not given: those are fitted to ps1-tests cdrom/timing on hardware (M7, COMPAT "CD-ROM
//! timing"). CD-DA sectors under Play and XA-ADPCM sectors under Read go to the sound
//! output ([`CdAudio`], ATV0-ATV3 and ADPCTL), which the SPU takes its CD input from.

use crate::cdaudio::CdAudio;
use crate::disc::{self, Disc, TrackKind};
use crate::irq::{self, Irq};

/// CPU cycles per sector at single speed: SystemClock * 930h / 4 / 44100 (psx-spx).
const SECTOR_1X: u64 = 33_868_800 * 0x930 / 4 / 44_100;
/// First response (acknowledge) delays, psx-spx "Response Timings" averages.
const ACK: u64 = 0xC4E1;
const ACK_STOPPED: u64 = 0x5CF4;
const ACK_INIT: u64 = 0x13CCE;
/// Init's second response: ps1-tests cdrom/timing's hardware average (138,448..600,632).
const INIT_DONE: u64 = 476_300;
/// A seek's fixed part: fitted to cdrom/timing's first sector after Setloc + ReadN 100 sectors
/// back at single speed (hardware 668k..984k cycles, average 784k, one sector included).
const SEEK_BASE: u64 = 330_000;
/// GetID's second response; Pause's when already paused; Stop's when already stopped.
const GETID_DONE: u64 = 0x4A00;
const PAUSE_IDLE: u64 = 0x1DF2;
const STOP_IDLE: u64 = 0x1D7B;
/// How soon the HC05's loop looks again at a cause the CPU has not cleared yet.
const RETRY: u64 = 0x800;
/// HC05 firmware date and version for Test 20h: 10 Jan 1997, vC2 (PU-18, US/Europe).
const VERSION: [u8; 4] = [0x97, 0x01, 0x10, 0xC2];

/// Interrupt causes (HINTSTS bits 0-2).
const DATA_READY: u8 = 1;
const COMPLETE: u8 = 2;
const ACKNOWLEDGE: u8 = 3;
const END: u8 = 4;
const ERROR: u8 = 5;

/// What the drive head is doing (stat bits 5-7: only one at a time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum Activity {
    Idle,
    /// Seeking; then reading, playing or stopping still (a plain SeekL/SeekP).
    Seeking(After),
    Reading,
    Playing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum After {
    Read,
    Play,
    Seek,
}

/// A second response waiting for its time and for the CPU to clear the cause before it.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
struct Pending {
    at: u64,
    cause: u8,
    bytes: [u8; 16],
    len: usize,
}

#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Cdrom {
    /// The inserted disc (not part of a save state: the frontend re-inserts it).
    #[cfg_attr(feature = "savestate", serde(skip))]
    pub disc: Option<Disc>,
    /// Log register accesses and responses here (debugging; `fig-test --trace-cd`).
    pub trace: Option<String>,
    bank: u8,
    params: [u8; 16],
    param_len: usize,
    result: [u8; 16],
    result_len: usize,
    result_pos: usize,
    int_mask: u8,
    int_flags: u8,
    /// The command byte written and not yet taken by the HC05, and when it will look.
    command: Option<u8>,
    command_at: u64,
    pending: Vec<Pending>,
    motor: bool,
    /// Stat bit 4, latched: "is/was open".
    shell_open: bool,
    /// The door itself.
    lid_open: bool,
    activity: Activity,
    mode: u8,
    filter_file: u8,
    filter_channel: u8,
    /// The sound output: CD-DA and decoded XA-ADPCM frames for the SPU, the volumes, the mutes.
    pub audio: CdAudio,
    setloc: u32,
    setloc_pending: bool,
    /// The head's position: the next sector to read.
    pos: u32,
    /// When the next sector passes the head (reading or playing), or when a seek ends.
    sector_at: u64,
    /// Sectors since Play started (for report packets).
    played: u32,
    /// The newest sector read, and whether its data ready is still owed.
    newest: Vec<u8>,
    newest_owed: bool,
    /// When the HC05 will post the owed sector (after the CPU clears the cause before it).
    owed_at: u64,
    /// The sector whose data ready was posted (the CPU's read window).
    posted: Vec<u8>,
    /// GetlocL's header and subheader of the newest data sector.
    header: [u8; 8],
    have_header: bool,
    /// The data FIFO (BFRD loads it from the posted sector).
    data: Vec<u8>,
    data_pos: usize,
}

impl Default for Cdrom {
    fn default() -> Cdrom {
        Cdrom::new()
    }
}

fn bcd(v: u32) -> u8 {
    ((v / 10) << 4 | (v % 10)) as u8
}

fn from_bcd(v: u8) -> Option<u32> {
    let (hi, lo) = (v >> 4, v & 15);
    (hi < 10 && lo < 10).then_some(hi as u32 * 10 + lo as u32)
}

impl Cdrom {
    pub fn new() -> Cdrom {
        Cdrom {
            disc: None,
            trace: None,
            bank: 0,
            params: [0; 16],
            param_len: 0,
            result: [0; 16],
            result_len: 0,
            result_pos: 0,
            int_mask: 0,
            int_flags: 0,
            command: None,
            command_at: 0,
            pending: Vec::with_capacity(4),
            motor: true,
            shell_open: false,
            lid_open: false,
            activity: Activity::Idle,
            mode: 0,
            filter_file: 0,
            filter_channel: 0,
            audio: CdAudio::new(),
            setloc: 0,
            setloc_pending: false,
            pos: disc::LEAD_IN,
            sector_at: u64::MAX,
            played: 0,
            newest: vec![0; disc::SECTOR],
            newest_owed: false,
            owed_at: u64::MAX,
            posted: vec![0; disc::SECTOR],
            header: [0; 8],
            have_header: false,
            data: Vec::with_capacity(disc::SECTOR),
            data_pos: 0,
        }
    }

    /// The state the BIOS's _96_init() leaves (psx-spx "To init the CD": causes flushed,
    /// HCHPCTL 0, Init, Demute; all five causes enabled in HINTMSK).
    pub fn bios_init(&mut self) {
        self.int_mask = 0x1F;
        self.int_flags = 0;
        self.mode = 0x20;
        self.motor = true;
        self.audio.muted = false;
        self.activity = Activity::Idle;
        self.sector_at = u64::MAX;
    }

    fn sector_cycles(&self) -> u64 {
        if self.mode & 0x80 != 0 { SECTOR_1X / 2 } else { SECTOR_1X }
    }

    /// The status byte.
    fn stat(&self) -> u8 {
        let mut s = (self.motor as u8) << 1 | (self.shell_open as u8) << 4;
        s |= match self.activity {
            Activity::Idle => 0,
            Activity::Seeking(_) => 0x40,
            Activity::Reading => 0x20,
            Activity::Playing => 0x80,
        };
        s
    }

    // ---- scheduling ------------------------------------------------------------------------

    /// The next CPU cycle something happens.
    pub fn next_event(&self) -> u64 {
        let mut e = self.sector_at;
        if self.command.is_some() {
            e = e.min(self.command_at);
        }
        for p in &self.pending {
            e = e.min(p.at);
        }
        if self.newest_owed {
            e = e.min(self.owed_at);
        }
        e
    }

    /// Runs everything due by `now`.
    pub fn run(&mut self, now: u64, irq: &mut Irq) {
        // Bounded: each pass either does something due or stops.
        for _ in 0..64 {
            let free = self.int_flags & 7 == 0;
            if self.sector_at <= now {
                let at = self.sector_at;
                self.sector_event(at, irq);
                continue;
            }
            if let Some(cmd) = self.command
                && self.command_at <= now
            {
                if free {
                    self.command = None;
                    self.execute(cmd, now, irq);
                } else {
                    self.command_at = now + RETRY;
                }
                continue;
            }
            if let Some(i) = self.pending.iter().position(|p| p.at <= now) {
                if free {
                    let p = self.pending.remove(i);
                    self.post(p.cause, &p.bytes[..p.len], irq);
                } else {
                    self.pending[i].at = now + RETRY;
                }
                continue;
            }
            if self.newest_owed && self.owed_at <= now {
                if free {
                    self.deliver_newest(irq);
                } else {
                    self.owed_at = u64::MAX;
                }
                continue;
            }
            break;
        }
    }

    fn log(&mut self, line: String) {
        if let Some(t) = self.trace.as_mut() {
            t.push_str(&line);
            t.push('\n');
        }
    }

    /// Posts an interrupt cause with its response bytes.
    fn post(&mut self, cause: u8, bytes: &[u8], irq: &mut Irq) {
        if self.trace.is_some() {
            self.log(format!("[fig] cd: INT{cause} {bytes:02x?} (mask {:02x})", self.int_mask));
        }
        let before = self.int_flags & self.int_mask & 0x1F != 0;
        self.result = [0; 16];
        self.result[..bytes.len()].copy_from_slice(bytes);
        self.result_len = bytes.len();
        self.result_pos = 0;
        self.int_flags = (self.int_flags & !7) | cause;
        if !before && self.int_flags & self.int_mask & 0x1F != 0 {
            irq.raise(irq::CDROM);
        }
    }

    fn queue(&mut self, at: u64, cause: u8, bytes: &[u8]) {
        let mut p = Pending { at, cause, bytes: [0; 16], len: bytes.len() };
        p.bytes[..bytes.len()].copy_from_slice(bytes);
        self.pending.push(p);
    }

    fn error(&mut self, code: u8, irq: &mut Irq) {
        let s = self.stat() | 1;
        self.post(ERROR, &[s, code], irq);
    }

    // ---- the drive door ----------------------------------------------------------------------

    /// Opens the drive door and takes the disc out (psx-spx "Status code"): the error cause
    /// fires with 08h whatever was running, every stat bit but shell open and error clears, and
    /// shell open stays set until a Nop after the door has closed.
    pub fn open_lid(&mut self, irq: &mut Irq) -> Option<Disc> {
        self.lid_open = true;
        self.shell_open = true;
        self.motor = false;
        self.activity = Activity::Idle;
        self.pending.clear();
        self.error(0x08, irq);
        self.disc.take()
    }

    /// Closes the door with `disc` inside (or none); the motor spins up when there is one.
    pub fn close_lid(&mut self, disc: Option<Disc>) {
        self.lid_open = false;
        self.motor = disc.is_some();
        self.disc = disc;
    }

    pub fn lid_open(&self) -> bool {
        self.lid_open
    }

    // ---- sectors ---------------------------------------------------------------------------

    fn sector_event(&mut self, at: u64, irq: &mut Irq) {
        match self.activity {
            Activity::Seeking(after) => {
                self.pos = self.setloc;
                self.activity = match after {
                    After::Read => Activity::Reading,
                    After::Play => Activity::Playing,
                    After::Seek => Activity::Idle,
                };
                if after == After::Seek {
                    self.sector_at = u64::MAX;
                    let s = self.stat();
                    self.queue(at, COMPLETE, &[s]);
                } else {
                    self.played = 0;
                    self.sector_at = at + self.sector_cycles();
                }
            }
            Activity::Reading => {
                self.read_sector(irq);
                self.sector_at = at + self.sector_cycles();
            }
            Activity::Playing => {
                self.play_sector(irq);
                self.sector_at = if self.activity == Activity::Playing { at + self.sector_cycles() } else { u64::MAX };
            }
            Activity::Idle => self.sector_at = u64::MAX,
        }
    }

    fn read_sector(&mut self, irq: &mut Irq) {
        let lba = self.pos;
        self.pos += 1;
        let Some(d) = self.disc.as_mut() else { return };
        let mut raw = [0u8; disc::SECTOR];
        let kind = match d.read_raw(lba, &mut raw) {
            Ok(kind) => kind,
            Err(disc::DiscError::Io(_)) => {
                // An unreadable sector (an image file that fails to read, as a scratched disc):
                // the read stops and the error cause fires (psx-spx: INT5 is "Command error,
                // read error, ..."). psx-spx says "Unknown which responses are sent in case of
                // read errors?", so the bytes are its one documented second-response error:
                // stat with bit 2 (SeekError) and error byte 04h. Unverified (COMPAT).
                self.activity = Activity::Idle;
                self.sector_at = u64::MAX;
                let s = self.stat() | 0x04;
                self.post(ERROR, &[s, 0x04], irq);
                return;
            }
            Err(_) => return,
        };
        if kind == TrackKind::Audio {
            if self.mode & 1 == 0 {
                return;
            }
        } else {
            self.header.copy_from_slice(&raw[12..20]);
            self.have_header = true;
            // psx-spx "Data/ADPCM Sector Filtering/Delivery": XA audio (Mode2, submode audio +
            // real-time) goes to the ADPCM decoder when enabled (M6) instead of the CPU, and is
            // dropped from data delivery while the filter is on.
            let xa = raw[15] == 2 && raw[18] & 0x44 == 0x44;
            if xa {
                let matches = raw[16] == self.filter_file && raw[17] == self.filter_channel;
                if self.mode & 0x40 != 0 && (self.mode & 8 == 0 || matches) {
                    self.audio.xa(&raw);
                    return;
                }
                if self.mode & 8 != 0 {
                    return;
                }
            }
        }
        self.newest.copy_from_slice(&raw);
        self.newest_owed = true;
        if self.int_flags & 7 == 0 {
            self.deliver_newest(irq);
        } else {
            self.owed_at = u64::MAX;
        }
    }

    fn deliver_newest(&mut self, irq: &mut Irq) {
        self.newest_owed = false;
        std::mem::swap(&mut self.posted, &mut self.newest);
        let s = self.stat();
        self.post(DATA_READY, &[s], irq);
    }

    fn play_sector(&mut self, irq: &mut Irq) {
        let Some(d) = self.disc.as_mut() else { return };
        let lead_out = d.lead_out();
        let track = d.track_at(self.pos).map(|t| (t.number, t.start, t.end));
        if self.pos >= lead_out {
            self.activity = Activity::Idle;
            self.motor = false;
            let s = self.stat();
            self.post(END, &[s], irq);
            return;
        }
        if self.mode & 2 != 0
            && let Some((_, _, end)) = track
            && self.pos + 1 >= end
        {
            // AutoPause: end of track.
            self.pos += 1;
            self.activity = Activity::Idle;
            let s = self.stat();
            self.post(END, &[s], irq);
            return;
        }
        // psx-spx "Play": data sectors play as silence.
        let mut raw = [0u8; disc::SECTOR];
        let audio = matches!(d.read_raw(self.pos, &mut raw), Ok(TrackKind::Audio));
        self.audio.cdda(audio.then_some(&raw[..]));
        self.pos += 1;
        self.played += 1;
        if self.mode & 4 != 0 && self.played.is_multiple_of(10) && self.int_flags & 7 == 0 {
            let (num, start) = track.map_or((1, 0), |(n, s, _)| (n, s));
            let (am, asec, af) = disc::lba_to_msf(self.pos);
            let bytes = if (af / 16) % 2 == 0 {
                [self.stat(), bcd(num as u32), 1, bcd(am as u32), bcd(asec as u32), bcd(af as u32), 0, 0]
            } else {
                let (rm, rs, rf) = disc::lba_to_msf(self.pos.saturating_sub(start));
                [self.stat(), bcd(num as u32), 1, bcd(rm as u32), bcd(rs as u32) | 0x80, bcd(rf as u32), 0, 0]
            };
            self.post(DATA_READY, &bytes, irq);
        }
    }

    /// Seek time from the head to `target`: a fixed part plus a part growing with distance
    /// (psx-spx gives no figures: SEEK_BASE is fitted, the distance part is a guess).
    fn seek_cycles(&self, target: u32) -> u64 {
        let dist = (target as i64 - self.pos as i64).unsigned_abs();
        let spin = if self.motor { 0 } else { 33_868_800 / 2 };
        spin + SEEK_BASE + (dist * 60).min(33_868_800 / 3)
    }

    // ---- commands --------------------------------------------------------------------------

    fn execute(&mut self, cmd: u8, now: u64, irq: &mut Irq) {
        let n = self.param_len;
        let p = self.params;
        self.param_len = 0;
        let want = match cmd {
            0x02 => Some(3),
            0x0D => Some(2),
            0x0E | 0x12 | 0x14 => Some(1),
            0x03 | 0x19 | 0x1C => None,
            _ => Some(0),
        };
        if want.is_some_and(|w| w != n) || (cmd == 0x19 && n == 0) || (cmd == 0x03 && n > 1) {
            self.error(0x20, irq);
            return;
        }
        let no_disc = self.disc.is_none();
        let needs_disc = matches!(cmd, 0x02..=0x09 | 0x0B..=0x0D | 0x10..=0x16 | 0x1A | 0x1B | 0x1D);
        if no_disc && needs_disc {
            self.error(0x80, irq);
            return;
        }
        let s = self.stat();
        let sector = self.sector_cycles();
        match cmd {
            0x01 => {
                self.post(ACKNOWLEDGE, &[s], irq);
                // Nop resets the flag only once the door is shut (psx-spx "Nop").
                self.shell_open = self.lid_open;
            }
            0x02 => {
                let (Some(m), Some(sec), Some(f)) = (from_bcd(p[0]), from_bcd(p[1]), from_bcd(p[2])) else {
                    self.error(0x10, irq);
                    return;
                };
                if sec >= 60 || f >= 75 {
                    self.error(0x10, irq);
                    return;
                }
                self.setloc = disc::msf_to_lba(m as u8, sec as u8, f as u8);
                self.setloc_pending = true;
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x03 => {
                let track = if n == 1 { from_bcd(p[0]).unwrap_or(0) } else { 0 };
                let start = self.disc.as_ref().and_then(|d| d.tracks.iter().find(|t| t.number as u32 == track).map(|t| t.start));
                self.motor = true;
                if let Some(start) = start {
                    self.setloc = start;
                    self.start_seek(now, After::Play);
                } else if std::mem::take(&mut self.setloc_pending) {
                    self.start_seek(now, After::Play);
                } else {
                    self.activity = Activity::Playing;
                    self.played = 0;
                    self.sector_at = now + sector;
                }
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x04 | 0x05 => {
                if self.activity != Activity::Playing {
                    self.error(0x80, irq);
                    return;
                }
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x06 | 0x1B => {
                self.motor = true;
                self.post(ACKNOWLEDGE, &[s], irq);
                if std::mem::take(&mut self.setloc_pending) {
                    self.start_seek(now, After::Read);
                } else if self.activity != Activity::Reading {
                    // Resumes at the most recently received sector.
                    self.pos = self.pos.saturating_sub(1).max(disc::LEAD_IN);
                    self.activity = Activity::Reading;
                    self.sector_at = now + sector;
                }
            }
            0x07 => {
                if self.motor {
                    self.error(0x20, irq);
                    return;
                }
                self.motor = true;
                self.post(ACKNOWLEDGE, &[s], irq);
                let s = self.stat();
                self.queue(now + 33_868_800 / 2, COMPLETE, &[s]);
            }
            0x08 => {
                let idle = !self.motor;
                self.stop_activity();
                let s = self.stat();
                self.post(ACKNOWLEDGE, &[s], irq);
                self.motor = false;
                let s = self.stat();
                self.queue(now + if idle { STOP_IDLE } else { 0xD3_8ACA }, COMPLETE, &[s]);
            }
            0x09 => {
                let idle = self.activity == Activity::Idle;
                self.post(ACKNOWLEDGE, &[s], irq);
                self.stop_activity();
                let s = self.stat();
                self.queue(now + if idle { PAUSE_IDLE } else { sector * 5 }, COMPLETE, &[s]);
            }
            0x0A => {
                self.mode = 0x20;
                self.motor = true;
                self.stop_activity();
                self.pending.clear();
                let s = self.stat();
                self.post(ACKNOWLEDGE, &[s], irq);
                self.queue(now + INIT_DONE, COMPLETE, &[s]);
            }
            0x0B => {
                self.audio.muted = true;
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x0C => {
                self.audio.muted = false;
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x0D => {
                self.filter_file = p[0];
                self.filter_channel = p[1];
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x0E => {
                self.mode = p[0];
                self.post(ACKNOWLEDGE, &[s], irq);
            }
            0x0F => {
                let r = [s, self.mode, 0, self.filter_file, self.filter_channel];
                self.post(ACKNOWLEDGE, &r, irq);
            }
            0x10 => {
                if matches!(self.activity, Activity::Seeking(_) | Activity::Playing) || !self.have_header {
                    self.error(0x80, irq);
                    return;
                }
                let h = self.header;
                self.post(ACKNOWLEDGE, &h, irq);
            }
            0x11 => {
                let d = self.disc.as_ref().unwrap();
                let pos = self.pos;
                let (num, idx, rel) = match d.track_at(pos) {
                    Some(t) if pos >= t.start => (bcd(t.number as u32), 1, pos - t.start),
                    Some(t) => (bcd(t.number as u32), 0, t.start - pos),
                    None => (0xAA, 1, pos.saturating_sub(d.lead_out())),
                };
                let (rm, rs, rf) = disc::lba_to_msf(rel);
                let (am, asec, af) = disc::lba_to_msf(pos);
                let r = [num, idx, bcd(rm as u32), bcd(rs as u32), bcd(rf as u32), bcd(am as u32), bcd(asec as u32), bcd(af as u32)];
                self.post(ACKNOWLEDGE, &r, irq);
            }
            0x12 => {
                if p[0] == 0 {
                    self.error(0x10, irq);
                    return;
                }
                self.post(ACKNOWLEDGE, &[s], irq);
                if p[0] == 1 {
                    self.queue(now + sector * 4, COMPLETE, &[s]);
                } else {
                    self.queue(now + sector * 4, ERROR, &[0x06, 0x40]);
                }
            }
            0x13 => {
                let d = self.disc.as_ref().unwrap();
                let first = d.tracks.first().map_or(1, |t| t.number) as u32;
                let last = d.tracks.last().map_or(1, |t| t.number) as u32;
                self.post(ACKNOWLEDGE, &[s, bcd(first), bcd(last)], irq);
            }
            0x14 => {
                let d = self.disc.as_ref().unwrap();
                let Some(t) = from_bcd(p[0]) else {
                    self.error(0x10, irq);
                    return;
                };
                let lba = if t == 0 { Some(d.lead_out()) } else { d.tracks.iter().find(|x| x.number as u32 == t).map(|x| x.start) };
                let Some(lba) = lba else {
                    self.error(0x10, irq);
                    return;
                };
                let (m, sec, _) = disc::lba_to_msf(lba);
                self.post(ACKNOWLEDGE, &[s, bcd(m as u32), bcd(sec as u32)], irq);
            }
            0x15 | 0x16 => {
                self.motor = true;
                self.setloc_pending = false;
                self.post(ACKNOWLEDGE, &[s], irq);
                self.start_seek(now, After::Seek);
            }
            0x19 => match p[0] {
                0x20 if n == 1 => self.post(ACKNOWLEDGE, &VERSION, irq),
                0x21 if n == 1 => self.post(ACKNOWLEDGE, &[(self.lid_open as u8) << 1], irq),
                _ => self.error(0x10, irq),
            },
            0x1A => {
                self.post(ACKNOWLEDGE, &[s], irq);
                let (cause, bytes) = self.id();
                self.queue(now + GETID_DONE, cause, &bytes);
            }
            0x1C => {
                self.post(ACKNOWLEDGE, &[s], irq);
                let disc = self.disc.take();
                let (mask, flags, result) = (self.int_mask, self.int_flags, (self.result, self.result_len, self.result_pos));
                *self = Cdrom::new();
                self.disc = disc;
                self.int_mask = mask;
                self.int_flags = flags;
                (self.result, self.result_len, self.result_pos) = result;
            }
            0x1E => {
                self.post(ACKNOWLEDGE, &[s], irq);
                self.queue(now + 33_868_800 / 2, COMPLETE, &[s]);
            }
            _ => self.error(0x40, irq),
        }
    }

    fn start_seek(&mut self, now: u64, after: After) {
        let t = self.seek_cycles(self.setloc);
        self.activity = Activity::Seeking(after);
        self.newest_owed = false;
        self.sector_at = now + t;
    }

    fn stop_activity(&mut self) {
        self.activity = Activity::Idle;
        self.sector_at = u64::MAX;
        self.newest_owed = false;
    }

    /// GetID's second response: a licensed Mode2 disc reports "SCEx" with the region letter
    /// from the license text in sector 4 (LBA 154).
    fn id(&mut self) -> (u8, Vec<u8>) {
        let Some(d) = self.disc.as_mut() else { return (ERROR, vec![0x08, 0x40, 0, 0, 0, 0, 0, 0]) };
        if d.tracks.first().is_some_and(|t| t.kind == TrackKind::Audio) {
            return (ERROR, vec![0x0A, 0x90, 0, 0, 0, 0, 0, 0]);
        }
        // The licence text splits the word ("... Amer" + "  ica"), so match its line 2 whole.
        let region = d.licence_region();
        (COMPLETE, vec![0x02, 0x00, 0x20, 0x00, b'S', b'C', b'E', region])
    }

    // ---- registers -------------------------------------------------------------------------

    fn hsts(&self) -> u8 {
        let mut v = self.bank;
        v |= ((self.param_len == 0) as u8) << 3;
        v |= ((self.param_len < 16) as u8) << 4;
        v |= ((self.result_pos < self.result_len) as u8) << 5;
        v |= ((self.data_pos < self.data.len()) as u8) << 6;
        v |= (self.command.is_some() as u8) << 7;
        v
    }

    /// A byte read from 1F801800h + `reg`.
    pub fn read8(&mut self, reg: u32) -> u8 {
        match reg & 3 {
            0 => self.hsts(),
            1 => {
                let v = self.result[self.result_pos % 16];
                self.result_pos = (self.result_pos + 1) % 16;
                if self.result_pos == 0 {
                    // Past 16 bytes the FIFO restarts at the first response byte.
                    self.result_len = 0;
                }
                v
            }
            2 => self.read_data(),
            _ => {
                if self.bank & 1 == 0 {
                    self.int_mask | 0xE0
                } else {
                    self.int_flags | 0xE0
                }
            }
        }
    }

    /// The next byte of the data FIFO; past the end the padding byte repeats (psx-spx RDDATA).
    pub fn read_data(&mut self) -> u8 {
        if self.data.is_empty() {
            return 0;
        }
        if self.data_pos < self.data.len() {
            let v = self.data[self.data_pos];
            self.data_pos += 1;
            v
        } else {
            let pad = if self.data.len() == 0x924 { 0x924 - 4 } else { 0x800 - 8 };
            self.data[pad.min(self.data.len() - 1)]
        }
    }

    /// A word for DMA3: four FIFO bytes, little-endian.
    pub fn dma_word(&mut self) -> u32 {
        u32::from_le_bytes([self.read_data(), self.read_data(), self.read_data(), self.read_data()])
    }

    /// A byte write to 1F801800h + `reg`.
    pub fn write8(&mut self, reg: u32, v: u8, now: u64, irq: &mut Irq) {
        if self.trace.is_some() {
            self.log(format!("[fig] cd: write {reg}.{} = {v:02x} @{now}", self.bank));
        }
        match (reg & 3, self.bank) {
            (0, _) => self.bank = v & 3,
            (1, 0) => {
                self.command = Some(v);
                let delay = match v {
                    0x0A | 0x1E => ACK_INIT,
                    _ if !self.motor => ACK_STOPPED,
                    _ => ACK,
                };
                self.command_at = now + delay;
            }
            (2, 0) => {
                if self.param_len < 16 {
                    self.params[self.param_len] = v;
                    self.param_len += 1;
                }
            }
            (3, 0) => {
                if v & 0x80 != 0 {
                    if self.data_pos >= self.data.len() || self.data.is_empty() {
                        self.load_data();
                    }
                } else {
                    self.data.clear();
                    self.data_pos = 0;
                }
            }
            (2, 1) => {
                let before = self.int_flags & self.int_mask & 0x1F != 0;
                self.int_mask = v & 0x1F;
                if !before && self.int_flags & self.int_mask & 0x1F != 0 {
                    irq.raise(irq::CDROM);
                }
            }
            (3, 1) => {
                self.int_flags &= !(v & 0x1F);
                if v & 7 != 0 {
                    self.result_len = 0;
                    self.result_pos = 0;
                    // The HC05 sees the cleared cause on its next pass.
                    for p in &mut self.pending {
                        p.at = p.at.max(now + RETRY);
                    }
                    if self.command.is_some() {
                        self.command_at = self.command_at.max(now + RETRY);
                    }
                    if self.newest_owed {
                        self.owed_at = now + RETRY;
                    }
                }
                if v & 0x40 != 0 {
                    self.param_len = 0;
                }
                if v & 0x80 != 0 {
                    self.param_len = 0;
                    self.data.clear();
                    self.data_pos = 0;
                }
            }
            (2, 2) => self.audio.set_atv(0, v),
            (3, 2) => self.audio.set_atv(1, v),
            (1, 3) => self.audio.set_atv(2, v),
            (2, 3) => self.audio.set_atv(3, v),
            (3, 3) => self.audio.adpctl(v),
            _ => {} // WRDATA (the sound map, psx-spx: unused by games), CI
        }
    }

    /// BFRD: the posted sector's bytes into the data FIFO, 800h of user data or 924h (all but
    /// the sync bytes) by Setmode bit 5.
    fn load_data(&mut self) {
        self.data.clear();
        self.data_pos = 0;
        if self.mode & 0x20 != 0 {
            self.data.extend_from_slice(&self.posted[12..disc::SECTOR]);
        } else {
            let at = if self.posted[15] == 1 { 16 } else { 24 };
            self.data.extend_from_slice(&self.posted[at..at + disc::DATA]);
        }
    }

    /// Whether IRQ2's condition holds (for tests).
    pub fn irq_pending(&self) -> bool {
        self.int_flags & self.int_mask & 0x1F != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disc::testdisc;

    fn cd() -> (Cdrom, Irq) {
        let mut c = Cdrom::new();
        c.disc = Some(testdisc::build(&[("SYSTEM.CNF;1", b"BOOT = cdrom:\\A.EXE;1\r\n".to_vec())]));
        c.write8(0, 1, 0, &mut Irq::default());
        c.write8(2, 0x1F, 0, &mut Irq::default());
        c.write8(0, 0, 0, &mut Irq::default());
        (c, Irq::default())
    }

    /// Sends a command with parameters at `now` and runs until its acknowledge.
    fn send(c: &mut Cdrom, irq: &mut Irq, now: &mut u64, cmd: u8, params: &[u8]) -> (u8, Vec<u8>) {
        c.write8(0, 0, *now, irq);
        for &p in params {
            c.write8(2, p, *now, irq);
        }
        c.write8(1, cmd, *now, irq);
        assert_ne!(c.hsts() & 0x80, 0, "BUSYSTS while waiting");
        wait(c, irq, now)
    }

    /// Runs until a cause is posted; returns it and the response, then acknowledges.
    fn wait(c: &mut Cdrom, irq: &mut Irq, now: &mut u64) -> (u8, Vec<u8>) {
        for _ in 0..10_000 {
            *now = c.next_event().min(*now + 100_000);
            c.run(*now, irq);
            if c.int_flags & 7 != 0 {
                let cause = c.int_flags & 7;
                let mut r = Vec::new();
                while c.hsts() & 0x20 != 0 {
                    r.push(c.read8(1));
                }
                c.write8(0, 1, *now, irq);
                c.write8(3, 0x1F, *now, irq);
                c.write8(0, 0, *now, irq);
                return (cause, r);
            }
        }
        panic!("no response");
    }

    #[test]
    fn nop_getstat_and_errors() {
        let (mut c, mut irq) = cd();
        let mut now = 0;
        let (cause, r) = send(&mut c, &mut irq, &mut now, 0x01, &[]);
        assert_eq!((cause, r), (ACKNOWLEDGE, vec![0x02]));
        assert_ne!(irq.stat & 1 << irq::CDROM, 0, "IRQ2");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x02, &[0]).1, vec![0x03, 0x20], "wrong parameter count");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x02, &[0x00, 0x60, 0x00]).1, vec![0x03, 0x10], "bad BCD second");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x58 + 0x10, &[]).1, vec![0x03, 0x40], "invalid command");
    }

    #[test]
    fn the_door_latches_shell_open_until_a_nop_after_it_closes() {
        let (mut c, mut irq) = cd();
        let mut now = 0;
        let disc = c.open_lid(&mut irq).expect("the disc comes out");
        assert_eq!(wait(&mut c, &mut irq, &mut now), (ERROR, vec![0x11, 0x08]), "door-open error, stat cleared");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x01, &[]), (ACKNOWLEDGE, vec![0x10]));
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x01, &[]), (ACKNOWLEDGE, vec![0x10]), "still open");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x1A, &[]), (ERROR, vec![0x11, 0x80]), "GetID, door open");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x19, &[0x21]), (ACKNOWLEDGE, vec![0x02]), "door switch");
        c.close_lid(Some(disc));
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x19, &[0x21]), (ACKNOWLEDGE, vec![0x00]));
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x01, &[]), (ACKNOWLEDGE, vec![0x12]), "was open");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x01, &[]), (ACKNOWLEDGE, vec![0x02]), "reset by the Nop");
    }

    #[test]
    fn getid_tn_td_version() {
        let (mut c, mut irq) = cd();
        let mut now = 0;
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x1A, &[]).0, ACKNOWLEDGE);
        let (cause, r) = wait(&mut c, &mut irq, &mut now);
        assert_eq!(cause, COMPLETE);
        assert_eq!(&r[..4], &[0x02, 0x00, 0x20, 0x00]);
        assert_eq!(&r[4..7], b"SCE");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x13, &[]).1, vec![0x02, 0x01, 0x01]);
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x14, &[0x01]).1, vec![0x02, 0x00, 0x02], "track 1 at 00:02");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x19, &[0x20]).1, VERSION.to_vec());
    }

    #[test]
    fn setloc_readn_delivers_sectors_in_order() {
        let (mut c, mut irq) = cd();
        let mut now = 0;
        send(&mut c, &mut irq, &mut now, 0x0E, &[0x80]); // double speed, 800h sectors
        send(&mut c, &mut irq, &mut now, 0x02, &[0x00, 0x02, 0x16]); // 00:02:16 = LBA 166 (PVD)
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x06, &[]).0, ACKNOWLEDGE);
        for lba in 166..169u32 {
            let (cause, r) = wait(&mut c, &mut irq, &mut now);
            assert_eq!(cause, DATA_READY);
            assert_eq!(r, vec![0x22], "stat: motor + reading");
            c.write8(3, 0x80, now, &mut irq);
            let bytes: Vec<u8> = (0..0x800).map(|_| c.read_data()).collect();
            if lba == 166 {
                assert_eq!(&bytes[1..6], b"CD001", "the primary volume descriptor");
            }
            assert_eq!(c.read_data(), bytes[0x800 - 8], "padding repeats byte 7F8h");
            c.write8(3, 0x00, now, &mut irq);
            assert_eq!(c.header[..3], [0x00, 0x02, bcd(lba - 150)], "GetlocL header of the newest sector");
        }
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x09, &[]).1, vec![0x22]);
        let (cause, r) = wait(&mut c, &mut irq, &mut now);
        assert_eq!((cause, r), (COMPLETE, vec![0x02]), "paused: reading bit off");
    }

    /// An image whose reads fail, as a scratched disc.
    struct Unreadable;

    impl disc::SectorSource for Unreadable {
        fn read_at(&mut self, _: usize, _: u64, _: &mut [u8]) -> Result<(), disc::DiscError> {
            Err(disc::DiscError::Io("scratched".into()))
        }
    }

    #[test]
    fn an_unreadable_sector_is_a_read_error() {
        let (mut c, mut irq) = cd();
        let tracks = c.disc.take().unwrap().tracks;
        c.disc = Some(disc::Disc::new(tracks, Box::new(Unreadable)));
        let mut now = 0;
        send(&mut c, &mut irq, &mut now, 0x02, &[0x00, 0x02, 0x16]);
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x06, &[]).0, ACKNOWLEDGE);
        let (cause, r) = wait(&mut c, &mut irq, &mut now);
        assert_eq!(cause, ERROR, "INT5, not data ready");
        assert_eq!(r, vec![0x06, 0x04], "stat: motor + SeekError; error byte 04h");
        assert_eq!(send(&mut c, &mut irq, &mut now, 0x01, &[]).1, vec![0x02], "the read stopped");
    }
}
