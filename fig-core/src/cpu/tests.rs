//! Self-modifying code under the i-cache.

use super::cop0::SR_ISC;
use super::icache::{ICache, BCC_DEFAULT, BCC_IS1, BCC_TAG};
use super::*;

/// A flat 2 MB RAM at every segment, with a log of everything the CPU asked of it.
struct Ram {
    mem: Vec<u8>,
    now: u64,
    log: Vec<(char, u32, u32, u32)>,
}

impl Ram {
    fn new() -> Ram {
        Ram { mem: vec![0; 2 << 20], now: 0, log: Vec::new() }
    }
    fn poke(&mut self, addr: u32, v: u32) {
        let o = (addr & 0x1F_FFFC) as usize;
        self.mem[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
}

impl Bus for Ram {
    fn fetch(&mut self, addr: u32) -> Result<u32, BusError> {
        self.log.push(('f', addr, 0, 4));
        let o = (addr & 0x1F_FFFC) as usize;
        Ok(u32::from_le_bytes(self.mem[o..o + 4].try_into().unwrap()))
    }
    fn read(&mut self, addr: u32, size: Size) -> Result<u32, BusError> {
        self.log.push(('r', addr, 0, size as u32));
        // Not memory: a value that depends on the address, so a wrong address shows.
        Ok(addr.wrapping_mul(0x9E37_79B9).rotate_left(7) & (u64::MAX >> (64 - 8 * size as u32)) as u32)
    }
    fn write(&mut self, addr: u32, value: u32, size: Size) -> Result<(), BusError> {
        self.log.push(('w', addr, value, size as u32));
        let o = (addr & 0x1F_FFFF) as usize;
        for i in 0..size as usize {
            if o + i < self.mem.len() {
                self.mem[o + i] = (value >> (8 * i)) as u8;
            }
        }
        Ok(())
    }
    fn tick(&mut self, cycles: u32) {
        self.log.push(('t', cycles, 0, 0));
        self.now += cycles as u64;
    }
    fn now(&self) -> u64 {
        self.now
    }
}

const ADDIU_V0: u32 = 0x2402_0000; // addiu v0, zero, imm
const SW_T0_T1: u32 = 0xAD28_0000; // sw t0, 0(t1)

/// Runs the instruction at `pc` once, from a clean pipeline.
fn run_at(cpu: &mut Cpu, bus: &mut Ram, pc: u32) {
    cpu.jump(pc);
    cpu.step(bus);
}

/// Self-modifying code under the cache: a store to code the cache holds is not seen (stores
/// never touch the i-cache), until the line is invalidated or refilled. Each way a cached word
/// can change is exercised: a fill, an isolated tag write, an isolated code-word write,
/// FlushCache and a save-state restore.
#[test]
fn self_modifying_code_under_the_cache() {
    let code = 0x8000_1000; // i-cache line 0, word 0
    let store = 0x8000_2040; // a store instruction, in line 4
    let mut bus = Ram::new();
    let mut cpu = Cpu::default();
    cpu.cop0.sr = 0;
    assert_eq!(cpu.bcc, BCC_DEFAULT);
    bus.poke(code, ADDIU_V0 | 1);
    bus.poke(store, SW_T0_T1);

    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 1, "first run fills the line");

    // A normal store (and a DMA, here `poke`) changes RAM but not the cache.
    cpu.r[8] = ADDIU_V0 | 2;
    cpu.r[9] = code;
    run_at(&mut cpu, &mut bus, store);
    assert_eq!(&bus.mem[0x1000..0x1004], &(ADDIU_V0 | 2).to_le_bytes());
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 1, "a cached word survives a store to its address");
    // Uncached (KSEG1), the same address runs the new word.
    run_at(&mut cpu, &mut bus, code | 0x2000_0000);
    assert_eq!(cpu.r[2], 2, "KSEG1 bypasses the cache");
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 1, "and leaves the cached word alone");

    // Route: a tag write with the cache isolated invalidates the line; the next fetch refills.
    cpu.bcc = BCC_DEFAULT | BCC_TAG;
    cpu.cop0.sr = SR_ISC;
    cpu.r[8] = 0;
    run_at(&mut cpu, &mut bus, store);
    cpu.bcc = BCC_DEFAULT;
    cpu.cop0.sr = 0;
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 2, "a refill after a tag write runs the new word");

    // Route: an isolated store with IS1 alone writes the cached word itself (RAM keeps 2).
    cpu.bcc = BCC_IS1;
    cpu.cop0.sr = SR_ISC;
    cpu.r[8] = ADDIU_V0 | 4;
    run_at(&mut cpu, &mut bus, store);
    assert_eq!(&bus.mem[0x1000..0x1004], &(ADDIU_V0 | 2).to_le_bytes(), "isolated stores skip RAM");
    cpu.bcc = BCC_DEFAULT;
    cpu.cop0.sr = 0;
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 4, "an isolated code-word store runs");

    // Code fetched while the cache is isolated takes the reference path and still hits.
    cpu.cop0.sr = SR_ISC;
    cpu.r[2] = 0;
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 4, "isolated fetch");
    cpu.cop0.sr = 0;

    // Route: a save state carries the words; the restored cache decodes them again.
    #[cfg(feature = "savestate")]
    {
        let mut back: Cpu = bincode::deserialize(&bincode::serialize(&cpu).unwrap()).unwrap();
        cpu.r[2] = 0;
        back.r[2] = 0;
        run_at(&mut back, &mut bus, code);
        assert_eq!(back.r[2], 4, "a restored cache runs its saved word");
    }

    // Route: FlushCache zeroes the cache; the next fetch refills from RAM.
    cpu.icache = ICache::default();
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 2, "after FlushCache the line refills");

    // Route: a fill over a line with a different tag replaces its words.
    let alias = code + 0x1000; // same line, another tag
    bus.poke(alias, ADDIU_V0 | 5);
    run_at(&mut cpu, &mut bus, alias);
    assert_eq!(cpu.r[2], 5);
    bus.poke(code, ADDIU_V0 | 6);
    run_at(&mut cpu, &mut bus, code);
    assert_eq!(cpu.r[2], 6, "the line refilled for its old tag");
}
