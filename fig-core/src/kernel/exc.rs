//! Exceptions and IRQs (psx-spx "Interrupt/Exception Handling"): the registers saved in the
//! current TCB, the four priority chains walked in order (func1, then func2 when func1 returns
//! nonzero), unresolved exceptions delivered as F0000010h/1000h and handed to A(40h) through
//! the A table, the HookEntryInt structure, and ReturnFromException.

use super::*;
use crate::irq;

/// The default chain elements and their trampolines (`ELEM_FUNCS + k*4`).
pub const E_CDROM_DMA: u32 = 0;
pub const E_CDROM_IO: u32 = 1;
pub const E_SYSCALL: u32 = 2;
pub const E_VBLANK: u32 = 3;
pub const E_TIMER2: u32 = 4;
pub const E_TIMER1: u32 = 5;
pub const E_TIMER0: u32 = 6;
pub const E_DEFINT: u32 = 7;
/// PadCardIrq (priority 2), enqueued by StartPAD2/StartCARD2.
pub const E_PADCARD: u32 = 8;
pub const ELEM_COUNT: u32 = 9;

#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub enum Phase {
    Next,
    AfterFunc1,
    AfterFunc2,
    Finish,
    Unresolved,
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct ExcTask {
    prio: u32,
    elem: u32,
    phase: Phase,
}

/// TCB field offsets (psx-spx "Thread Control Blocks").
pub const TCB_REGS: u32 = 0x08;
pub const TCB_EPC: u32 = 0x88;
pub const TCB_HI: u32 = 0x8C;
pub const TCB_LO: u32 = 0x90;
pub const TCB_SR: u32 = 0x94;
pub const TCB_CAUSE: u32 = 0x98;

/// The current TCB, through the table of tables (psx-spx: 80000108h points to the PCB, whose
/// first word is the current TCB). Games may point it elsewhere: Metal Gear Solid installs its
/// own PCB and TCB array and preempts by writing the PCB from an interrupt handler.
pub fn current_tcb(sys: &System) -> u32 {
    rd32(sys, rd32(sys, TABLE_OF_TABLES + 8))
}

/// The TCB array (80000110h) and its entry count (80000114h / C0h).
pub fn tcb_table(sys: &System) -> (u32, u32) {
    (rd32(sys, TABLE_OF_TABLES + 0x10), rd32(sys, TABLE_OF_TABLES + 0x14) / 0xC0)
}

/// The EvCB array (80000120h) and its entry count (80000124h / 1Ch).
pub fn evcb_table(sys: &System) -> (u32, u32) {
    (rd32(sys, TABLE_OF_TABLES + 0x20), rd32(sys, TABLE_OF_TABLES + 0x24) / 0x1C)
}

pub fn element_addr(k: u32) -> u32 {
    0x8000_0000 | (ELEMENTS + k * 0x10)
}

/// C(02h) SysEnqIntRP: insert at the head of the chain.
pub fn enqueue(sys: &mut System, prio: u32, elem: u32) {
    let head = EXCB + (prio & 3) * 8;
    let first = rd32(sys, head);
    wr32(sys, elem, first);
    wr32(sys, head, elem);
}

/// C(03h) SysDeqIntRP. psx-spx: the BIOS only checks the first element properly; Fig removes
/// the element wherever it is (the bug's garbage reads are not reproducible).
pub fn dequeue(sys: &mut System, prio: u32, elem: u32) {
    let mut link = EXCB + (prio & 3) * 8;
    for _ in 0..64 {
        let cur = rd32(sys, link);
        if cur == 0 {
            return;
        }
        if cur == elem {
            let next = rd32(sys, cur);
            wr32(sys, link, next);
            return;
        }
        link = cur;
    }
}

/// The boot-time chains: prio 0 CdromDmaIrq, CdromIoIrq, SyscallException; prio 1 VblankIrq,
/// Timer2Irq, Timer1Irq, Timer0Irq; prio 3 DefInt. (CardSpecificIrq and PadCardIrq come with
/// the pad and card functions.) Elements are inserted at the head, so in reverse.
pub fn install_default_handlers(sys: &mut System) {
    for k in 0..ELEM_COUNT {
        let e = element_addr(k);
        wr32(sys, e, 0);
        wr32(sys, e + 4, 0);
        wr32(sys, e + 8, ELEM_FUNCS + k * 4);
        wr32(sys, e + 12, 0);
    }
    for (prio, k) in
        [(0, E_SYSCALL), (0, E_CDROM_IO), (0, E_CDROM_DMA), (1, E_TIMER0), (1, E_TIMER1), (1, E_TIMER2), (1, E_VBLANK), (3, E_DEFINT)]
    {
        enqueue(sys, prio, element_addr(k));
    }
}

