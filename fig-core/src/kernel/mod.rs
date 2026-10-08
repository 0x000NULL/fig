//! Fig's HLE kernel, written from psx-spx "Kernel (BIOS)". No Sony code: the guest-visible
//! structures sit where psx-spx puts them, so games and test programs that look inside the
//! kernel find what they expect:
//! - the A0h/B0h/C0h vectors and the exception vector at 80h (4-opcode stubs into Fig's BIOS
//!   window);
//! - the A function table at 200h, and the B and C tables in kernel RAM (B(57h)/B(56h) return
//!   them), each entry pointing at a one-word HLE trampoline, so a patched entry is honoured;
//! - the table of tables at 100h: ExCBs, the PCB, TCBs and EvCBs (the last two allocated from the
//!   kernel memory at E000h by SYSTEM.CNF's TCB and EVENT counts), FCBs and DCBs;
//! - the four exception priority chains, with the default handlers as chain elements whose
//!   function pointers are trampolines.
//!
//! Exceptions save the registers into the current TCB and run the chains. Guest functions
//! called from the kernel (chain elements, event callbacks, a hooked A(40h)) are entered with RA
//! at a return trampoline; the kernel's work in progress is a stack of [`Task`]s resumed there.

mod card;
mod exc;
mod file;
mod funcs;
mod krom;
mod pad;
mod printf;

use crate::cnf::SystemCnf;
use crate::cpu::{Cpu, HLE_OP, reg};
use crate::system::System;

// ---- RAM layout ------------------------------------------------------------------------------

pub const RAM_SIZE_MB: u32 = 0x60;
pub const EXC_VECTOR: u32 = 0x80;
pub const TABLE_OF_TABLES: u32 = 0x100;
pub const A_TABLE: u32 = 0x200;
pub const A_COUNT: u32 = 0xC0;
pub const B_TABLE: u32 = 0x0600;
pub const B_COUNT: u32 = 0x100;
pub const C_TABLE: u32 = 0x0A00;
pub const C_COUNT: u32 = 0x80;
pub const EXCB: u32 = 0x0C00; // 4 x 8
pub const PCB: u32 = 0x0C20; // 1 x 4
/// HookEntryInt's default "Exit" structure (setjmp layout, 30h bytes).
pub const EXIT_STRUCT: u32 = 0x0C30;
/// The default chain elements (10h bytes each).
pub const ELEMENTS: u32 = 0x0C80;
pub const FCB: u32 = 0x0D40; // 16 x 2Ch
pub const DCB: u32 = 0x1000; // 10 x 50h
/// The kernel's exception stack (1000h bytes, psx-spx); its top.
pub const EXC_STACK_TOP: u32 = 0x3000;
/// Kernel memory for TCBs and EvCBs (psx-spx: A000E000h..A000FFFFh).
pub const KMEM: u32 = 0xE000;
pub const KMEM_SIZE: u32 = 0x2000;

// ---- BIOS window trampolines ---------------------------------------------------------------

/// The HLE trap word for `code`.
/// What games' kernel patches see at C(06h), the exception handler (psx-spx "Patches"): they
/// fetch it from GetC0Table, copy code over its body at +28h (the cop0r13 patch, verifying the
/// original words first in Metal Gear Solid's variant), +70h (uninstalling the early card IRQ
/// vector) and +80h (a lightgun handler), and Final Fantasy VII and Metal Gear Solid decode the
/// `lui`/`addiu` pair at +70h/+74h as the early card IRQ handler's address and patch its +28h.
/// Fig's exception handling is native, so C(06h) points at this decoy in kernel RAM (kuseg, as
/// the BIOS's 00000C80h): its first words jump to the real C(06h), the rest only take the
/// patches, and nothing ever runs them.
pub const C06_DECOY: u32 = 0x1400;
/// The early card IRQ handler the decoy's +70h/+74h pair names (100h bytes, never run).
pub const EARLY_CARD_DECOY: u32 = 0x1500;
/// The boot configuration A(9Dh) GetConf returns, as psx-spx's "boot_cnf_values": num_TCB,
/// num_EvCB, stacktop. Games' `set_conf_without_realloc` patch (psx-spx "Patches"; Metal Gear
/// Solid) finds it from GetConf's first two opcodes and overwrites it.
pub const CONF_VALUES: u32 = 0x1600;
/// A(9Dh)'s entry: `lui k0,0` / `lw k1,1608h(k0)`, which the patch decodes as
/// (0 << 16) - 8 + 1608h = CONF_VALUES, then a jump to the real A(9Dh).
pub const GETCONF_STUB: u32 = 0x1610;

