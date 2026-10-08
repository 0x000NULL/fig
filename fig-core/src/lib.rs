//! Fig's PlayStation core: no dependencies by default (feature `savestate` adds serde).
//!
//! Hot paths (instruction fetch, the memory map, the GPU rasteriser) stay allocation-free and
//! table-driven: the interpreter is the mobile engine for good (iOS forbids a JIT).

pub mod bios;
pub mod boot;
pub mod bus;
pub mod cdaudio;
pub mod cdrom;
pub mod cnf;
pub mod cpu;
pub mod disc;
pub mod dma;
pub mod exe;
pub mod gpu;
pub mod irq;
pub mod kernel;
pub mod mdec;
pub mod sio;
pub mod spu;
pub mod system;
pub mod timers;
pub mod wq;

use boot::{BootError, BootInfo};
use cpu::Cpu;
use disc::Disc;
use system::System;

/// The CPU clock (psx-spx "CPU Specifications"): 33.8688 MHz.
pub const CPU_HZ: u32 = 33_868_800;
/// CPU cycles in an NTSC frame (263 lines of 2152.5 cycles).
pub const CYCLES_PER_FRAME: u64 = system::frame_cycles(false);
/// CPU cycles in a PAL frame (314 lines of 2148 cycles).
pub const CYCLES_PER_FRAME_PAL: u64 = system::frame_cycles(true);

/// The whole machine.
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Psx {
    pub cpu: Cpu,
    pub sys: System,
    /// What the last boot loaded (not saved in a state).
    #[cfg_attr(feature = "savestate", serde(skip))]
    pub boot: Option<BootInfo>,
    /// Frames run since power-on.
    pub frame: u64,
    /// A disc swap in progress: the frames the door stays open, and the disc going in (host
    /// media, not saved in a state).
    #[cfg_attr(feature = "savestate", serde(skip))]
    swap: Option<(u32, Disc)>,
}

/// Frames [`Psx::swap_disc`] holds the door open: games such as Final Fantasy VII wait to see it
/// open before they look for the next disc.
pub const SWAP_OPEN_FRAMES: u32 = 60;

#[cfg(feature = "savestate")]
impl Psx {
    /// The machine's state (bincode). The disc is not part of it: [`Psx::load_state`] keeps the
    /// one inserted, which must be the same disc.
    pub fn save_state(&self) -> Vec<u8> {
        bincode::serialize(self).expect("a Psx always serializes")
    }

    /// Restores a [`Psx::save_state`] state, keeping the inserted disc, the boot record and the
    /// memory cards (removable media: a load never rolls a save back). A card that differs from
    /// the one the state was made with reads to the game as newly inserted, as if swapped.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let mut new: Psx = bincode::deserialize(data).map_err(|e| e.to_string())?;
        new.sys.cdrom.disc = self.sys.cdrom.disc.take();
        new.boot = self.boot.take();
        new.swap = self.swap.take();
        for (then, now) in new.sys.sio0.cards.iter_mut().zip(&mut self.sys.sio0.cards) {
            if then.inserted != now.inserted || then.data != now.data {
                now.mark_new();
            }
            std::mem::swap(then, now);
        }
        *self = new;
        Ok(())
    }
}

impl Default for Psx {
    fn default() -> Psx {
        Psx::new()
    }
}

impl Psx {
    pub fn new() -> Psx {
        Psx { cpu: Cpu::default(), sys: System::new(), boot: None, frame: 0, swap: None }
    }

    /// Direct-boots a bare PS-X EXE (no disc).
    pub fn boot_exe(&mut self, bytes: &[u8]) -> Result<&BootInfo, BootError> {
        let info = boot::boot_exe(self, bytes)?;
        Ok(self.boot.insert(info))
    }

    /// Inserts `disc` and direct-boots it.
    pub fn boot_disc(&mut self, mut disc: Disc) -> Result<&BootInfo, BootError> {
        let info = boot::boot_disc(self, &mut disc)?;
        self.sys.cdrom.disc = Some(disc);
        Ok(self.boot.insert(info))
    }

    /// Runs to the next VBlank. The bound, for a machine with no VBlank coming, is the longer
    /// (PAL) frame: an NTSC bound cut every PAL frame short, so each PAL VBlank took two calls.
    pub fn run_frame(&mut self) {
        self.sys.frame_done = false;
        let limit = self.sys.now + CYCLES_PER_FRAME_PAL + 4096;
        while !self.sys.frame_done && self.sys.now < limit {
            if self.sys.kernel.halted.is_some() {
                // A stopped machine still keeps time (and VBlanks) for the frontends.
                self.sys.advance(1024);
                continue;
            }
            self.cpu.step(&mut self.sys);
        }
        self.frame += 1;
        if let Some((left, _)) = &mut self.swap {
            *left = left.saturating_sub(1);
            if *left == 0 {
                let (_, disc) = self.swap.take().unwrap();
                self.sys.cdrom.close_lid(Some(disc));
            }
        }
    }

