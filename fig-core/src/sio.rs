//! SIO0 and what hangs off it (psx-spx "Serial Interfaces (SIO)", "Controllers and Memory
//! Cards"): the controller ports' registers at 1F801040h, a standard pad (digital, or analog
//! in analog mode) and a memory card in each port, the byte exchange with /ACK, and IRQ7.
//! SIO1 (the serial port) has nothing connected: its status reads idle.
//!
//! Each device answers one byte per exchanged byte and says whether it pulls /ACK (more data
//! wanted). A transaction starts when /CS is asserted (CR bit 1 with the port in bit 13) and the
//! first byte addresses the pad (01h) or the card (81h).

use crate::irq::{self, Irq};

/// psx-spx "Memory Card Read/Write Commands": IRQ7 about 1500 cycles after a byte is sent; the
/// Read command's 7th byte acknowledges about 31000 cycles later on Sony cards.
const ACK_DELAY: u64 = 1500;
const CARD_READ_DELAY: u64 = 31_000;
/// /ACK stays low ~100 cycles.
const ACK_LOW: u64 = 100;

pub const CARD_SIZE: usize = 128 * 1024;

/// A standard controller.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Pad {
    pub connected: bool,
    /// Held buttons, active-high, in the pad's bit order (SELECT = bit 0, L3, R3, START, UP,
    /// RIGHT, DOWN, LEFT, L2, R2, L1, R1, TRIANGLE, CIRCLE, CROSS, SQUARE = bit 15).
    pub buttons: u16,
    /// Analog mode (ID 73h, the sticks and L3/R3 reported); digital otherwise (ID 41h).
    pub analog: bool,
    /// Right X, right Y, left X, left Y (80h = centre).
    pub axes: [u8; 4],
}

impl Default for Pad {
    fn default() -> Pad {
        Pad { connected: true, buttons: 0, analog: false, axes: [0x80; 4] }
    }
}

impl Pad {
    /// The reply to byte `n` (after the address byte) of a read: ID, 5Ah, switches, axes.
    /// Returns the byte and whether more follow.
    fn reply(&self, n: usize, cmd: u8) -> (u8, bool) {
        let sw = if self.analog { !self.buttons } else { !self.buttons | 0x0006 };
        let mut bytes = [0u8; 8];
        let len = if self.analog { 8 } else { 4 };
        bytes[0] = if self.analog { 0x73 } else { 0x41 };
        bytes[1] = 0x5A;
        bytes[2] = sw as u8;
        bytes[3] = (sw >> 8) as u8;
        bytes[4..8].copy_from_slice(&self.axes);
        let _ = cmd;
        if n < len { (bytes[n], n + 1 < len) } else { (0xFF, false) }
    }
}

/// A Sony memory card: 128 KB, the FLAG byte, and the command in progress.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Card {
    pub inserted: bool,
    pub data: Vec<u8>,
    /// Set by any write (frontends save the image when they see it).
    pub dirty: bool,
    flag: u8,
    cmd: u8,
    sector: u16,
    checksum: u8,
    bad_checksum: bool,
}

impl Default for Card {
    fn default() -> Card {
        Card { inserted: true, data: formatted(), dirty: false, flag: 0x08, cmd: 0, sector: 0, checksum: 0, bad_checksum: false }
    }
}

/// A freshly formatted card (psx-spx "Memory Card Data Format"): the "MC" header, 15 free
/// directory frames, an empty broken-sector list, FFh-filled replacement and unused frames, and
/// the write-test frame.
pub fn formatted() -> Vec<u8> {
    let mut d = vec![0u8; CARD_SIZE];
    let frame = |d: &mut Vec<u8>, n: usize, f: &dyn Fn(&mut [u8])| {
        let s = &mut d[n * 128..n * 128 + 128];
        f(s);
        s[127] = s[..127].iter().fold(0, |a, b| a ^ b);
    };
    let header = |s: &mut [u8]| {
        s[0] = b'M';
        s[1] = b'C';
    };
    frame(&mut d, 0, &header);
    for n in 1..16 {
        frame(&mut d, n, &|s: &mut [u8]| {
            s[0] = 0xA0;
            s[8] = 0xFF;
            s[9] = 0xFF;
        });
    }
    for n in 16..36 {
        frame(&mut d, n, &|s: &mut [u8]| {
            s[..4].fill(0xFF);
            s[8] = 0xFF;
            s[9] = 0xFF;
        });
    }
    d[36 * 128..63 * 128].fill(0xFF);
    frame(&mut d, 63, &header);
    d
}