fn install_patch_decoys(sys: &mut System) {
    for a in (C06_DECOY..EARLY_CARD_DECOY + 0x100).step_by(4) {
        wr32(sys, a, 0);
    }
    let real = c_tramp(6);
    // lui k0,hi; ori k0,k0,lo; jr k0; nop
    let jump = [0x3C1A_0000 | real >> 16, 0x375A_0000 | (real & 0xFFFF), 0x0340_0008, 0];
    // The handler body the cop0r13 patch expects at +28h (psx-spx "@@ori_data").
    let body = [0xAF41_0004, 0xAF42_0008, 0xAF43_000C, 0xAF5F_007C, 0x4003_7000, 0];
    for (i, w) in jump.iter().enumerate() {
        wr32(sys, C06_DECOY + 4 * i as u32, *w);
    }
    for (i, w) in body.iter().enumerate() {
        wr32(sys, C06_DECOY + 0x28 + 4 * i as u32, *w);
    }
    // lui k0,hi(early); addiu k0,k0,lo(early): the patches add the two low halves unsigned.
    wr32(sys, C06_DECOY + 0x70, 0x3C1A_0000 | EARLY_CARD_DECOY >> 16);
    wr32(sys, C06_DECOY + 0x74, 0x275A_0000 | (EARLY_CARD_DECOY & 0xFFFF));
    wr32(sys, C_TABLE + 6 * 4, C06_DECOY);

    wr32(sys, CONF_VALUES, sys.kernel.tcb_count);
    wr32(sys, CONF_VALUES + 4, sys.kernel.evcb_count);
    wr32(sys, CONF_VALUES + 8, sys.kernel.stack_top);
    let real = a_tramp(0x9D);
    let stub = [
        0x3C1A_0000,                     // lui k0, 0
        0x8F5B_0000 | (CONF_VALUES + 8), // lw k1, CONF_VALUES+8(k0): the patch's "lsw+8"
        0x3C1A_0000 | real >> 16,        // lui k0, hi
        0x375A_0000 | (real & 0xFFFF),   // ori k0, k0, lo
        0x0340_0008,                     // jr k0
        0,
    ];
    for (i, w) in stub.iter().enumerate() {
        wr32(sys, GETCONF_STUB + 4 * i as u32, *w);
    }
    wr32(sys, A_TABLE + 0x9D * 4, GETCONF_STUB);
}

pub const fn trap(code: u32) -> u32 {
    HLE_OP << 26 | (code & 0xF_FFFF) << 6
}

const TRAMP_BASE: u32 = 0xBFC1_0000;
/// Per-function trampolines: A(n), B(n), C(n).
pub const fn a_tramp(n: u32) -> u32 {
    TRAMP_BASE + n * 4
}
pub const fn b_tramp(n: u32) -> u32 {
    TRAMP_BASE + 0x400 + n * 4
}
pub const fn c_tramp(n: u32) -> u32 {
    TRAMP_BASE + 0x800 + n * 4
}
pub const DISPATCH_A: u32 = TRAMP_BASE + 0xC00;
pub const DISPATCH_B: u32 = TRAMP_BASE + 0xC04;
pub const DISPATCH_C: u32 = TRAMP_BASE + 0xC08;
pub const EXCEPTION: u32 = TRAMP_BASE + 0xC10;
/// RA for guest functions the kernel calls.
pub const GUEST_RETURN: u32 = TRAMP_BASE + 0xC20;
/// Default chain element functions, one word each.
pub const ELEM_FUNCS: u32 = TRAMP_BASE + 0xD00;