/// The exception stub at 80000080h lands here.
pub fn entry(sys: &mut System, cpu: &mut Cpu) {
    let tcb = current_tcb(sys);
    for r in 1..32 {
        wr32(sys, tcb + TCB_REGS + r as u32 * 4, cpu.r[r]);
    }
    wr32(sys, tcb + TCB_EPC, cpu.cop0.epc);
    wr32(sys, tcb + TCB_HI, cpu.hi);
    wr32(sys, tcb + TCB_LO, cpu.lo);
    wr32(sys, tcb + TCB_SR, cpu.cop0.sr);
    wr32(sys, tcb + TCB_CAUSE, cpu.cop0.cause);
    cpu.r[reg::SP] = 0x8000_0000 | EXC_STACK_TOP;
    let first = rd32(sys, EXCB);
    sys.kernel.tasks.push(Task::Exc(ExcTask { prio: 0, elem: first, phase: Phase::Next }));
    run(sys, cpu, None);
}

/// Calls a chain function: natively for Fig's default elements, else as a guest call.
fn call_chain_fn(sys: &mut System, cpu: &mut Cpu, f: u32, arg: u32) -> Flow {
    if (ELEM_FUNCS..ELEM_FUNCS + ELEM_COUNT * 4).contains(&f) {
        element(sys, cpu, (f - ELEM_FUNCS) / 4)
    } else {
        call_guest(cpu, f, &[arg], Some(0x8000_0000 | EXC_STACK_TOP))
    }
}

pub fn step(sys: &mut System, cpu: &mut Cpu, mut t: ExcTask, input: Option<u32>) -> Flow {
    loop {
        match t.phase {
            Phase::Next => {
                if t.elem == 0 {
                    t.prio += 1;
                    if t.prio >= 4 {
                        t.phase = Phase::Finish;
                    } else {
                        t.elem = rd32(sys, EXCB + t.prio * 8);
                    }
                    continue;
                }
                let f1 = rd32(sys, t.elem + 8);
                if f1 == 0 {
                    t.elem = rd32(sys, t.elem);
                    continue;
                }
                t.phase = Phase::AfterFunc1;
                sys.kernel.tasks.push(Task::Exc(t));
                return call_chain_fn(sys, cpu, f1, 0);
            }
            Phase::AfterFunc1 => {
                let v = input.unwrap_or(0);
                let f2 = rd32(sys, t.elem + 4);
                if v != 0 && f2 != 0 {
                    t.phase = Phase::AfterFunc2;
                    sys.kernel.tasks.push(Task::Exc(t));
                    return call_chain_fn(sys, cpu, f2, v);
                }
                t.elem = rd32(sys, t.elem);
                t.phase = Phase::Next;
            }
            Phase::AfterFunc2 => {
                t.elem = rd32(sys, t.elem);
                t.phase = Phase::Next;
            }
            Phase::Finish => {
                let cause = rd32(sys, current_tcb(sys) + TCB_CAUSE);
                if (cause >> 2) & 0x1F == 0 {
                    return hook(sys, cpu);
                }
                // Neither an IRQ nor a handled syscall: unresolved.
                t.phase = Phase::Unresolved;
                sys.kernel.tasks.push(Task::Exc(t));
                return Flow::Push(Task::Deliver { class: 0xF000_0010, spec: 0x1000, next: 0 });
            }
            Phase::Unresolved => {
                let f = rd32(sys, A_TABLE + 0x40 * 4);
                if f == a_tramp(0x40) {
                    return super::funcs::system_error_unresolved(sys, cpu);
                }
                // The exception's own task is done; ReturnFromException follows A(40h).
                sys.kernel.tasks.push(Task::AfterUnresolved);
                return call_guest(cpu, f, &[], Some(0x8000_0000 | EXC_STACK_TOP));
            }
        }
    }
}

/// End of IRQ processing: jump to the HookEntryInt structure (default: ReturnFromException).
fn hook(sys: &mut System, cpu: &mut Cpu) -> Flow {
    let s = sys.kernel_hook();
    let ra = rd32(sys, s);
    if ra == b_tramp(0x17) || ra == 0 {
        return return_from_exception(sys, cpu);
    }
    drop_exception_tasks(sys);
    longjmp_regs(sys, cpu, s);
    cpu.r[reg::V0] = 1;
    cpu.jump(ra);
    Flow::Exited
}

/// Restores RA, SP, FP, S0-S7 and GP from a setjmp structure.
pub fn longjmp_regs(sys: &System, cpu: &mut Cpu, s: u32) {
    cpu.r[reg::RA] = rd32(sys, s);
    cpu.r[reg::SP] = rd32(sys, s + 4);
    cpu.r[reg::FP] = rd32(sys, s + 8);
    for i in 0..8 {
        cpu.r[16 + i] = rd32(sys, s + 0x0C + i as u32 * 4);
    }
    cpu.r[reg::GP] = rd32(sys, s + 0x2C);
}

/// Removes the tasks of the innermost exception (everything above and including it).
fn drop_exception_tasks(sys: &mut System) {
    if let Some(i) = sys.kernel.tasks.iter().rposition(|t| matches!(t, Task::Exc(_) | Task::AfterUnresolved)) {
        sys.kernel.tasks.truncate(i);
    }
}