impl Card {
    /// A card with `data` as its contents (a frontend's saved image); short images are padded
    /// with FFh. The FLAG reads as a newly inserted card.
    pub fn with_data(data: &[u8]) -> Card {
        let mut d = data[..data.len().min(CARD_SIZE)].to_vec();
        d.resize(CARD_SIZE, 0xFF);
        Card { data: d, ..Card::default() }
    }

    /// FLAG bit 3: no write since the card was inserted (cleared by the first good write).
    pub fn changed(&self) -> bool {
        self.flag & 0x08 != 0
    }

    /// Reads to the game as a newly inserted card (FLAG bit 3), with no command in progress.
    pub fn mark_new(&mut self) {
        self.flag |= 0x08;
        self.cmd = 0;
    }

    /// One 128-byte sector, as the card's write command stores it (the kernel's card driver).
    pub fn write_sector(&mut self, sector: usize, src: &[u8]) {
        if sector < 0x400 {
            self.data[sector * 128..sector * 128 + 128].copy_from_slice(&src[..128]);
            self.dirty = true;
            self.flag &= !0x08;
        }
    }

    /// The reply to byte `n` (after the address byte), given the byte sent; and whether /ACK
    /// follows (more bytes wanted).
    fn exchange(&mut self, n: usize, v: u8) -> (u8, bool) {
        if n == 0 {
            self.cmd = v;
            return match v {
                b'R' | b'W' | b'S' => (self.flag, true),
                _ => (self.flag, false),
            };
        }
        match self.cmd {
            b'R' => match n {
                1 => (0x5A, true),
                2 => (0x5D, true),
                3 => {
                    self.sector = (v as u16) << 8;
                    (0x00, true)
                }
                4 => {
                    self.sector |= v as u16;
                    ((self.sector >> 8) as u8, true) // (pre): the MSB just sent
                }
                5 => (0x5C, true),
                6 => (0x5D, true),
                7 if self.sector > 0x3FF => (0xFF, true),
                8 if self.sector > 0x3FF => (0xFF, false),
                7 => (self.sector.to_be_bytes()[0], true),
                8 => {
                    self.checksum = (self.sector >> 8) as u8 ^ self.sector as u8;
                    (self.sector as u8, true)
                }
                9..=136 => {
                    let b = self.data[self.sector as usize * 128 + (n - 9)];
                    self.checksum ^= b;
                    (b, true)
                }
                137 => (self.checksum, true),
                138 => (0x47, false),
                _ => (0xFF, false),
            },
            b'W' => match n {
                1 => (0x5A, true),
                2 => (0x5D, true),
                3 => {
                    self.sector = (v as u16) << 8;
                    self.checksum = v;
                    (0x00, true)
                }
                4 => {
                    self.sector |= v as u16;
                    self.checksum ^= v;
                    ((self.sector >> 8) as u8, true)
                }
                5..=132 => {
                    if (self.sector as usize) < 0x400 {
                        self.data[self.sector as usize * 128 + (n - 5)] = v;
                    }
                    self.checksum ^= v;
                    (v, true) // (pre): the previous byte, approximately
                }
                133 => {
                    self.bad_checksum = v != self.checksum;
                    (v, true)
                }
                134 => (0x5C, true),
                135 => (0x5D, true),
                136 => {
                    let end = if self.sector > 0x3FF {
                        0xFF
                    } else if self.bad_checksum {
                        0x4E
                    } else {
                        0x47
                    };
                    if end == 0x47 {
                        self.dirty = true;
                        self.flag &= !0x08;
                    }
                    (end, false)
                }
                _ => (0xFF, false),
            },
            b'S' => {
                const R: [u8; 8] = [0x5A, 0x5D, 0x5C, 0x5D, 0x04, 0x00, 0x00, 0x80];
                match R.get(n - 1) {
                    Some(&b) => (b, n < R.len()),
                    None => (0xFF, false),
                }
            }
            _ => (0xFF, false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
enum Target {
    None,
    Pad,
    Card,
    /// Nothing answered the address byte: ignore the rest of the transaction.
    Nobody,
}

#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Sio0 {
    pub pads: [Pad; 2],
    pub cards: [Card; 2],
    mode: u16,
    ctrl: u16,
    baud: u16,
    rx: [u8; 8],
    rx_len: usize,
    last_rx: u8,
    /// The byte in flight: its reply and when the transfer ends; then /ACK and its time.
    tx_done_at: u64,
    tx_reply: u8,
    ack_at: u64,
    ack_end_at: u64,
    dsr: bool,
    irq_flag: bool,
    target: Target,
    /// Bytes exchanged with the target after the address byte.
    step: usize,
    pad_cmd: u8,
}

impl Default for Sio0 {
    fn default() -> Sio0 {
        Sio0::new()
    }
}

impl Sio0 {
    pub fn new() -> Sio0 {
        Sio0 {
            pads: [Pad::default(), Pad { connected: false, ..Pad::default() }],
            cards: [Card::default(), Card { inserted: false, ..Card::default() }],
            mode: 0,
            ctrl: 0,
            baud: 0x88,
            rx: [0; 8],
            rx_len: 0,
            last_rx: 0,
            tx_done_at: u64::MAX,
            tx_reply: 0xFF,
            ack_at: u64::MAX,
            ack_end_at: u64::MAX,
            dsr: false,
            irq_flag: false,
            target: Target::None,
            step: 0,
            pad_cmd: 0,
        }
    }

    fn port(&self) -> usize {
        ((self.ctrl >> 13) & 1) as usize
    }

    fn selected(&self) -> bool {
        self.ctrl & 2 != 0
    }

    pub fn next_event(&self) -> u64 {
        self.tx_done_at.min(self.ack_at).min(self.ack_end_at)
    }

    pub fn run(&mut self, now: u64, irq: &mut Irq) {
        if self.tx_done_at <= now {
            self.tx_done_at = u64::MAX;
            self.push_rx(self.tx_reply);
        }
        if self.ack_at <= now {
            self.ack_at = u64::MAX;
            self.dsr = true;
            self.ack_end_at = now + ACK_LOW;
            if self.ctrl & (1 << 12) != 0 && !self.irq_flag {
                self.irq_flag = true;
                irq.raise(irq::SIO0);
            }
        }
        if self.ack_end_at <= now {
            self.ack_end_at = u64::MAX;
            self.dsr = false;
        }
    }

    fn push_rx(&mut self, v: u8) {
        if self.rx_len < 8 {
            self.rx[self.rx_len] = v;
            self.rx_len += 1;
        } else {
            self.rx[7] = v;
        }
    }

    /// A byte written to DR: exchanged with the selected device.
    fn send(&mut self, v: u8, now: u64) {
        let (reply, ack) = if self.selected() { self.exchange(v) } else { (0xFF, false) };
        let bit = (self.baud as u64 * [1, 1, 16, 64][(self.mode & 3) as usize]).max(1) & !1;
        let bit = bit.max(2);
        self.tx_reply = reply;
        self.tx_done_at = now + 8 * bit;
        self.ack_at = if ack {
            let extra =
                if self.target == Target::Card && self.step == 6 && self.cards[self.port()].cmd == b'R' { CARD_READ_DELAY } else { 0 };
            now + ACK_DELAY + extra
        } else {
            u64::MAX
        };
    }

    fn exchange(&mut self, v: u8) -> (u8, bool) {
        let p = self.port();
        match self.target {
            Target::None => match v {
                0x01 if self.pads[p].connected => {
                    self.target = Target::Pad;
                    self.step = 0;
                    (0xFF, true)
                }
                0x81 if self.cards[p].inserted => {
                    self.target = Target::Card;
                    self.step = 0;
                    (0xFF, true)
                }
                _ => {
                    self.target = Target::Nobody;
                    (0xFF, false)
                }
            },
            Target::Pad => {
                if self.step == 0 {
                    self.pad_cmd = v;
                }
                let r = self.pads[p].reply(self.step, self.pad_cmd);
                self.step += 1;
                r
            }
            Target::Card => {
                let r = self.cards[p].exchange(self.step, v);
                self.step += 1;
                r
            }
            Target::Nobody => (0xFF, false),
        }
    }

    // ---- registers -------------------------------------------------------------------------

    /// A read at 1F801040h + `off` (0..0Fh).
    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x0..=0x3 => {
                if self.rx_len == 0 {
                    return self.last_rx as u32;
                }
                let v = self.rx[0];
                self.rx.copy_within(1.., 0);
                self.rx_len -= 1;
                self.last_rx = v;
                v as u32
            }
            0x4..=0x7 => {
                let busy = self.tx_done_at != u64::MAX;
                let mut s = 1u32; // TX ready for a new byte
                s |= ((self.rx_len > 0) as u32) << 1;
                s |= (!busy as u32) << 2;
                s |= (self.dsr as u32) << 7;
                s |= (self.irq_flag as u32) << 9;
                s
            }
            0x8..=0x9 => self.mode as u32,
            0xA..=0xB => self.ctrl as u32,
            0xE..=0xF => self.baud as u32,
            _ => 0,
        }
    }

    /// A write at 1F801040h + `off`.
    pub fn write(&mut self, off: u32, v: u32, now: u64) {
        match off {
            0x0..=0x3 => self.send(v as u8, now),
            // psx-spx: bits 6-7 (SIO1's stop bits) read 0 on SIO0, as do 9-15.
            0x8..=0x9 => self.mode = v as u16 & 0x13F,
            0xA..=0xB => {
                let v = v as u16;
                if v & 0x40 != 0 {
                    // INTRST: most registers to zero.
                    *self = Sio0 { pads: self.pads.clone(), cards: self.cards.clone(), ..Sio0::new() };
                    self.baud = 0;
                    return;
                }
                if v & 0x10 != 0 {
                    self.irq_flag = false;
                }
                let was = self.ctrl;
                self.ctrl = v & !0x50;
                // Deselecting (or switching ports) ends the transaction.
                if !self.selected() || (was ^ self.ctrl) & 0x2000 != 0 {
                    self.target = Target::None;
                    self.step = 0;
                }
            }
            0xE..=0xF => self.baud = v as u16,
            _ => {}
        }
    }

    // ---- the kernel's pad driver -----------------------------------------------------------

    /// One complete pad read on `port` as the BIOS's PadCardIrq stores it (psx-spx "Joypad
    /// Functions"): status (00h, or FFh when nothing answers), ID, then the data bytes.
    pub fn pad_buffer(&self, port: usize) -> [u8; 34] {
        let mut b = [0u8; 34];
        let pad = &self.pads[port];
        if !pad.connected {
            b[0] = 0xFF;
            return b;
        }
        let mut n = 0;
        loop {
            let (v, more) = pad.reply(n, 0x42);
            if n == 0 {
                b[1] = v;
            } else if n >= 2 && n - 2 < 32 {
                b[n] = v;
            }
            n += 1;
            if !more {
                break;
            }
        }
        b
    }
}

/// SIO1 status with nothing attached: transmitter ready and idle.
pub const SIO1_STAT: u32 = 0x5;

/// SIO1, the serial port, with nothing attached: register storage per psx-spx "Serial
/// Interfaces". MR keeps bits 0-7, CR bit 6 resets CR, and the internal register at
/// 1F80105Ch reads back as "X ROR 8, ANDed with 1F1Fh, ORed with C0C0h" (psx-spx; the 8080h
/// variant it mentions for some character lengths is not modelled).
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Sio1 {
    mode: u16,
    ctrl: u16,
    internal: u16,
    baud: u16,
}

impl Sio1 {
    /// A 32-bit view of the register word at 1F801050h + `off` (`off` = 0, 4, 8 or Ch).
    pub fn read(&self, off: u32) -> u32 {
        match off {
            0x4 => SIO1_STAT,
            0x8 => self.mode as u32 | (self.ctrl as u32) << 16,
            0xC => ((self.internal.rotate_right(8) & 0x1F1F) | 0xC0C0) as u32 | (self.baud as u32) << 16,
            _ => 0,
        }
    }