const CODE_A: u32 = 0x0000;
const CODE_B: u32 = 0x1000;
const CODE_C: u32 = 0x2000;
const CODE_DISPATCH: u32 = 0x8000; // +0 A, +1 B, +2 C
const CODE_EXCEPTION: u32 = 0x8010;
const CODE_GUEST_RETURN: u32 = 0x8020;
const CODE_BOOT_RETURN: u32 = 0x8030;
const CODE_ELEM: u32 = 0x8100;

/// Writes the trampolines and the character sets into the BIOS window image.
pub fn build_bios(bios: &mut [u8]) {
    let mut put = |addr: u32, word: u32| {
        let o = (addr & 0x7_FFFF) as usize;
        bios[o..o + 4].copy_from_slice(&word.to_le_bytes());
    };
    for n in 0..A_COUNT {
        put(a_tramp(n), trap(CODE_A | n));
    }
    for n in 0..B_COUNT {
        put(b_tramp(n), trap(CODE_B | n));
    }
    for n in 0..C_COUNT {
        put(c_tramp(n), trap(CODE_C | n));
    }
    put(DISPATCH_A, trap(CODE_DISPATCH));
    put(DISPATCH_B, trap(CODE_DISPATCH + 1));
    put(DISPATCH_C, trap(CODE_DISPATCH + 2));
    put(EXCEPTION, trap(CODE_EXCEPTION));
    put(GUEST_RETURN, trap(CODE_GUEST_RETURN));
    put(crate::bios::BOOT_RETURN, trap(CODE_BOOT_RETURN));
    for k in 0..exc::ELEM_COUNT {
        put(ELEM_FUNCS + k * 4, trap(CODE_ELEM + k));
    }
    krom::install(bios);
}

// ---- kernel state ----------------------------------------------------------------------------

/// Work the kernel has in progress across guest calls.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub enum Task {
    /// Return to the guest at `ra` with v0 = the value handed up.
    ReturnTo { ra: u32 },
    /// Exception processing (exc.rs).
    Exc(exc::ExcTask),
    /// DeliverEvent scanning EvCBs from `next`.
    Deliver { class: u32, spec: u32, next: u32 },
    /// After a default IRQ handler's events: acknowledge `ack` bits and return from the
    /// exception, or hand 0 back to the chain.
    IrqTail { ack: u32, exit: bool },
    /// After SYS(04h+)'s DeliverEvent: return from the syscall.
    SyscallTail,
    /// After a guest A(40h) returned: return from the exception.
    AfterUnresolved,
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct Kernel {
    pub tasks: Vec<Task>,
    /// SYSTEM.CNF's values.
    pub tcb_count: u32,
    pub evcb_count: u32,
    pub stack_top: u32,
    /// Allocated control blocks.
    pub tcb_base: u32,
    pub evcb_base: u32,
    kmem_next: u32,
    /// ChangeClearRCnt flags (timers 0-2, vblank) and SetIrqAutoAck bits.
    pub clear_rcnt: [bool; 4],
    pub auto_ack: u32,
    /// ChangeClearPAD (B(5Bh)): whether the pad handler acknowledges IRQ0 itself (used at M4).
    pub clear_pad: bool,
    /// The heap (InitHeap).
    pub heap_start: u32,
    pub heap_end: u32,
    /// rand() state.
    pub rand: u32,
    /// The machine stopped in a SystemError (with its message).
    pub halted: Option<String>,
    /// Calls to functions Fig does not implement yet, with counts (logged once each).
    pub missing: Vec<(u32, u32)>,
    /// Log every kernel call to the TTY log (debugging).
    pub trace: bool,
    /// Open files by handle (`file.rs`).
    pub files: Vec<Option<file::OpenFile>>,
    /// Notes already logged once.
    pub noted: Vec<String>,
    /// The pad driver (`pad.rs`).
    pub pad: pad::PadState,
    /// The memory card driver (`card.rs`).
    pub card: card::CardState,
    /// The last file function error (B(54h) _get_errno).
    pub errno: u32,
}

// ---- guest memory helpers --------------------------------------------------------------------

use crate::bus::{Region, region};

