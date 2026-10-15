//! Everything on the CPU's bus: memories, I/O devices, DMA, the video timing that drives VBlank
//! and the timers' blank inputs, the scheduler, and the HLE kernel's state. Implements
//! [`cpu::Bus`].
//!
//! Access costs are approximations from psx-spx "Load Timing" (main RAM 7 cycles per load
//! including issue, I/O 5, BIOS ~27, scratchpad 1); M7 refines them (memory control delays,
//! write queue, load shadow).

use crate::bus::{BIOS_SIZE, Memory, RAM_SIZE, Region, region};
use crate::cdrom::Cdrom;
use crate::cpu::{Bus, BusError, Cpu, Size};
use crate::dma::{self, Dma};
use crate::gpu::Gpu;
use crate::irq::{self, Irq};
use crate::kernel::Kernel;
use crate::mdec::Mdec;
use crate::sio::{self, Sio0};
use crate::spu::Spu;
use crate::timers::Timers;
use crate::wq::WriteQueue;

/// Bus cycles a queued store to RAM takes to be written out, fitted to ps1-tests
/// dma/chain-looping's no-DMA loop (a volatile load and store of one word: 16,040 cycles on
/// hardware for 1000 passes of 7 instructions).
const RAM_WRITE_CYCLES: u32 = 8;
/// A queued store to an internal register (unmeasured: the cost of a read).
const IO_WRITE_CYCLES: u32 = 3;

/// The gap after a SyncMode 1 block (the CPU may use the bus), fitted to ps1-tests
/// dma/chopping (DMA2, 2048 words: 22,819 cycles in blocks of 1, 3,607 in blocks of 16 on
/// hardware).
const DMA_BLOCK_CYCLES: u64 = 10;
/// The bus time of a chopping window beyond its words (dma/chopping, SyncMode 0).
const DMA_WINDOW_CYCLES: u64 = 6;
/// The gap after a linked-list node (the CPU may use the bus), fitted to ps1-tests
/// dma/chain-looping (the CPU's work under a looping list).
const DMA_NODE_CYCLES: u64 = 6;

/// Video lines per NTSC frame, and CPU cycles per line in units of 1/2 cycle (2152.5).
pub const NTSC_LINES: u32 = 263;
pub const PAL_LINES: u32 = 314;
const NTSC_LINE_HALF: u64 = 4305;
const PAL_LINE_HALF: u64 = 4296; // PAL mode on an NTSC console: 2147.8 (psx-spx "Timings")

/// CPU cycles from one VBlank to the next, non-interlaced: 263 lines of 2152.5 (NTSC mode),
/// 314 of 2148 (PAL mode). `Psx::run_frame` stops on the instruction that crosses VBlank, so a
/// measured frame runs a few cycles over.
pub const fn frame_cycles(pal: bool) -> u64 {
    if pal { PAL_LINES as u64 * PAL_LINE_HALF / 2 } else { NTSC_LINES as u64 * NTSC_LINE_HALF / 2 }
}

#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct System {
    pub mem: Memory,
    pub irq: Irq,
    pub timers: Timers,
    pub dma: Dma,
    pub gpu: Gpu,
    /// The CD-ROM controller, with the inserted disc.
    pub cdrom: Cdrom,
    /// The controller ports: pads and memory cards.
    pub sio0: Sio0,
    pub mdec: Mdec,
    /// The serial port (nothing attached).
    pub sio1: sio::Sio1,
    pub spu: Spu,
    /// When a SyncMode 1 DMA4 transfer moves its next block (u64::MAX: none running).
    spu_dma_at: u64,
    /// When the MDEC's next macroblock finishes decoding while DMA1 waits for it (u64::MAX:
    /// none).
    mdec_out_at: u64,
    /// The transfer run a unit at a time, in time with the CPU (M7): GPU SyncMode 1 blocks and
    /// SyncMode 2 nodes, and SyncMode 0 with chopping. `dma_step_at` is its next unit (or the
    /// end of its last one, when `dma_finishing`).
    dma_run: Option<usize>,
    dma_step_at: u64,
    dma_finishing: bool,
    /// The gap after the current unit.
    dma_gap: u64,
    /// The bus is the DMA's until then: the CPU's RAM, BIOS and I/O accesses wait.
    dma_bus_until: u64,
    /// Words moved by the stepped transfer, for the DRAM refresh (a cycle per 16 words).
    dma_refresh: u32,
    /// The GPU is drawing until then (GPUSTAT bits 26 and 28 read 0; list DMA waits).
    gpu_busy_until: u64,
    /// Memory control (1F801000h-1F801020h) and RAM_SIZE (1F801060h).
    pub memctrl: [u32; 9],
    pub ram_size: u32,
    /// The CPU's write queue (timing only).
    pub wq: WriteQueue,
    /// CPU cycles since power-on.
    pub now: u64,
    next_event: u64,
    /// The next event other than a DMA unit (`compute_next_event`).
    other_event: u64,
    // Video timing.
    pub line: u32,
    line_start_half: u64,
    in_hblank: bool,
    pub in_vblank: bool,
    /// Set at the start of each VBlank (the frame boundary).
    pub frame_done: bool,
    pub kernel: Kernel,
    /// Everything the guest printed (kernel putchar / printf).
    pub tty: String,
}

impl Default for System {
    fn default() -> System {
        System::new()
    }
}

impl System {
    pub fn new() -> System {
        let mut s = System {
            mem: Memory { bios: crate::bios::image(), ..Default::default() },
            irq: Irq::default(),
            timers: Timers::new(),
            dma: Dma::default(),
            gpu: Gpu::default(),
            cdrom: Cdrom::new(),
            sio0: Sio0::new(),
            mdec: Mdec::new(),
            sio1: sio::Sio1::default(),
            spu: Spu::new(),
            spu_dma_at: u64::MAX,
            mdec_out_at: u64::MAX,
            dma_run: None,
            dma_step_at: u64::MAX,
            dma_finishing: false,
            dma_gap: 0,
            dma_bus_until: 0,
            dma_refresh: 0,
            gpu_busy_until: 0,
            memctrl: [0x1F00_0000, 0x1F80_2000, 0x0013_243F, 0x0000_3022, 0x0013_243F, 0x2009_31E1, 0x0002_0843, 0x0007_0777, 0x0003_1125],
            ram_size: 0x0000_0B88,
            wq: WriteQueue::default(),
            now: 0,
            next_event: 0,
            other_event: 0,
            line: 0,
            line_start_half: 0,
            in_hblank: false,
            in_vblank: false,
            frame_done: false,
            kernel: Kernel::default(),
            tty: String::new(),
        };
        s.next_event = s.compute_next_event();
        s
    }