    /// Changes discs the way a player does: opens the door (the running disc comes out), holds
    /// it open for [`SWAP_OPEN_FRAMES`] frames, then closes it on `disc`. The game sees the
    /// door-open error and the shell-open status bit, as on hardware. During a hold, `disc`
    /// replaces the one waiting and the hold runs on; with the door already open (an
    /// [`Psx::open_lid`]), it closes at once.
    pub fn swap_disc(&mut self, disc: Disc) {
        if let Some((_, waiting)) = &mut self.swap {
            *waiting = disc;
        } else if self.sys.cdrom.lid_open() {
            self.sys.cdrom.close_lid(Some(disc));
        } else {
            self.sys.cdrom.open_lid(&mut self.sys.irq);
            self.swap = Some((SWAP_OPEN_FRAMES, disc));
        }
    }

    /// Opens the drive door and returns the disc that was in it (a frontend's "open lid").
    pub fn open_lid(&mut self) -> Option<Disc> {
        self.swap = None;
        self.sys.cdrom.open_lid(&mut self.sys.irq)
    }

    /// Takes the disc out for good (a power cycle that keeps the media): the one waiting in a
    /// swap if one is in progress, else the one in the drive. The machine is left without one.
    pub fn take_disc(&mut self) -> Option<Disc> {
        match self.swap.take() {
            Some((_, waiting)) => Some(waiting),
            None => self.sys.cdrom.disc.take(),
        }
    }

    /// Closes the drive door with `disc` inside, or empty.
    pub fn close_lid(&mut self, disc: Option<Disc>) {
        self.swap = None;
        self.sys.cdrom.close_lid(disc);
    }

    /// The sound made so far and not yet taken, appended to `out`: 44.1 kHz stereo frames, one
    /// per 768 CPU cycles, up to [`spu::BATCH`] samples behind the CPU (unread frames past two
    /// seconds are dropped). It does not run the SPU: when the host drains must not change the
    /// emulation (the SPU interrupt's timing), so the SPU runs only on its schedule and on the
    /// guest's accesses.
    pub fn drain_audio(&mut self, out: &mut Vec<[i16; 2]>) {
        self.sys.spu.drain(out);
    }

    /// PAL video mode (GP1(08h) bit 3, GPUSTAT bit 20): 314-line frames at about 50.2 Hz.
    pub fn pal(&self) -> bool {
        self.sys.gpu.pal()
    }

    /// CPU cycles since power-on.
    pub fn cycles(&self) -> u64 {
        self.sys.now
    }

    /// Sets pad 1's held buttons: active-high, in the controller's bit order (SELECT = bit 0,
    /// L3, R3, START, UP, RIGHT, DOWN, LEFT, L2, R2, L1, R1, TRIANGLE, CIRCLE, CROSS,
    /// SQUARE = bit 15; see [`sio::Pad`]).
    pub fn set_buttons(&mut self, held: u16) {
        self.sys.sio0.pads[0].buttons = held;
    }

    /// The displayed picture's size.
    pub fn display_size(&self) -> (u32, u32) {
        self.sys.gpu.display_size()
    }

    /// The displayed picture as RGBA8.
    pub fn display_rgba(&self, out: &mut Vec<u8>) {
        self.sys.gpu.display_rgba(out);
    }

    /// Everything the guest printed through the kernel (printf, puts, putchar) and Fig's own
    /// kernel notes (lines starting with `[fig]`).
    pub fn tty(&self) -> &str {
        &self.sys.tty
    }
}

#[cfg(all(test, feature = "savestate"))]
mod tests {
    use super::*;

    #[test]
    fn a_state_load_keeps_the_cards() {
        let mut psx = Psx::new();
        let state = psx.save_state();
        psx.sys.sio0.cards[0].write_sector(5, &[0xAB; 128]);
        psx.sys.sio0.cards[1].inserted = true;
        psx.load_state(&state).unwrap();
        let [a, b] = &psx.sys.sio0.cards;
        assert_eq!(&a.data[5 * 128..6 * 128], &[0xAB; 128], "the save made after the state survives");
        assert!(a.dirty && a.changed(), "a changed card reads as newly inserted");
        assert!(b.inserted && b.changed());
        psx.sys.sio0.cards[0].write_sector(6, &[0xCD; 128]);
        let state = psx.save_state();
        psx.load_state(&state).unwrap();
        assert!(!psx.sys.sio0.cards[0].changed(), "an unchanged card is left as it was");
    }
}
