//! Fig's PlayStation core: no dependencies by default (feature `savestate` adds serde).
//!
//! Hot paths (instruction fetch, the memory map, the GPU rasteriser) stay allocation-free and
//! table-driven: the interpreter is the mobile engine for good (iOS forbids a JIT).

pub mod bios;
pub mod boot;
pub mod bus;
pub mod cnf;
pub mod cpu;
pub mod disc;
pub mod exe;
pub mod gpu;

use boot::{BootError, BootInfo, Kernel};
use bus::Memory;
use cpu::Cpu;
use disc::Disc;
use gpu::Gpu;

/// The CPU clock (psx-spx "CPU Specifications"): 33.8688 MHz.
pub const CPU_HZ: u32 = 33_868_800;
/// CPU cycles per NTSC frame, until M2's video timing replaces it with 263 lines of 3413 video
/// clocks (x 7/11 CPU clocks each).
pub const CYCLES_PER_FRAME: u64 = 263 * 3413 * 7 / 11;

/// The whole machine.
pub struct Psx {
    pub cpu: Cpu,
    pub mem: Memory,
    pub gpu: Gpu,
    pub kernel: Kernel,
    /// The inserted disc, if any.
    pub disc: Option<Disc>,
    /// What the last boot loaded.
    pub boot: Option<BootInfo>,
    /// Frames run and CPU cycles elapsed since power-on.
    pub frame: u64,
    pub cycles: u64,
    /// Pad 1's held buttons, active-high, in the controller's bit order (SELECT = bit 0 ..
    /// SQUARE = bit 15). SIO0 reads it from M4.
    pub pad: u16,
}

impl Default for Psx {
    fn default() -> Psx {
        Psx::new()
    }
}

impl Psx {
    pub fn new() -> Psx {
        let mem = Memory { bios: bios::image(), ..Default::default() };
        Psx { cpu: Cpu::default(), mem, gpu: Gpu::default(), kernel: Kernel::Hle, disc: None, boot: None, frame: 0, cycles: 0, pad: 0 }
    }

    /// Direct-boots a bare PS-X EXE (no disc).
    pub fn boot_exe(&mut self, bytes: &[u8]) -> Result<&BootInfo, BootError> {
        let info = boot::boot_exe(self, bytes)?;
        Ok(self.boot.insert(info))
    }

    /// Inserts `disc` and direct-boots it.
    pub fn boot_disc(&mut self, mut disc: Disc) -> Result<&BootInfo, BootError> {
        let info = boot::boot_disc(self, &mut disc)?;
        self.disc = Some(disc);
        Ok(self.boot.insert(info))
    }

    /// Runs one video frame. (M0: time passes; the CPU starts executing in M1.)
    pub fn run_frame(&mut self) {
        self.cycles += CYCLES_PER_FRAME;
        self.frame += 1;
    }

    /// Sets pad 1's held buttons (see [`Psx::pad`]).
    pub fn set_buttons(&mut self, held: u16) {
        self.pad = held;
    }

    /// The displayed picture's size.
    pub fn display_size(&self) -> (u32, u32) {
        (self.gpu.width as u32, self.gpu.height as u32)
    }

    /// The displayed picture as RGBA8.
    pub fn display_rgba(&self, out: &mut Vec<u8>) {
        self.gpu.display_rgba(out);
    }
}