/// B(17h) ReturnFromException: R1-R31 (not K0), HI, LO and SR from the current TCB, then RFE
/// and a jump to the saved EPC.
pub fn return_from_exception(sys: &mut System, cpu: &mut Cpu) -> Flow {
    drop_exception_tasks(sys);
    let tcb = current_tcb(sys);
    for r in 1..32 {
        if r != reg::K0 {
            cpu.r[r] = rd32(sys, tcb + TCB_REGS + r as u32 * 4);
        }
    }
    let epc = rd32(sys, tcb + TCB_EPC);
    cpu.r[reg::K0] = epc;
    cpu.hi = rd32(sys, tcb + TCB_HI);
    cpu.lo = rd32(sys, tcb + TCB_LO);
    cpu.cop0.sr = rd32(sys, tcb + TCB_SR);
    cpu.cop0.rfe();
    cpu.jump(epc);
    Flow::Exited
}

/// IRQ bit -> default-handler event class (psx-spx "Event Summary": TMR2 shares TMR1's class,
/// SIO is IRQ8 -> F000000Bh).
const DEFINT_CLASS: [u32; 11] = [1, 2, 3, 4, 5, 6, 6, 8, 0xB, 9, 0xA];

/// A default chain element's func1. Follow-up work is pushed as tasks; the value returned goes
/// to the topmost task (the chain itself when nothing was pushed).
pub fn element(sys: &mut System, cpu: &mut Cpu, k: u32) -> Flow {
    let pending = sys.irq.stat & sys.irq.mask;
    match k {
        E_SYSCALL => syscall(sys, cpu),
        E_VBLANK | E_TIMER2 | E_TIMER1 | E_TIMER0 => {
            let (bit, t) = match k {
                E_VBLANK => (irq::VBLANK, 3),
                E_TIMER0 => (irq::TMR0, 0),
                E_TIMER1 => (irq::TMR1, 1),
                _ => (irq::TMR2, 2),
            };
            if pending & (1 << bit) == 0 {
                return Flow::Value(0);
            }
            let clear = sys.kernel.clear_rcnt[t];
            sys.kernel.tasks.push(Task::IrqTail { ack: if clear { 1 << bit } else { 0 }, exit: clear });
            Flow::Push(Task::Deliver { class: 0xF200_0000 + t as u32, spec: 2, next: 0 })
        }
        E_DEFINT => {
            let ack = pending & sys.kernel.auto_ack;
            sys.kernel.tasks.push(Task::IrqTail { ack, exit: false });
            for n in (0..11).rev() {
                if pending & (1 << n) != 0 {
                    sys.kernel.tasks.push(Task::Deliver { class: 0xF000_0000 | DEFINT_CLASS[n], spec: 0x1000, next: 0 });
                }
            }
            // Handed to the first Deliver (which ignores it) or, with nothing pending, the tail.
            Flow::Value(0)
        }
        E_PADCARD => {
            let vblank = pending & (1 << irq::VBLANK) != 0;
            let v = super::pad::element(sys);
            if vblank {
                super::card::complete(sys);
            }
            Flow::Value(v)
        }
        _ => Flow::Value(0), // CD-ROM handlers: M4
    }
}

/// SyscallException: SYS(00h)-SYS(03h), else DeliverEvent(F0000010h, 4000h). Returns past the
/// syscall opcode (EPC+4).
fn syscall(sys: &mut System, cpu: &mut Cpu) -> Flow {
    let tcb = current_tcb(sys);
    let cause = rd32(sys, tcb + TCB_CAUSE);
    if (cause >> 2) & 0x1F != 8 {
        return Flow::Value(0);
    }
    let epc = rd32(sys, tcb + TCB_EPC);
    wr32(sys, tcb + TCB_EPC, epc.wrapping_add(4));
    let a0 = rd32(sys, tcb + TCB_REGS + 4 * 4);
    let sr = rd32(sys, tcb + TCB_SR);
    match a0 {
        0 => {}
        1 => {
            wr32(sys, tcb + TCB_REGS + 2 * 4, (sr & 0x404 == 0x404) as u32);
            wr32(sys, tcb + TCB_SR, sr & !0x404);
        }
        2 => wr32(sys, tcb + TCB_SR, sr | 0x404),
        3 => {
            let new = rd32(sys, tcb + TCB_REGS + 5 * 4);
            wr32(sys, tcb + TCB_REGS + 2 * 4, 1);
            let pcb = rd32(sys, TABLE_OF_TABLES + 8);
            wr32(sys, pcb, new);
        }
        _ => {
            sys.kernel.tasks.push(Task::SyscallTail);
            return Flow::Push(Task::Deliver { class: 0xF000_0010, spec: 0x4000, next: 0 });
        }
    }
    return_from_exception(sys, cpu)
}

impl System {
    /// The HookEntryInt structure in use.
    pub fn kernel_hook(&self) -> u32 {
        rd32(self, 0x8000_0000 | (EXIT_STRUCT + 0x30))
    }
}