    /// A store at 1F801050h + `off` (16-bit registers take the low 16 bits of `v`).
    pub fn write(&mut self, off: u32, v: u32) {
        match off & !1 {
            0x8 => self.mode = v as u16 & 0xFF,
            0xA if v & 0x40 != 0 => self.ctrl = 0,
            0xA => self.ctrl = v as u16 & !0x50,
            0xC => self.internal = v as u16,
            0xE => self.baud = v as u16,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exchanges `bytes` with port 0's devices, returning the replies and whether each acked.
    fn transact(s: &mut Sio0, bytes: &[u8]) -> Vec<(u8, bool)> {
        let mut irq = Irq::default();
        let mut now = 0;
        s.write(0xA, 0x1003 | 0x10, now);
        let mut out = Vec::new();
        for &b in bytes {
            s.write(0, b as u32, now);
            let ack = s.ack_at != u64::MAX;
            now = s.next_event();
            s.run(now, &mut irq);
            if ack {
                now = s.next_event().min(s.ack_at);
                s.run(now, &mut irq);
            }
            out.push((s.read(0) as u8, ack));
            s.write(0xA, 0x1003 | 0x10, now);
            now += 200;
            s.run(now, &mut irq);
        }
        s.write(0xA, 0, now);
        out
    }

    #[test]
    fn digital_pad_read() {
        let mut s = Sio0::new();
        s.pads[0].buttons = 1 << 3 | 1 << 14; // START, CROSS
        let r = transact(&mut s, &[0x01, 0x42, 0, 0, 0]);
        let bytes: Vec<u8> = r.iter().map(|x| x.0).collect();
        assert_eq!(bytes, [0xFF, 0x41, 0x5A, 0xF7, 0xBF]);
        let acks: Vec<bool> = r.iter().map(|x| x.1).collect();
        assert_eq!(acks, [true, true, true, true, false], "no /ACK after the last byte");
        assert_eq!(s.pad_buffer(0)[..4], [0x00, 0x41, 0xF7, 0xBF]);
        assert_eq!(s.pad_buffer(1)[0], 0xFF, "port 2 empty");
    }

    #[test]
    fn card_write_then_read() {
        let mut s = Sio0::new();
        let data: Vec<u8> = (0..128).map(|i| i as u8 ^ 0x5A).collect();
        let chk = data.iter().fold(
            0x40, // MSB 00h ^ LSB 40h
            |a, b| a ^ b,
        );
        let mut w = vec![0x81, b'W', 0, 0, 0x00, 0x40];
        w.extend(&data);
        w.extend([chk, 0, 0, 0]);
        let r = transact(&mut s, &w);
        assert_eq!(r[1].0, 0x08, "FLAG: directory not read yet");
        assert_eq!(r.last().unwrap(), &(0x47, false), "good end byte, no /ACK");
        assert!(s.cards[0].dirty);
        let mut rd = vec![0x81, b'R', 0, 0, 0x00, 0x40];
        rd.extend([0u8; 4 + 128 + 2]);
        let r = transact(&mut s, &rd);
        assert_eq!(r[1].0, 0x00, "FLAG cleared by the write");
        let got: Vec<u8> = r[10..138].iter().map(|x| x.0).collect();
        assert_eq!(got, data);
        assert_eq!(r[138].0, chk);
        assert_eq!(r[139], (0x47, false));
    }

    #[test]
    fn formatted_card_checksums() {
        let d = formatted();
        assert_eq!(&d[..2], b"MC");
        assert_eq!(d[127], 0x0E, "psx-spx: header checksum usually 0Eh");
        assert_eq!(d[128], 0xA0, "free directory frame");
    }
}