    // ---- video timing and the scheduler ----------------------------------------------------

    fn lines_per_frame(&self) -> u32 {
        if self.gpu.pal() { PAL_LINES } else { NTSC_LINES }
    }

    fn line_half(&self) -> u64 {
        if self.gpu.pal() { PAL_LINE_HALF } else { NTSC_LINE_HALF }
    }

    /// The CPU cycle the current line ends.
    fn line_end(&self) -> u64 {
        (self.line_start_half + self.line_half()).div_ceil(2)
    }

    /// Hblank starts at the display range's right edge (X2, video clocks x 7/11).
    fn hblank_start(&self) -> u64 {
        let x2 = (self.gpu.range_x2 as u64).min(3412) * 7 / 11;
        self.line_start_half.div_ceil(2) + x2.max(1)
    }

    /// The next event, and (into `other_event`) the next one that is not a DMA unit.
    fn compute_next_event(&mut self) -> u64 {
        self.other_event = self.compute_other_event();
        self.other_event.min(self.dma_step_at)
    }

    fn compute_other_event(&self) -> u64 {
        let mut e = self.line_end();
        if !self.in_hblank {
            e = e.min(self.hblank_start());
        }
        e.min(self.timers.next_event())
            .min(self.cdrom.next_event())
            .min(self.sio0.next_event())
            .min(self.spu.next_event())
            .min(self.spu_dma_at)
            .min(self.mdec_out_at)
    }

    fn run_events(&mut self) {
        // Only a DMA unit due (the common case under a list or block transfer): run it and
        // skip the rest.
        if self.now < self.other_event {
            while self.now >= self.dma_step_at {
                self.dma_step();
            }
            self.next_event = if self.dma_run.is_some() { self.other_event.min(self.dma_step_at) } else { self.compute_next_event() };
            return;
        }
        loop {
            let now = self.now;
            if !self.in_hblank && now >= self.hblank_start() {
                self.in_hblank = true;
                self.timers.hblank(self.hblank_start(), true, &mut self.irq);
            }
            if now >= self.line_end() {
                let at = self.line_end();
                self.line_start_half += self.line_half();
                self.in_hblank = false;
                self.timers.hblank(at, false, &mut self.irq);
                self.line = (self.line + 1) % self.lines_per_frame();
                self.new_line(at);
                continue;
            }
            break;
        }
        self.timers.catch_up(self.now, &mut self.irq);
        if self.now >= self.cdrom.next_event() {
            self.cdrom.run(self.now, &mut self.irq);
        }
        if self.now >= self.sio0.next_event() {
            self.sio0.run(self.now, &mut self.irq);
        }
        if self.now >= self.spu.next_event() {
            self.sync_spu();
        }
        if self.now >= self.spu_dma_at {
            self.spu_dma_block();
        }
        if self.now >= self.mdec_out_at {
            self.mdec_out_at = u64::MAX;
            self.try_dma(dma::MDEC_OUT);
        }
        while self.now >= self.dma_step_at {
            self.dma_step();
        }
        self.next_event = self.compute_next_event();
    }

    fn new_line(&mut self, at: u64) {
        let y1 = self.gpu.range_y1 as u32;
        let y2 = (self.gpu.range_y2 as u32).min(self.lines_per_frame() - 1);
        // GPUSTAT.31: alternates per line in 240-line modes, per frame in 480i; 0 in VBlank.
        if self.line == y2 && !self.in_vblank {
            self.in_vblank = true;
            self.irq.raise(irq::VBLANK);
            self.timers.vblank(at, true, &mut self.irq);
            self.frame_done = true;
            self.gpu.field = !self.gpu.field;
        } else if self.line == y1 && self.in_vblank {
            self.in_vblank = false;
            self.timers.vblank(at, false, &mut self.irq);
        }
        self.gpu.odd_line = if self.in_vblank {
            false
        } else if self.gpu.interlaced_480() {
            self.gpu.field
        } else {
            self.line & 1 != 0
        };
        self.timers.dot_div = self.gpu.dot_div();
    }

    /// The cycles a CPU read from a bus device takes beyond the load's own cycle, from its
    /// Delay/Size register (`memctrl[dev]`: 2 DEV0 expansion 1, 3 DEV1 expansion 3, 4 DEV2 BIOS,
    /// 5 DEV4 SPU, 6 DEV5 CD-ROM, 7 DEV8 expansion 2) and COM_DELAY (psx-spx "Memory Control").
    /// An access is `units` strobes of Read Delay + 1 cycles under one /CS (a 32-bit read of an
    /// 8-bit device is four). Between units: COM0 + 1 with the recovery period, else 1, plus
    /// COM2 with the floating period. A load costs 3 + units * strobe + gaps in all, fitted to
    /// ps1-tests cpu/access-time on hardware under the BIOS's values: BIOS 7/13/25 (hardware
    /// 7.6/12.94/24.94), expansion 2 11/26/56 (10.99/25.99/55.98), SPU 18/18/39
    /// (17.99/17.99/38.94), CD-ROM 8/14/26 (8.0/14.0/25.93). Writes go through the write queue
    /// and are not timed here.
    pub fn dev_read_cycles(&self, dev: usize, size: Size) -> u32 {
        let d = self.memctrl[dev];
        let com = self.memctrl[8];
        let width = if d & (1 << 12) != 0 { 2 } else { 1 };
        let units = (size as u32).div_ceil(width);
        let strobe = (d >> 4 & 0xF) + 1;
        let mut gap = if d & (1 << 8) != 0 { (com & 0xF) + 1 } else { 1 };
        if d & (1 << 10) != 0 {
            gap += com >> 8 & 0xF;
        }
        2 + units * strobe + (units - 1) * gap
    }

    /// The bus time a queued store to a device takes: like a read, with the Write Delay, and the
    /// hold period (COM1) instead of the floating one between units. Unmeasured.
    pub fn dev_write_cycles(&self, dev: usize, size: Size) -> u32 {
        let d = self.memctrl[dev];
        let com = self.memctrl[8];
        let width = if d & (1 << 12) != 0 { 2 } else { 1 };
        let units = (size as u32).div_ceil(width);
        let strobe = (d & 0xF) + 1;
        let mut gap = if d & (1 << 8) != 0 { (com & 0xF) + 1 } else { 1 };
        if d & (1 << 9) != 0 {
            gap += com >> 4 & 0xF;
        }
        2 + units * strobe + (units - 1) * gap
    }