pub fn rd8(sys: &System, a: u32) -> u8 {
    match region(a) {
        Region::Ram(o) => sys.mem.ram[o as usize],
        Region::Scratch(o) => sys.mem.scratch[o as usize],
        Region::Bios(o) => sys.mem.bios[o as usize],
        _ => 0,
    }
}

pub fn wr8(sys: &mut System, a: u32, v: u8) {
    match region(a) {
        Region::Ram(o) => sys.mem.ram[o as usize] = v,
        Region::Scratch(o) => sys.mem.scratch[o as usize] = v,
        _ => {}
    }
}

pub fn rd16(sys: &System, a: u32) -> u16 {
    rd8(sys, a) as u16 | (rd8(sys, a.wrapping_add(1)) as u16) << 8
}

pub fn wr16(sys: &mut System, a: u32, v: u16) {
    wr8(sys, a, v as u8);
    wr8(sys, a.wrapping_add(1), (v >> 8) as u8);
}

pub fn rd32(sys: &System, a: u32) -> u32 {
    match region(a) {
        Region::Ram(o) if o as usize + 4 <= sys.mem.ram.len() => {
            let o = o as usize;
            u32::from_le_bytes(sys.mem.ram[o..o + 4].try_into().unwrap())
        }
        _ => (0..4).map(|i| (rd8(sys, a.wrapping_add(i)) as u32) << (8 * i)).sum(),
    }
}