    /// Waits (runs time on) until cycle `t`.
    #[inline]
    fn wait_until(&mut self, t: u64) {
        if t > self.now {
            self.advance((t - self.now) as u32);
        }
    }

    /// Before a CPU access to the bus (RAM, BIOS, I/O) of `cycles`: wait for the DMA.
    #[inline]
    fn cpu_bus(&mut self, cycles: u32) {
        // The DMA holds the bus for each unit, then leaves a gap (between blocks, between list
        // nodes, a chopping CPU window). An access waits for a gap it fits in. Between blocks
        // and nodes, one longer than the gap goes at the gap and the next unit waits for it
        // (a looping list never ends, so the CPU must get through); a chopping transfer ends,
        // and its windows keep their time (dma/chopping with 1-cycle CPU windows).
        loop {
            if self.dma_bus_until > self.now {
                self.wait_until(self.dma_bus_until);
                continue;
            }
            if self.dma_run.is_some() && self.dma_step_at > self.now && self.now + cycles as u64 > self.dma_step_at {
                let chopping = self.dma_run.is_some_and(|n| self.dma.ch[n].sync_mode() == 0);
                if chopping || cycles as u64 <= self.dma_gap {
                    self.wait_until(self.dma_step_at);
                    continue;
                }
                self.dma_step_at = self.now + cycles as u64;
                self.reschedule();
            }
            break;
        }
    }

    /// A CPU access to the bus taking `cycles` beyond its instruction's own.
    #[inline]
    fn bus_access(&mut self, cycles: u32) {
        self.cpu_bus(cycles + 1);
        self.advance(cycles);
    }

    /// Before a read from the bus: KSEG1 waits for the write queue to empty, anything else for
    /// a queued store to the same word.
    #[inline]
    fn wq_before_read(&mut self, addr: u32) {
        let t = if addr >> 29 == 5 { self.wq.flushed_at(self.now) } else { self.wq.read_at(self.now, addr & 0x1FFF_FFFC) };
        self.wait_until(t);
    }

    /// A store to the bus goes into the write queue (KSEG1 waits for it to empty first).
    #[inline]
    fn wq_store(&mut self, addr: u32, cycles: u32) {
        if addr >> 29 == 5 {
            let t = self.wq.flushed_at(self.now);
            self.wait_until(t);
        }
        let t = self.wq.push(self.now, addr & 0x1FFF_FFFC, cycles);
        self.wait_until(t);
    }

    /// Advances time; runs any events that came due.
    #[inline]
    pub fn advance(&mut self, cycles: u32) {
        self.now += cycles as u64;
        if self.now >= self.next_event {
            self.run_events();
        }
    }

    /// Advances a long stretch (a synchronous kernel transfer), running events in order.
    pub fn advance_bulk(&mut self, mut cycles: u64) {
        while cycles > 0 {
            let step = cycles.min(1 << 16);
            self.advance(step as u32);
            cycles -= step;
        }
    }

    /// Catches the SPU up to the CPU (before its registers are touched, and on its schedule).
    pub fn sync_spu(&mut self) {
        self.spu.run(self.now, &mut self.cdrom.audio, &mut self.irq);
    }

    /// Recomputes the next event after a register write that may move it.
    fn reschedule(&mut self) {
        self.next_event = self.compute_next_event();
    }

    // ---- I/O -------------------------------------------------------------------------------

    /// A 32-bit view of the I/O register word at `phys & !3`.
    fn io_read(&mut self, phys: u32) -> u32 {
        let off = phys - 0x1F80_1000;
        match off {
            0x000..=0x023 => self.memctrl[(off / 4) as usize],
            0x040..=0x043 => self.sio0.read(0),
            0x044..=0x047 => self.sio0.read(4),
            0x048..=0x04B => self.sio0.read(8) | self.sio0.read(0xA) << 16,
            0x04C..=0x04F => self.sio0.read(0xE) << 16,
            0x050..=0x05F => self.sio1.read(off & 0xC),
            0x060..=0x063 => self.ram_size,
            0x070..=0x073 => self.irq.stat,
            0x074..=0x077 => self.irq.mask,
            0x080..=0x0FF => self.dma.read(off - 0x80),
            0x100..=0x12F => {
                let v = self.timers.read(self.now, &mut self.irq, off - 0x100);
                self.reschedule();
                v
            }
            // A word read at 1F801800h repeats HSTS four times (psx-spx "Misc").
            0x800..=0x803 => u32::from_ne_bytes([self.cdrom.read8(0); 4]),
            0x810..=0x813 => self.gpu.read(),
            0x814..=0x817 => self.gpu_status(),
            0x820..=0x823 => {
                let v = self.mdec.at(self.now).read();
                self.try_dma(dma::MDEC_IN);
                v
            }
            0x824..=0x827 => self.mdec.at(self.now).status(),
            0xC00..=0xFFF => {
                self.sync_spu();
                let o = off - 0xC00;
                self.spu.read16(o) as u32 | (self.spu.read16(o + 2) as u32) << 16
            }
            _ => 0,
        }
    }

    /// The byte units of a CD-ROM access at `p` (see `read`): reads when `write` is None.
    fn cd_units(&mut self, p: u32, size: Size, write: Option<u32>) -> u32 {
        let step = self.memctrl[6] & (1 << 13) != 0;
        let mut v = 0;
        for k in 0..size as u32 {
            let reg = if step { (p + k) & 3 } else { p & 3 };
            match write {
                Some(w) => self.cdrom.write8(reg, (w >> (8 * k)) as u8, self.now, &mut self.irq),
                None => v |= (self.cdrom.read8(reg) as u32) << (8 * k),
            }
        }
        v
    }