pub fn wr32(sys: &mut System, a: u32, v: u32) {
    match region(a) {
        Region::Ram(o) if o as usize + 4 <= sys.mem.ram.len() => {
            let o = o as usize;
            sys.mem.ram[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        _ => {
            for i in 0..4 {
                wr8(sys, a.wrapping_add(i), (v >> (8 * i)) as u8);
            }
        }
    }
}

/// A NUL-terminated string (at most `max` bytes).
pub fn rd_str(sys: &System, a: u32, max: usize) -> Vec<u8> {
    let mut s = Vec::new();
    let mut p = a;
    while s.len() < max {
        let c = rd8(sys, p);
        if c == 0 {
            break;
        }
        s.push(c);
        p = p.wrapping_add(1);
    }
    s
}

// ---- install ---------------------------------------------------------------------------------

/// Assembles a 4-opcode stub that jumps to `target` through `r` (a 32-bit address).
fn jump_stub(sys: &mut System, at: u32, r: u32, target: u32) {
    let lui = 0x0F << 26 | r << 16 | target >> 16;
    let ori = 0x0D << 26 | r << 21 | r << 16 | (target & 0xFFFF);
    let jr = r << 21 | 0x08;
    for (i, w) in [lui, ori, jr, 0].into_iter().enumerate() {
        wr32(sys, at + i as u32 * 4, w);
    }
}

/// Sets up the kernel in RAM as the boot code would before running the boot executable, with
/// SYSTEM.CNF's TCB/EVENT/STACK (the defaults for a bare EXE).
pub fn install(sys: &mut System, cpu: &mut Cpu, cnf: &SystemCnf) {
    build_bios(&mut sys.mem.bios);
    sys.kernel = Kernel { tcb_count: cnf.tcb.max(1), evcb_count: cnf.event, stack_top: cnf.stack, ..Kernel::default() };
    // psx-spx "CDROM Functions": the BIOS calls _96_init() before the boot executable, which
    // initialises the drive. Leave the controller as that does (its IRQ handlers are M4).
    sys.cdrom.bios_init();
    wr32(sys, RAM_SIZE_MB, 2);
    wr32(sys, RAM_SIZE_MB + 4, 0);
    wr32(sys, RAM_SIZE_MB + 8, 0xFF);
    // r26 (k0) carries the exception stub's jump; r10 (t2) the function vectors' (as the
    // BIOS's own vectors do: callers already put the vector address in t2).
    jump_stub(sys, EXC_VECTOR, reg::K0 as u32, EXCEPTION);
    jump_stub(sys, 0xA0, 10, DISPATCH_A);
    jump_stub(sys, 0xB0, 10, DISPATCH_B);
    jump_stub(sys, 0xC0, 10, DISPATCH_C);
    // psx-spx: the garbage area at 0 starts as a copy of the exception stub, its first word
    // smashed to 3.
    for i in 0..4 {
        let w = rd32(sys, EXC_VECTOR + i * 4);
        wr32(sys, i * 4, w);
    }
    wr32(sys, 0, 3);
    for n in 0..A_COUNT {
        wr32(sys, A_TABLE + n * 4, a_tramp(n));
    }
    for n in 0..B_COUNT {
        wr32(sys, B_TABLE + n * 4, b_tramp(n));
    }
    for n in 0..C_COUNT {
        wr32(sys, C_TABLE + n * 4, c_tramp(n));
    }
    install_patch_decoys(sys);

    // Kernel memory: ExCBs/PCB are fixed above; TCBs and EvCBs come from E000h.
    sys.kernel.kmem_next = KMEM;
    let tcb_bytes = sys.kernel.tcb_count * 0xC0;
    let evcb_bytes = sys.kernel.evcb_count * 0x1C;
    sys.kernel.tcb_base = kalloc(sys, tcb_bytes);
    sys.kernel.evcb_base = kalloc(sys, evcb_bytes);
    for i in 0..tcb_bytes {
        wr8(sys, sys.kernel.tcb_base + i, 0);
    }
    for i in 0..evcb_bytes {
        wr8(sys, sys.kernel.evcb_base + i, 0);
    }
    for t in 0..sys.kernel.tcb_count {
        wr32(sys, sys.kernel.tcb_base + t * 0xC0, 0x1000);
    }
    // The boot executable runs in TCB 0.
    wr32(sys, sys.kernel.tcb_base, 0x4000);
    wr32(sys, PCB, 0x8000_0000 | sys.kernel.tcb_base);
    let tables = [
        (EXCB, 4 * 8),
        (PCB, 4),
        (sys.kernel.tcb_base, tcb_bytes),
        (0, 0),
        (sys.kernel.evcb_base, evcb_bytes),
        (0, 0),
        (0, 0),
        (0, 0),
        (FCB, 16 * 0x2C),
        (0, 0),
        (DCB, 10 * 0x50),
    ];
    for (i, (addr, size)) in tables.into_iter().enumerate() {
        let a = if addr == 0 { 0 } else { 0x8000_0000 | addr };
        wr32(sys, TABLE_OF_TABLES + i as u32 * 8, a);
        wr32(sys, TABLE_OF_TABLES + i as u32 * 8 + 4, size);
    }
    for p in 0..4 {
        wr32(sys, EXCB + p * 8, 0);
        wr32(sys, EXCB + p * 8 + 4, 0);
    }
    exc::install_default_handlers(sys);
    funcs::reset_entry_int(sys);
    sys.kernel.clear_rcnt = [true; 4];

    // The CPU as the shell leaves it for Exec: kernel mode, IRQs on (ExitCriticalSection
    // before the load: SR bits 0 and 10), RAM exception vectors, the cache configured.
    cpu.cop0.sr = 0x0000_0401;
    cpu.bcc = crate::cpu::icache::BCC_DEFAULT;
}

/// alloc_kernel_memory without the free list (the boot allocations).
fn kalloc(sys: &mut System, bytes: u32) -> u32 {
    let a = sys.kernel.kmem_next;
    sys.kernel.kmem_next = (a + bytes + 3) & !3;
    0x8000_0000 | a
}

// ---- dispatch --------------------------------------------------------------------------------

/// The HLE trap handler (from [`crate::cpu::Bus::hle`]).
pub fn dispatch(sys: &mut System, cpu: &mut Cpu, code: u32) -> bool {
    match code {
        c if c < A_COUNT => funcs::call(sys, cpu, 0, c),
        c if (CODE_B..CODE_B + B_COUNT).contains(&c) => funcs::call(sys, cpu, 1, c - CODE_B),
        c if (CODE_C..CODE_C + C_COUNT).contains(&c) => funcs::call(sys, cpu, 2, c - CODE_C),
        c if (CODE_DISPATCH..CODE_DISPATCH + 3).contains(&c) => {
            let table = c - CODE_DISPATCH;
            let n = cpu.r[9];
            let (base, count) = [(A_TABLE, A_COUNT), (B_TABLE, B_COUNT), (C_TABLE, C_COUNT)][table as usize];
            if n >= count {
                // psx-spx: out-of-range functions jump to 00000000h.
                cpu.jump(0);
                return true;
            }
            let entry = rd32(sys, base + n * 4);
            let default = [a_tramp(n), b_tramp(n), c_tramp(n)][table as usize];
            if entry == default {
                funcs::call(sys, cpu, table, n);
            } else {
                cpu.jump(entry);
            }
        }
        CODE_EXCEPTION => exc::entry(sys, cpu),
        CODE_GUEST_RETURN => {
            let v = cpu.r[reg::V0];
            run(sys, cpu, Some(v));
        }
        CODE_BOOT_RETURN => {
            // psx-spx: the shell calls SystemErrorBootOrDiskFailure; Fig stops the machine.
            sys.kernel.halted = Some("the boot executable returned".into());
            cpu.jump(crate::bios::BOOT_RETURN);
        }
        c if (CODE_ELEM..CODE_ELEM + exc::ELEM_COUNT).contains(&c) => {
            // A default handler called directly by guest code: run it, return its v0.
            let ra = cpu.r[reg::RA];
            sys.kernel.tasks.push(Task::ReturnTo { ra });
            let flow = exc::element(sys, cpu, c - CODE_ELEM);
            continue_with(sys, cpu, flow);
        }
        _ => return false,
    }
    true
}

/// What a task step or a native function produced.
pub enum Flow {
    /// Finished with this value for the task below.
    Value(u32),
    /// A guest function is being called (the CPU is set up); resume when it returns.
    Called,
    /// The CPU was redirected (ReturnFromException, a longjmp): the exception's tasks are gone.
    Exited,
    /// Run this task next (on top of the current stack).
    Push(Task),
}

/// Calls guest function `func` with up to four arguments; the kernel resumes at its return.
pub fn call_guest(cpu: &mut Cpu, func: u32, args: &[u32], sp: Option<u32>) -> Flow {
    for (i, &a) in args.iter().enumerate() {
        cpu.r[reg::A0 + i] = a;
    }
    if let Some(sp) = sp {
        cpu.r[reg::SP] = sp;
    }
    cpu.r[reg::RA] = GUEST_RETURN;
    cpu.jump(func);
    Flow::Called
}

/// Drives the task stack until it empties or a guest call is made. `input` is the value a
/// finished step (or guest call) hands to the task on top.
pub fn run(sys: &mut System, cpu: &mut Cpu, mut input: Option<u32>) {
    while let Some(task) = sys.kernel.tasks.pop() {
        let flow = step(sys, cpu, task, input.take());
        match flow {
            Flow::Value(v) => input = Some(v),
            Flow::Called | Flow::Exited => return,
            Flow::Push(t) => sys.kernel.tasks.push(t),
        }
    }
}

/// Handles a flow from outside the engine (a native function that may start tasks).
pub fn continue_with(sys: &mut System, cpu: &mut Cpu, flow: Flow) {
    match flow {
        Flow::Value(v) => run(sys, cpu, Some(v)),
        Flow::Called | Flow::Exited => {}
        Flow::Push(t) => {
            sys.kernel.tasks.push(t);
            run(sys, cpu, None);
        }
    }
}

/// One step of `task`. A task that is not finished pushes itself back before returning.
fn step(sys: &mut System, cpu: &mut Cpu, task: Task, input: Option<u32>) -> Flow {
    match task {
        Task::ReturnTo { ra } => {
            cpu.r[reg::V0] = input.unwrap_or(0);
            cpu.jump(ra);
            Flow::Exited
        }
        Task::Exc(t) => exc::step(sys, cpu, t, input),
        Task::Deliver { class, spec, next } => funcs::deliver_step(sys, cpu, class, spec, next),
        Task::IrqTail { ack, exit } => {
            if ack != 0 {
                sys.irq.ack(!ack);
            }
            if exit { exc::return_from_exception(sys, cpu) } else { Flow::Value(0) }
        }
        Task::SyscallTail => exc::return_from_exception(sys, cpu),
        Task::AfterUnresolved => exc::return_from_exception(sys, cpu),
    }
}

/// Records a call to an unimplemented function (each logged once).
pub(crate) fn missing(sys: &mut System, table: u32, n: u32) {
    let key = table << 12 | n;
    if let Some(e) = sys.kernel.missing.iter_mut().find(|e| e.0 == key) {
        e.1 += 1;
    } else {
        sys.kernel.missing.push((key, 1));
        let t = ["A", "B", "C"].get(table as usize).copied().unwrap_or("?");
        sys.tty.push_str(&format!("[fig] kernel: {t}({n:02X}h) not implemented\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The early card IRQ patch (psx-spx "Patches", as Final Fantasy VII and Metal Gear Solid
    /// run it) finds the handler from C(06h)+70h/+74h and writes at +28h: inside the decoy.
    #[test]
    fn the_patch_decoys_take_the_early_card_irq_patch() {
        let mut sys = System::new();
        install_patch_decoys(&mut sys);
        let c06 = rd32(&sys, C_TABLE + 6 * 4);
        assert_eq!(c06, C06_DECOY);
        let (w70, w74) = (rd32(&sys, c06 + 0x70), rd32(&sys, c06 + 0x74));
        let early = ((w70 & 0xFFFF) << 16) + (w74 & 0xFFFF);
        assert_eq!(early, EARLY_CARD_DECOY);
        assert!(early + 0x28 + 0x40 <= EARLY_CARD_DECOY + 0x100, "the copied words stay in the decoy");
        assert_eq!(rd32(&sys, c06 + 0x28), 0xAF41_0004, "Metal Gear Solid's verify sees the original body");
        // The jump to the real C(06h): lui/ori k0, jr k0.
        let target = (rd32(&sys, c06) & 0xFFFF) << 16 | (rd32(&sys, c06 + 4) & 0xFFFF);
        assert_eq!(target, c_tramp(6));
    }

    /// psx-spx's set_conf_without_realloc, as Metal Gear Solid runs it: GetConf's first two
    /// opcodes name boot_cnf_values, and GetConf returns what the patch wrote there.
    #[test]
    fn the_getconf_stub_takes_set_conf_without_realloc() {
        let mut sys = System::new();
        sys.kernel.tcb_count = 4;
        sys.kernel.evcb_count = 16;
        sys.kernel.stack_top = 0x801F_FF00;
        install_patch_decoys(&mut sys);
        let f = rd32(&sys, A_TABLE + 0x9D * 4);
        let msw = rd32(&sys, f) & 0xFFFF;
        let lsw = (rd32(&sys, f + 4) & 0xFFFF) as u16 as i16 as i32;
        let at = ((msw << 16) as i32 - 8 + lsw) as u32;
        assert_eq!(at, CONF_VALUES);
        assert_eq!([rd32(&sys, at), rd32(&sys, at + 4), rd32(&sys, at + 8)], [4, 16, 0x801F_FF00]);
    }

    #[test]
    fn the_kernel_follows_a_game_s_own_pcb_and_tcbs() {
        // Metal Gear Solid points 80000108h at its own PCB and 80000110h at its own TCB array,
        // and preempts by writing that PCB: the kernel must find both through the table.
        let mut sys = System::new();
        let mut cpu = Cpu::default();
        install(&mut sys, &mut cpu, &SystemCnf::default());
        let (pcb, tcbs) = (0x8010_0000u32, 0x8010_0010u32);
        wr32(&mut sys, TABLE_OF_TABLES + 8, pcb);
        wr32(&mut sys, TABLE_OF_TABLES + 0x10, tcbs);
        wr32(&mut sys, TABLE_OF_TABLES + 0x14, 2 * 0xC0);
        wr32(&mut sys, pcb, tcbs + 0xC0);
        assert_eq!(exc::current_tcb(&sys), tcbs + 0xC0);
        assert_eq!(exc::tcb_table(&sys), (tcbs, 2));
    }
}