    fn io_write(&mut self, phys: u32, v: u32, size: Size) {
        let off = phys - 0x1F80_1000;
        // Sub-word stores reach the register with their lane's bits.
        let lane = (phys & 3) * 8;
        let word = v << lane;
        match off & !3 {
            o @ 0x000..=0x020 => self.memctrl[(o / 4) as usize] = word,
            0x040..=0x04C => {
                self.sio0.write(phys - 0x1F80_1040, v, self.now);
                self.reschedule();
            }
            o @ 0x050..=0x05C => {
                // psx-spx "I/O Write Datasize": SIO registers take 16 bits; a word store
                // writes only the low half (CROP).
                self.sio1.write(o - 0x50 + (phys & 2), v);
            }
            0x060 => self.ram_size = word,
            0x070 => self.irq.ack(word),
            0x074 => self.irq.set_mask(word),
            o @ 0x080..=0x0FC => {
                let (start, edge) = self.dma.write(o - 0x80, if size == Size::Word { v } else { word });
                if edge {
                    self.irq.raise(irq::DMA);
                }
                if let Some(n) = start {
                    self.try_dma(n);
                }
            }
            o @ 0x100..=0x12C => {
                self.timers.write(self.now, &mut self.irq, o - 0x100 + (phys & 3), v);
                self.reschedule();
            }
            0x800 => {
                self.cdrom.write8(phys & 3, v as u8, self.now, &mut self.irq);
                self.reschedule();
            }
            0x810 => {
                self.gpu.gp0(v);
                self.gpu_settle(self.now);
            }
            0x820 => {
                self.mdec.at(self.now).write(word);
                self.try_dma(dma::MDEC_IN);
                self.try_dma(dma::MDEC_OUT);
            }
            0x824 => {
                self.mdec.at(self.now).control(word);
                self.try_dma(dma::MDEC_IN);
                self.try_dma(dma::MDEC_OUT);
            }
            0x814 => {
                self.gpu.gp1(v);
                self.reschedule();
                // GP1(04h) can raise the GPU's DREQ under a waiting SyncMode 0 transfer.
                self.try_dma(dma::GPU);
            }
            0xC00..=0xFFC => {
                // psx-spx "SPU Bus-Width": a word is two halfwords; a byte at an even address
                // writes as a halfword, at an odd one it is ignored.
                self.sync_spu();
                let o = off - 0xC00;
                match size {
                    Size::Word => {
                        self.spu.write16(o, v as u16, &mut self.irq);
                        self.spu.write16(o + 2, (v >> 16) as u16, &mut self.irq);
                    }
                    Size::Byte if phys & 1 != 0 => {}
                    _ => self.spu.write16(o, v as u16, &mut self.irq),
                }
                self.try_dma(dma::SPU);
            }
            _ => {}
        }
    }

    // ---- DMA -------------------------------------------------------------------------------

    /// Starts channel `n` if it is enabled, busy and allowed to go (immediate transfers).
    fn try_dma(&mut self, n: usize) {
        if matches!(n, dma::MDEC_IN | dma::MDEC_OUT) {
            self.mdec.at(self.now);
            self.start_dma(n);
            self.wait_mdec_out();
        } else {
            self.start_dma(n);
        }
    }

    /// A DMA1 transfer paused for output the MDEC is still decoding goes on when the next
    /// macroblock is done (psx-spx "MDEC I/O Ports": DREQ1 is "set when a block is available").
    fn wait_mdec_out(&mut self) {
        let c = self.dma.ch[dma::MDEC_OUT];
        let waiting = c.busy() && self.dma.enabled(dma::MDEC_OUT) && c.sync_mode() == 1;
        let at = if waiting { self.mdec.at(self.now).next_dreq1() } else { None };
        let at = at.unwrap_or(u64::MAX);
        if at != self.mdec_out_at {
            self.mdec_out_at = at;
            self.reschedule();
        }
    }

    fn start_dma(&mut self, n: usize) {
        let c = self.dma.ch[n];
        if !c.busy() || !self.dma.enabled(n) {
            return;
        }
        // SyncMode 0 starts on bit 28 (forced) or else on the device's DREQ (psx-spx "DMA
        // Channels"). OTC and the CD-ROM never assert DREQ; the GPU's is GPUSTAT bit 25, the
        // MDEC's its data requests, the SPU's a DMA transfer mode in ATTR. PIO has none.
        if c.sync_mode() == 0 && c.chcr & (1 << 28) == 0 && !self.dreq(n) {
            return;
        }
        if n == dma::SPU {
            self.sync_spu();
            if c.sync_mode() == 1 {
                // The SPU takes a word per 64 cycles (psx-spx "SPU Internal State Machine": one
                // spare RAM slot per voice, 24 halfwords per sample), and the CPU runs between
                // the blocks (spu/memory-transfer).
                if self.spu_dma_at == u64::MAX {
                    self.spu_dma_at = self.now + Self::spu_block_cycles(c.bcr);
                    self.reschedule();
                }
                return;
            }
        }
        let chopped = c.sync_mode() == 0 && c.chcr & (1 << 8) != 0;
        if chopped || (n == dma::GPU && matches!(c.sync_mode(), 1 | 2)) {
            if self.dma_run.is_none() {
                self.dma_run = Some(n);
                self.dma_finishing = false;
                self.dma_refresh = 0;
                self.dma_step_at = self.now.max(self.dma_bus_until);
                self.reschedule();
            }
            return;
        }
        let words = match c.sync_mode() {
            0 => self.dma_block(n),
            // The MDEC's channels move a block per data request (psx-spx "DMA Channels",
            // "MDEC I/O Ports"): a transfer pauses, still busy, when the request drops, and goes
            // on when the device raises it again (System::try_dma from the MDEC's ports).
            1 if matches!(n, dma::MDEC_IN | dma::MDEC_OUT) => self.dma_requested_blocks(n),
            1 => self.dma_block(n),
            2 => self.dma_list(n),
            _ => 0,
        };
        if words == 0 && self.dma.ch[n].busy() && c.sync_mode() == 1 {
            return;
        }
        // The CPU is held for the transfer (~1.0625 cycles per word for RAM-speed channels).
        let per_word = match n {
            dma::CDROM => 40,
            dma::SPU => 4,
            dma::PIO => 20,
            _ => 1,
        };
        self.gpu_settle(self.now);
        self.advance((words * per_word + words / 16).max(1));
        if c.sync_mode() == 1 && self.dma.ch[n].bcr >> 16 != 0 {
            return; // paused on the device's request, blocks still to go
        }
        if self.dma.complete(n) {
            self.irq.raise(irq::DMA);
        }
    }

    /// One unit of the stepped transfer (`dma_run`), at `dma_step_at`: a SyncMode 1 block, a
    /// list node, or a chopping window. The CPU runs between units; a unit waits for a CPU bus
    /// access in progress.
    fn dma_step(&mut self) {
        let Some(n) = self.dma_run else {
            self.dma_step_at = u64::MAX;
            return;
        };
        let c = self.dma.ch[n];
        // A unit starts on time: the CPU's accesses fit into the gaps between units (cpu_bus).
        // A list node waits for the GPU to finish drawing the one before it, leaving the bus to
        // the CPU meanwhile (the gap runs until then).
        let t = self.dma_step_at;
        if n == dma::GPU && c.sync_mode() == 2 && self.gpu_busy_until > t && c.busy() && !self.dma_finishing {
            self.dma_gap += self.gpu_busy_until - t;
            self.dma_step_at = self.gpu_busy_until;
            return;
        }
        self.dma_step_at = u64::MAX;
        if !c.busy() || !self.dma.enabled(n) {
            self.dma_run = None; // stopped by the CPU (CHCR or DPCR)
            return;
        }
        if self.dma_finishing {
            self.dma_run = None;
            if self.dma.complete(n) {
                self.irq.raise(irq::DMA);
            }
            return;
        }
        let count = |v: u32| if v == 0 { 0x1_0000 } else { v };
        let (bus, gap, last) = match c.sync_mode() {
            1 => {
                let (bs, ba) = (count(c.bcr & 0xFFFF), count(c.bcr >> 16));
                self.dma_words(n, bs);
                self.dma.ch[n].bcr = ((ba - 1) & 0xFFFF) << 16 | (c.bcr & 0xFFFF);
                // Two refresh cycles per 16 words here (fitted: blocks of 16 to 128 words).
                // Reading VRAM takes 1.5 cycles a word (fitted to gpu/bandwidth's vramToCpu;
                // writes take 1).
                let words = if n == dma::GPU && !c.to_device() { (bs as u64 * 3).div_ceil(2) } else { bs as u64 };
                (words + 2 * self.refresh(bs), DMA_BLOCK_CYCLES, ba == 1)
            }
            2 => {
                let addr = c.madr & 0x1F_FFFC;
                let header = self.ram_word(addr);
                let words = header >> 24;
                if c.to_device() {
                    for i in 0..words {
                        let w = self.ram_word(addr.wrapping_add(4 * (i + 1)));
                        self.gpu.gp0(w);
                    }
                }
                let next = header & 0xFF_FFFF;
                self.dma.ch[n].madr = next;
                (1 + words as u64 + self.refresh(1 + words), DMA_NODE_CYCLES, next & 0x80_0000 != 0)
            }
            _ => {
                let left = count(c.bcr & 0xFFFF);
                let window = 1u32 << (c.chcr >> 16 & 7);
                let k = window.min(left);
                self.dma_words(n, k);
                self.dma.ch[n].bcr = (c.bcr & 0xFFFF_0000) | ((left - k) & 0xFFFF);
                // The CPU window (1 << N cycles) runs at most 32 cycles per word of the DMA
                // window: fitted to dma/chopping (DMA window 1 with CPU windows 32, 64 and 128
                // all take 39-40 cycles a word on hardware).
                let cpu = (1u64 << (c.chcr >> 20 & 7)).min(32 * window as u64);
                (k as u64 * Self::word_cycles(n) + DMA_WINDOW_CYCLES + self.refresh(k), cpu, k == left)
            }
        };
        self.dma_bus_until = t + bus;
        self.gpu_settle(t);
        self.dma_finishing = last;
        self.dma_gap = if last { 0 } else { gap };
        self.dma_step_at = self.dma_bus_until + self.dma_gap;
    }

    /// Turns the GPU's drawing since the last call into busy time from cycle `t`.
    fn gpu_settle(&mut self, t: u64) {
        if self.gpu.draw_cost >= 1000 {
            let c = self.gpu.draw_cost / 1000;
            self.gpu.draw_cost %= 1000;
            self.gpu_busy_until = self.gpu_busy_until.max(t) + c;
        }
    }

    /// GPUSTAT: while the GPU draws, not ready for a command (bit 26) nor a DMA block (bit 28,
    /// and DMA direction 2's request, bit 25).
    fn gpu_status(&self) -> u32 {
        let mut s = self.gpu.status();
        if self.now < self.gpu_busy_until {
            s &= !(1 << 26 | 1 << 28);
            if s >> 29 & 3 == 2 {
                s &= !(1 << 25);
            }
        }
        s
    }

    /// The DRAM refresh cycles `words` more words of the stepped transfer cost.
    fn refresh(&mut self, words: u32) -> u64 {
        self.dma_refresh += words;
        let r = self.dma_refresh / 16;
        self.dma_refresh %= 16;
        r as u64
    }

    /// Cycles a word of channel `n` takes on the bus (psx-spx "DMA Transfer Rates").
    fn word_cycles(n: usize) -> u64 {
        match n {
            dma::CDROM => 40,
            dma::SPU => 4,
            dma::PIO => 20,
            _ => 1,
        }
    }

    /// Moves `k` words of channel `n` at MADR, and steps MADR.
    fn dma_words(&mut self, n: usize, k: u32) {
        let c = self.dma.ch[n];
        let mut addr = c.madr;
        for _ in 0..k {
            if c.to_device() {
                let w = self.ram_word(addr);
                match n {
                    dma::GPU => self.gpu.gp0(w),
                    dma::SPU => self.spu.dma_write(w, &mut self.irq),
                    dma::MDEC_IN => self.mdec.at(self.now).write(w),
                    _ => {}
                }
            } else {
                let w = match n {
                    dma::GPU => self.gpu.read(),
                    dma::CDROM => self.cdrom.dma_word(),
                    dma::SPU => self.spu.dma_read(&mut self.irq),
                    dma::MDEC_OUT => self.mdec.at(self.now).read_dma(),
                    _ => 0,
                };
                self.set_ram_word(addr, w);
            }
            addr = addr.wrapping_add(c.step()) & 0xFF_FFFF;
        }
        self.dma.ch[n].madr = addr;
    }

    fn spu_block_cycles(bcr: u32) -> u64 {
        let bs = match bcr & 0xFFFF {
            0 => 0x1_0000,
            w => w,
        };
        bs as u64 * 64
    }

    /// One block of a SyncMode 1 DMA4 transfer, when its time comes.
    fn spu_dma_block(&mut self) {
        self.spu_dma_at = u64::MAX;
        let n = dma::SPU;
        let c = self.dma.ch[n];
        if !c.busy() || !self.dma.enabled(n) || c.sync_mode() != 1 {
            return;
        }
        self.sync_spu();
        let bs = match c.bcr & 0xFFFF {
            0 => 0x1_0000,
            w => w,
        };
        let blocks = match c.bcr >> 16 {
            0 => 0x1_0000,
            b => b,
        };
        let mut addr = c.madr;
        for _ in 0..bs {
            if c.to_device() {
                let w = self.ram_word(addr);
                self.spu.dma_write(w, &mut self.irq);
            } else {
                let w = self.spu.dma_read(&mut self.irq);
                self.set_ram_word(addr, w);
            }
            addr = addr.wrapping_add(c.step()) & 0xFF_FFFF;
        }
        let left = blocks - 1;
        self.dma.ch[n].madr = addr;
        self.dma.ch[n].bcr = (left & 0xFFFF) << 16 | (c.bcr & 0xFFFF);
        if left == 0 {
            if self.dma.complete(n) {
                self.irq.raise(irq::DMA);
            }
        } else {
            self.spu_dma_at = self.now + Self::spu_block_cycles(c.bcr);
        }
    }

    /// SyncMode 1 on the MDEC's channels: whole blocks while the device requests them. Leaves
    /// MADR and the block count where it stopped. Returns the word count.
    fn dma_requested_blocks(&mut self, n: usize) -> u32 {
        let c = self.dma.ch[n];
        let bs = match c.bcr & 0xFFFF {
            0 => 0x1_0000,
            w => w,
        };
        let mut blocks = match c.bcr >> 16 {
            0 => 0x1_0000,
            b => b,
        };
        let mut addr = c.madr;
        let mut words = 0;
        self.mdec.at(self.now);
        while blocks > 0 && self.dreq(n) {
            for _ in 0..bs {
                if n == dma::MDEC_IN {
                    let w = self.ram_word(addr);
                    self.mdec.write(w);
                } else {
                    let w = self.mdec.read_dma();
                    self.set_ram_word(addr, w);
                }
                addr = addr.wrapping_add(c.step()) & 0xFF_FFFF;
            }
            words += bs;
            blocks -= 1;
        }
        if words == 0 {
            return 0;
        }
        self.dma.ch[n].madr = addr;
        self.dma.ch[n].bcr = (blocks & 0xFFFF) << 16 | (c.bcr & 0xFFFF);
        if n == dma::MDEC_IN {
            // New input may have made output: let a waiting DMA1 go on.
            self.try_dma(dma::MDEC_OUT);
        }
        words
    }

    /// Whether channel `n`'s device is requesting a transfer.
    fn dreq(&self, n: usize) -> bool {
        match n {
            dma::GPU => self.gpu.status() & (1 << 25) != 0,
            dma::MDEC_IN => self.mdec.dreq0(),
            dma::MDEC_OUT => self.mdec.dreq1(),
            dma::SPU => self.spu.dreq(),
            _ => false,
        }
    }

    fn ram_word(&self, addr: u32) -> u32 {
        let a = (addr & (RAM_SIZE as u32 - 1) & !3) as usize;
        u32::from_le_bytes(self.mem.ram[a..a + 4].try_into().unwrap())
    }

    fn set_ram_word(&mut self, addr: u32, v: u32) {
        let a = (addr & (RAM_SIZE as u32 - 1) & !3) as usize;
        self.mem.ram[a..a + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// SyncMode 0/1: a block of words between RAM and the device. Returns the word count.
    fn dma_block(&mut self, n: usize) -> u32 {
        let c = self.dma.ch[n];
        let words = if c.sync_mode() == 0 {
            match c.bcr & 0xFFFF {
                0 => 0x1_0000,
                w => w,
            }
        } else {
            let bs = match c.bcr & 0xFFFF {
                0 => 0x1_0000,
                w => w,
            };
            let ba = match c.bcr >> 16 {
                0 => 0x1_0000,
                b => b,
            };
            bs * ba
        };
        let mut addr = c.madr;
        let step = c.step();
        for i in 0..words {
            if n == dma::OTC {
                // Reverse-clear the ordering table: each entry links to the one before it.
                let v = if i == words - 1 { 0x00FF_FFFF } else { addr.wrapping_sub(4) & 0x1F_FFFF };
                self.set_ram_word(addr, v);
            } else if c.to_device() {
                let w = self.ram_word(addr);
                match n {
                    dma::GPU => self.gpu.gp0(w),
                    dma::SPU => self.spu.dma_write(w, &mut self.irq),
                    _ => {} // MDEC in (SyncMode 1, above), PIO (nothing fitted)
                }
            } else {
                let w = match n {
                    dma::GPU => self.gpu.read(),
                    dma::CDROM => self.cdrom.dma_word(),
                    dma::SPU => self.spu.dma_read(&mut self.irq),
                    _ => 0, // MDEC out (SyncMode 1, above), PIO
                };
                self.set_ram_word(addr, w);
            }
            addr = addr.wrapping_add(step) & 0xFF_FFFF;
        }
        if c.sync_mode() == 1 {
            self.dma.ch[n].madr = addr;
            self.dma.ch[n].bcr &= 0xFFFF;
        }
        words
    }

    /// SyncMode 2 (GPU command lists): follow the headers to the end marker.
    fn dma_list(&mut self, n: usize) -> u32 {
        let mut addr = self.dma.ch[n].madr & 0x1F_FFFC;
        let mut words = 0;
        let to_device = self.dma.ch[n].to_device();
        // A list that loops back on itself would run forever (psx-spx; ps1-tests
        // dma/chain-looping). On hardware the CPU runs between nodes and a game can still mend
        // the list while the GPU walks it; Fig's transfer is instant (M7), so it stops at the
        // first node it can prove repeats (Brent's cycle detection: constant memory, at most a
        // few laps), as well as after 1M nodes.
        let (mut mark, mut lap, mut power) = (u32::MAX, 0u32, 1u32);
        for _ in 0..0x10_0000 {
            if addr == mark {
                break;
            }
            lap += 1;
            if lap == power {
                (mark, lap, power) = (addr, 0, power * 2);
            }
            let header = self.ram_word(addr);
            let count = header >> 24;
            words += 1;
            if to_device && n == dma::GPU {
                for i in 0..count {
                    let w = self.ram_word(addr.wrapping_add(4 * (i + 1)));
                    self.gpu.gp0(w);
                }
            }
            words += count;
            let next = header & 0xFF_FFFF;
            if next & 0x80_0000 != 0 {
                addr = next;
                break;
            }
            addr = next & 0x1F_FFFC;
        }
        self.dma.ch[n].madr = addr & 0xFF_FFFF;
        words
    }
}

/// Open bus on the expansion regions (no device fitted).
const OPEN_BUS: u32 = 0xFFFF_FFFF;

/// `size` bytes at `o`, little-endian: one fixed-width load per size (M8: a variable-length
/// copy here was a library memcpy call on every RAM load).
#[inline(always)]
fn load_le(m: &[u8], o: usize, size: Size) -> u32 {
    match size {
        Size::Byte => m[o] as u32,
        Size::Half => u16::from_le_bytes(m[o..o + 2].try_into().unwrap()) as u32,
        Size::Word => u32::from_le_bytes(m[o..o + 4].try_into().unwrap()),
    }
}

/// The low `size` bytes of `v` to `o`, little-endian: one fixed-width store per size.
#[inline(always)]
fn store_le(m: &mut [u8], o: usize, v: u32, size: Size) {
    match size {
        Size::Byte => m[o] = v as u8,
        Size::Half => m[o..o + 2].copy_from_slice(&(v as u16).to_le_bytes()),
        Size::Word => m[o..o + 4].copy_from_slice(&v.to_le_bytes()),
    }
}

impl Bus for System {
    fn fetch(&mut self, addr: u32) -> Result<u32, BusError> {
        if addr >> 29 == 5 {
            let t = self.wq.flushed_at(self.now);
            self.wait_until(t);
        }
        match region(addr) {
            Region::Ram(o) => {
                self.bus_access(4);
                let o = o as usize & !3;
                Ok(u32::from_le_bytes(self.mem.ram[o..o + 4].try_into().unwrap()))
            }
            Region::Bios(o) => {
                self.bus_access(22);
                let o = o as usize & !3;
                Ok(u32::from_le_bytes(self.mem.bios[o..o + 4].try_into().unwrap()))
            }
            // psx-spx: the scratchpad is not executable. ps1-tests cpu/code-in-io (hardware):
            // code runs from the SPU and DMA registers, but the interrupt controller and the
            // MDEC raise a bus error.
            Region::Other(p @ 0x1F80_1000..=0x1F80_1FFF) => {
                if (0x1F80_1070..=0x1F80_107F).contains(&p) || (0x1F80_1820..=0x1F80_182F).contains(&p) {
                    return Err(BusError);
                }
                self.bus_access(4);
                Ok(self.io_read(p & !3))
            }
            _ => Err(BusError),
        }
    }

    fn read(&mut self, addr: u32, size: Size) -> Result<u32, BusError> {
        let mask = match size {
            Size::Byte => 0xFF,
            Size::Half => 0xFFFF,
            Size::Word => 0xFFFF_FFFF,
        };
        self.wq_before_read(addr);
        match region(addr) {
            // RAM: 5 cycles a load, any width (ps1-tests cpu/access-time: 5.21/5.3/5.14).
            Region::Ram(o) => {
                self.bus_access(4);
                Ok(load_le(&self.mem.ram, o as usize, size))
            }
            Region::Scratch(o) => Ok(load_le(&self.mem.scratch, o as usize, size)),
            Region::Bios(o) => {
                self.bus_access(self.dev_read_cycles(4, size));
                let o = o as usize;
                let mut b = [0u8; 4];
                b[..size as usize].copy_from_slice(&self.mem.bios[o..(o + size as usize).min(BIOS_SIZE)]);
                Ok(u32::from_le_bytes(b))
            }
            // The CD-ROM is an 8-bit SBUS device (DEV5): a wider access is one byte access per
            // byte, all at the same register unless DEV5's Auto Increment bit (13) is set
            // (psx-spx "Memory Control"; cpu/io-access-bitwidth). The registers have read side
            // effects (FIFOs), so a halfword read of RDDATA takes two bytes.
            Region::Other(p @ 0x1F80_1800..=0x1F80_1803) => {
                self.bus_access(self.dev_read_cycles(6, size));
                let v = self.cd_units(p, size, None);
                self.reschedule();
                Ok(v)
            }
            // The SPU and the unknown region after it (DEV4), then the internal registers:
            // 3 cycles a load (cpu/access-time: 2.9-3.8).
            Region::Other(p @ 0x1F80_1000..=0x1F80_1FFF) => {
                self.bus_access(if p >= 0x1F80_1C00 { self.dev_read_cycles(5, size) } else { 2 });
                let w = self.io_read(p & !3);
                Ok((w >> ((p & 3) * 8)) & mask)
            }
            Region::Other(p @ (0x1F00_0000..=0x1F7F_FFFF | 0x1F80_2000..=0x1F80_3FFF | 0x1FA0_0000..=0x1FBF_FFFF)) => {
                let dev = match p {
                    0x1F00_0000..=0x1F7F_FFFF => 2,
                    0x1FA0_0000..=0x1FBF_FFFF => 3,
                    _ => 7,
                };
                self.bus_access(self.dev_read_cycles(dev, size));
                Ok(OPEN_BUS & mask)
            }
            _ => Err(BusError),
        }
    }

    fn write(&mut self, addr: u32, value: u32, size: Size) -> Result<(), BusError> {
        let region = region(addr);
        let cycles = match region {
            Region::Ram(_) => RAM_WRITE_CYCLES,
            Region::Bios(_) => self.dev_write_cycles(4, size),
            Region::Other(0x1F80_1800..=0x1F80_1803) => self.dev_write_cycles(6, size),
            Region::Other(0x1F80_1C00..=0x1F80_1FFF) => self.dev_write_cycles(5, size),
            Region::Other(0x1F80_1000..=0x1F80_1BFF) => IO_WRITE_CYCLES,
            Region::Other(0x1F00_0000..=0x1F7F_FFFF) => self.dev_write_cycles(2, size),
            Region::Other(0x1FA0_0000..=0x1FBF_FFFF) => self.dev_write_cycles(3, size),
            Region::Other(0x1F80_2000..=0x1F80_3FFF) => self.dev_write_cycles(7, size),
            _ => 0,
        };
        if cycles != 0 {
            self.wq_store(addr, cycles);
        }
        match region {
            Region::Ram(o) => {
                store_le(&mut self.mem.ram, o as usize, value, size);
                Ok(())
            }
            Region::Scratch(o) => {
                store_le(&mut self.mem.scratch, o as usize, value, size);
                Ok(())
            }
            Region::Bios(_) => Ok(()), // ROM
            Region::Other(p @ 0x1F80_1800..=0x1F80_1803) => {
                self.cd_units(p, size, Some(value));
                self.reschedule();
                Ok(())
            }
            Region::Other(p @ 0x1F80_1000..=0x1F80_1FFF) => {
                self.io_write(p, value, size);
                Ok(())
            }
            Region::Other(0x1F80_2000..=0x1F80_3FFF) => {
                self.exp2_write(addr & 0x1FFF_FFFF, value);
                Ok(())
            }
            Region::Other(0x1F00_0000..=0x1F7F_FFFF | 0x1FA0_0000..=0x1FBF_FFFF) => Ok(()),
            _ => Err(BusError),
        }
    }

    #[inline]
    fn tick(&mut self, cycles: u32) {
        self.advance(cycles);
    }

    #[inline]
    fn now(&self) -> u64 {
        self.now
    }

    #[inline]
    fn irq(&self) -> bool {
        self.irq.line()
    }

    fn hle(&mut self, cpu: &mut Cpu, code: u32) -> bool {
        crate::kernel::dispatch(self, cpu, code)
    }
}

impl System {
    /// DEV8: the DUART TTY's transmit register (psx-spx "DEV8 Dual Serial Port"), which some
    /// homebrew prints to directly.
    fn exp2_write(&mut self, phys: u32, v: u32) {
        if phys == 0x1F80_2023 {
            self.tty.push(v as u8 as char);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io(s: &mut System, addr: u32, v: u32) {
        s.write(addr, v, Size::Word).unwrap();
        s.advance(4);
    }

    /// Runs until channel `n` is no longer busy (bounded).
    fn wait_dma(s: &mut System, n: u32) {
        for _ in 0..10_000 {
            if s.read(0x1F80_1088 + n * 0x10, Size::Word).unwrap() & (1 << 24) == 0 {
                return;
            }
            s.advance(16);
        }
        panic!("DMA{n} never finished");
    }

    /// A movie player's slice pipeline (FF7's opening, FMV tearing): DMA1 reads a decoded slice
    /// into a RAM buffer, DMA2 uploads that buffer to VRAM, and DMA1 for the next slice is
    /// started into the SAME buffer while DMA2 is still moving it. On hardware the next slice
    /// arrives only as the MDEC decodes it, after the upload is done; with an instant decode the
    /// second DMA1 overwrote the buffer under DMA2 and the VRAM slice came out half the next
    /// one (the torn movies).
    #[test]
    fn mdec_out_waits_for_the_decode_so_a_slice_upload_is_not_overwritten() {
        let mut s = System::new();
        io(&mut s, 0x1F80_10F0, 0x0765_4321 | 0x888); // DMA0-2 enabled
        io(&mut s, 0x1F80_1824, 0x8000_0000); // MDEC reset
        io(&mut s, 0x1F80_1824, 0x6000_0000); // DREQ0 and DREQ1 on
        // A scale matrix with only its first row (0x5A82): a DC-only block decodes flat.
        io(&mut s, 0x1F80_1820, 3 << 29);
        for i in 0..32 {
            io(&mut s, 0x1F80_1820, if i < 4 { 0x5A82_5A82 } else { 0 });
        }
        io(&mut s, 0x1F80_1820, 2 << 29 | 1);
        for _ in 0..32 {
            io(&mut s, 0x1F80_1820, 0x0101_0101);
        }
        // Two 15-bit macroblocks, DC only: Cr, Cb flat 0; Y bright in the first, dark in the
        // second. Each block is its DC (q 1) and the end code; padded with FE00h to 32 words.
        let mut hw: Vec<u16> = Vec::new();
        for y in [0x060u16, 0x3A0] {
            for b in 0..6 {
                let dc = if b < 2 { 0 } else { y };
                hw.extend([1 << 10 | dc, 0xFE00]);
            }
        }
        hw.resize(64, 0xFE00);
        for (i, w) in hw.chunks(2).enumerate() {
            s.write(0x1000 + 4 * i as u32, w[0] as u32 | (w[1] as u32) << 16, Size::Word).unwrap();
        }
        io(&mut s, 0x1F80_1820, 1 << 29 | 3 << 27 | 32); // decode, 15-bit, 32 words
        io(&mut s, 0x1F80_1080, 0x1000);
        io(&mut s, 0x1F80_1084, 0x0001_0020);
        io(&mut s, 0x1F80_1088, 0x0100_0201);
        wait_dma(&mut s, 0);

        // Slice 1: one macroblock (128 words) into the buffer at 8000h.
        let slice = |s: &mut System| {
            io(s, 0x1F80_1090, 0x8000);
            io(s, 0x1F80_1094, 0x0004_0020);
            io(s, 0x1F80_1098, 0x0100_0200);
        };
        slice(&mut s);
        wait_dma(&mut s, 1);
        let first = s.ram_word(0x8000) as u16;
        // Its upload: 16x16 at (0,0) by DMA2, 8 blocks of 16 words.
        io(&mut s, 0x1F80_1814, 0x0400_0002);
        io(&mut s, 0x1F80_1810, 0xA000_0000);
        io(&mut s, 0x1F80_1810, 0);
        io(&mut s, 0x1F80_1810, 0x0010_0010);
        io(&mut s, 0x1F80_10A0, 0x8000);
        io(&mut s, 0x1F80_10A4, 0x0008_0010);
        io(&mut s, 0x1F80_10A8, 0x0100_0201);
        // The next slice into the same buffer, while the upload runs.
        slice(&mut s);
        wait_dma(&mut s, 2);
        wait_dma(&mut s, 1);
        let second = s.ram_word(0x8000) as u16;
        assert_ne!(first, second, "the two macroblocks decode to different colours");
        let vram: Vec<u16> = (0..16).flat_map(|y| s.gpu.vram[y * 1024..y * 1024 + 16].to_vec()).collect();
        let torn = vram.iter().filter(|&&p| p != first).count();
        assert_eq!(torn, 0, "VRAM pixels of the uploaded slice not from slice 1 ({first:04x}; slice 2 is {second:04x})");
    }
}
