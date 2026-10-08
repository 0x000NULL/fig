//! The A, B and C functions (psx-spx "BIOS Function Summary" and the chapters it links), with
//! the documented quirks where psx-spx describes them (memcmp's off-by-one, strstr's restart,
//! strpbrk's miss value, memmove's backwards length, ...).

use super::exc::{self, TCB_EPC, TCB_REGS, current_tcb};
use super::*;

/// Returns `v` to the caller (v0, jump to RA).
fn ret(cpu: &mut Cpu, v: u32) {
    cpu.r[reg::V0] = v;
    let ra = cpu.r[reg::RA];
    cpu.jump(ra);
}

/// Runs function `n` of table `table` (0 = A, 1 = B, 2 = C) for the guest.
pub fn call(sys: &mut System, cpu: &mut Cpu, table: u32, n: u32) {
    if sys.kernel.trace {
        let t = ["A", "B", "C"][table as usize];
        sys.tty
            .push_str(&format!("[fig] {t}({n:02X}h) a0={:08x} a1={:08x} a2={:08x} ra={:08x}\n", cpu.r[4], cpu.r[5], cpu.r[6], cpu.r[31]));
    }
    let a0 = cpu.r[reg::A0];
    let a1 = cpu.r[reg::A1];
    let a2 = cpu.r[reg::A2];
    let a3 = cpu.r[reg::A3];
    let v: u32 = match (table, n) {
        // ---- A ----------------------------------------------------------------------------
        // File functions (A(00h)-A(04h) are the same as B(32h)-B(36h)).
        (0, 0x00) | (1, 0x32) => super::file::open(sys, a0, a1),
        (0, 0x01) | (1, 0x33) => super::file::lseek(sys, a0, a1, a2),
        (0, 0x02) | (1, 0x34) => super::file::read(sys, a0, a1, a2),
        (0, 0x03) | (1, 0x35) => super::file::write(sys, a0, a1, a2),
        (0, 0x04) | (1, 0x36) => super::file::close(sys, a0),
        (0, 0x0A) => {
            // todigit
            let c = a0 as u8;
            match c {
                b'0'..=b'9' => (c - b'0') as u32,
                b'a'..=b'z' => (c - b'a' + 10) as u32,
                b'A'..=b'Z' => (c - b'A' + 10) as u32,
                _ => 0x0098_967F, // psx-spx: 9,999,999 for any other 7-bit character
            }
        }
        (0, 0x0C) | (0, 0x0D) => strtol(sys, a0, a1, a2, n == 0x0D, false),
        (0, 0x0E) | (0, 0x0F) => (a0 as i32).unsigned_abs(),
        (0, 0x10) | (0, 0x11) => strtol(sys, a0, 0, 10, true, true),
        (0, 0x12) => {
            // atob: strtol(src, end, 10) with the two results exchanged.
            let tmp = 0x8000_0000 | (EXIT_STRUCT + 0x34);
            let v = strtol(sys, a0, tmp, 10, true, false);
            wr32(sys, a1, v);
            rd32(sys, tmp)
        }
        (0, 0x13) => {
            // setjmp(buf)
            let regs = [cpu.r[reg::RA], cpu.r[reg::SP], cpu.r[reg::FP]];
            for (i, r) in regs.into_iter().enumerate() {
                wr32(sys, a0 + i as u32 * 4, r);
            }
            for i in 0..8 {
                wr32(sys, a0 + 0x0C + i * 4, cpu.r[16 + i as usize]);
            }
            wr32(sys, a0 + 0x2C, cpu.r[reg::GP]);
            0
        }
        (0, 0x14) => {
            // longjmp(buf, param): "returns" from the setjmp with param.
            exc::longjmp_regs(sys, cpu, a0);
            return ret(cpu, a1);
        }
        (0, 0x15) => {
            if a0 == 0 || a1 == 0 {
                0
            } else {
                let end = a0 + rd_str(sys, a0, 0x10_0000).len() as u32;
                strcpy(sys, end, a1);
                a0
            }
        }
        (0, 0x16) => {
            if a0 == 0 || a1 == 0 {
                0
            } else {
                let end = a0 + rd_str(sys, a0, 0x10_0000).len() as u32;
                let src = rd_str(sys, a1, a2 as usize);
                for (i, &c) in src.iter().enumerate() {
                    wr8(sys, end + i as u32, c);
                }
                wr8(sys, end + src.len() as u32, 0);
                a0
            }
        }
        (0, 0x17) | (0, 0x18) => {
            let max = if n == 0x18 { a2 as usize } else { usize::MAX };
            strcmp(sys, a0, a1, max)
        }
        (0, 0x19) => {
            if a0 == 0 || a1 == 0 {
                0
            } else {
                strcpy(sys, a0, a1);
                a0
            }
        }
        (0, 0x1A) => {
            if a0 == 0 || a1 == 0 {
                0
            } else {
                let src = rd_str(sys, a1, a2 as usize);
                for i in 0..a2 {
                    let c = src.get(i as usize).copied().unwrap_or(0);
                    wr8(sys, a0 + i, c);
                }
                a0
            }
        }
        (0, 0x1B) => {
            if a0 == 0 {
                0
            } else {
                rd_str(sys, a0, 0x10_0000).len() as u32
            }
        }
        (0, 0x1C) | (0, 0x1E) | (0, 0x1D) | (0, 0x1F) => {
            if a0 == 0 {
                0
            } else {
                let s = rd_str(sys, a0, 0x10_0000);
                let c = a1 as u8;
                let pos = if c == 0 {
                    Some(s.len())
                } else if n == 0x1C || n == 0x1E {
                    s.iter().position(|&x| x == c)
                } else {
                    s.iter().rposition(|&x| x == c)
                };
                pos.map_or(0, |p| a0 + p as u32)
            }
        }
        (0, 0x20) => {
            let s = rd_str(sys, a0, 0x10_0000);
            let list = rd_str(sys, a1, 0x1000);
            match s.iter().position(|c| list.contains(c)) {
                Some(p) => a0 + p as u32,
                // psx-spx BUG: no match returns src unless src is empty.
                None if s.is_empty() => 0,
                None => a0,
            }
        }
        (0, 0x21) | (0, 0x22) => {
            let s = rd_str(sys, a0, 0x10_0000);
            let list = rd_str(sys, a1, 0x1000);
            let want_in = n == 0x21;
            s.iter().position(|c| list.contains(c) != want_in).unwrap_or(s.len()) as u32
        }
        (0, 0x24) => strstr(sys, a0, a1),
        (0, 0x25) => (a0 as u8).to_ascii_uppercase() as u32,
        (0, 0x26) => (a0 as u8).to_ascii_lowercase() as u32,
        (0, 0x27) => {
            // bcopy(src, dst, len)
            if a0 != 0 && (a2 as i32) >= 0 {
                copy_bytes(sys, a1, a0, a2);
            }
            a0
        }
        (0, 0x28) | (0, 0x2B) => {
            let (fill, len) = if n == 0x28 { (0, a1) } else { (a1 as u8, a2) };
            if a0 == 0 || (len as i32) <= 0 {
                0
            } else {
                for i in 0..len {
                    wr8(sys, a0 + i, fill);
                }
                a0
            }
        }
        (0, 0x29) | (0, 0x2D) => memcmp(sys, a0, a1, a2),
        (0, 0x2A) => {
            if a0 != 0 && (a2 as i32) >= 0 {
                copy_bytes(sys, a0, a1, a2);
            }
            a0
        }
        (0, 0x2C) => {
            // memmove: backwards when src < dst and dst >= src+len (psx-spx), and then BUGGED:
            // len+1 bytes from [src+len..src] down to [dst+len..dst].
            if a0 != 0 && (a2 as i32) >= 0 {
                if a1 < a0 && a0 >= a1.wrapping_add(a2) {
                    for i in (0..=a2).rev() {
                        let c = rd8(sys, a1 + i);
                        wr8(sys, a0 + i, c);
                    }
                } else {
                    copy_bytes(sys, a0, a1, a2);
                }
            }
            a0
        }
        (0, 0x2E) => {
            if a0 == 0 || (a2 as i32) < 0 {
                0
            } else {
                (0..a2).find(|&i| rd8(sys, a0 + i) == a1 as u8).map_or(0, |i| a0 + i)
            }
        }
        (0, 0x2F) => {
            sys.kernel.rand = sys.kernel.rand.wrapping_mul(0x41C6_4E6D).wrapping_add(0x3039);
            (sys.kernel.rand >> 16) & 0x7FFF
        }
        (0, 0x30) => {
            sys.kernel.rand = a0;
            0
        }
        (0, 0x33) => malloc(sys, a0),
        (0, 0x34) => {
            // free: "simply sets [buf-4]=[buf-4] OR 1"
            let h = rd32(sys, a0.wrapping_sub(4));
            wr32(sys, a0.wrapping_sub(4), h | 1);
            0
        }
        (0, 0x37) => {
            let size = a0.wrapping_mul(a1);
            let p = malloc(sys, size);
            if p != 0 {
                for i in 0..size {
                    wr8(sys, p + i, 0);
                }
            }
            p
        }
        (0, 0x38) => {
            if a0 == 0 {
                malloc(sys, a1)
            } else if a1 == 0 {
                let h = rd32(sys, a0.wrapping_sub(4));
                wr32(sys, a0.wrapping_sub(4), h | 1);
                0
            } else {
                let p = malloc(sys, a1);
                if p != 0 {
                    copy_bytes(sys, p, a0, a1);
                    let h = rd32(sys, a0.wrapping_sub(4));
                    wr32(sys, a0.wrapping_sub(4), h | 1);
                }
                p
            }
        }
        (0, 0x39) => {
            init_heap(sys, a0, a1);
            0
        }
        (0, 0x3A) | (0, 0x06) | (1, 0x38) => {
            sys.kernel.halted = Some(format!("exit({})", a0 as i32));
            cpu.jump(crate::bios::BOOT_RETURN);
            return;
        }
        (0, 0x3C) | (1, 0x3D) | (0, 0x09) | (1, 0x3B) => {
            putchar(sys, a0 as u8);
            a0
        }
        (0, 0x3E) | (1, 0x3F) => {
            if a0 == 0 {
                sys.tty.push_str("<NULL>");
            } else {
                for c in rd_str(sys, a0, 0x10_0000) {
                    putchar(sys, c);
                }
            }
            0
        }
        (0, 0x3F) => {
            let out = super::printf::format(sys, cpu);
            for c in out {
                putchar(sys, c);
            }
            0
        }
        (0, 0x40) => {
            system_error_unresolved(sys, cpu);
            return;
        }
        (0, 0x44) => {
            // FlushCache: invalidate the i-cache.
            cpu.icache = crate::cpu::icache::ICache::default();
            0
        }
        (0, 0x49) => {
            sys.gpu.gp0(a0);
            0
        }
        (0, 0x48) => {
            sys.gpu.gp1(a0);
            0
        }
        (0, 0x4D) => sys.gpu.status(),
        (0, 0x9D) => {
            // From boot_cnf_values in RAM, which games' patches may overwrite (kernel::CONF_VALUES).
            let conf = super::CONF_VALUES;
            let (tcb, evcb, stack) = (rd32(sys, conf), rd32(sys, conf + 4), rd32(sys, conf + 8));
            wr32(sys, a0, evcb);
            wr32(sys, a1, tcb);
            wr32(sys, a2, stack);
            0
        }
        (0, 0x9F) => {
            wr32(sys, RAM_SIZE_MB, a0);
            0
        }
        (0, 0xA1) | (0, 0x4F) | (0, 0x50) => {
            sys.kernel.halted = Some(format!("SystemError({:#x}, {:#x})", a0, a1));
            cpu.jump(crate::bios::BOOT_RETURN);
            return;
        }
        (0, 0xB4) => match a0 {
            0 => 0x2026_1007,
            1 => 3,
            2 => 0xBFC0_0108,
            5 => 2048,
            7 => 0x400,
            9 => 0x200,
            0x0C..=0x0E => 1,
            _ => 0,
        },
        (0, 0x57..=0x5A) | (0, 0x73..=0x77) | (0, 0x79..=0x7B) | (0, 0x7D) | (0, 0x7F..=0x8F) | (0, 0xB0) | (0, 0xB1) | (0, 0xB3) => 0,

        // ---- B ----------------------------------------------------------------------------
        (1, 0x00) => kmalloc(sys, a0),
        (1, 0x01) => 0,
        (1, 0x02) => {
            if a0 > 2 {
                0
            } else {
                let base = 0x1F80_1100 + a0 * 0x10;
                io_write(sys, base + 4, 0);
                io_write(sys, base + 8, a1);
                let mut mode = if a2 & 0x10 == 0 { 0x48 } else { 0x49 };
                if a2 & 1 == 0 {
                    mode |= 0x100;
                }
                if a2 & 0x1000 != 0 {
                    mode |= 0x10;
                }
                io_write(sys, base + 4, mode);
                1
            }
        }
        (1, 0x03) => {
            if a0 > 2 {
                0
            } else {
                io_read(sys, 0x1F80_1100 + a0 * 0x10) & 0xFFFF
            }
        }
        (1, 0x04) | (1, 0x05) => {
            let bit = if a0 < 3 { 1 << (4 + a0) } else { 1 };
            let m = sys.irq.mask;
            sys.irq.set_mask(if n == 0x04 { m | bit } else { m & !bit });
            if n == 0x04 { (a0 < 3) as u32 } else { 1 }
        }
        (1, 0x06) => {
            if a0 > 2 {
                0
            } else {
                io_write(sys, 0x1F80_1100 + a0 * 0x10, 0);
                1
            }
        }
        (1, 0x07) => {
            let ra = cpu.r[reg::RA];
            sys.kernel.tasks.push(Task::ReturnTo { ra });
            continue_with(sys, cpu, Flow::Push(Task::Deliver { class: a0, spec: a1, next: 0 }));
            return;
        }
        (1, 0x08) => open_event(sys, a0, a1, a2, a3),
        (1, 0x09) => {
            if let Some(e) = evcb(sys, a0) {
                wr32(sys, e + 4, 0);
            }
            1
        }
        (1, 0x0A) => {
            // WaitEvent: 0 if disabled; hangs until ready, then busy again and 1.
            match evcb(sys, a0) {
                Some(e) => match rd32(sys, e + 4) {
                    0x4000 => {
                        wr32(sys, e + 4, 0x2000);
                        1
                    }
                    0x2000 => {
                        // Spin on this trampoline: IRQs can deliver the event meanwhile.
                        cpu.jump(cpu.cur_pc());
                        return;
                    }
                    _ => 0,
                },
                None => 0,
            }
        }
        (1, 0x0B) => match evcb(sys, a0) {
            Some(e) if rd32(sys, e + 4) == 0x4000 => {
                wr32(sys, e + 4, 0x2000);
                1
            }
            _ => 0,
        },
        (1, 0x0C) | (1, 0x0D) => {
            if let Some(e) = evcb(sys, a0)
                && rd32(sys, e + 4) != 0
            {
                wr32(sys, e + 4, if n == 0x0C { 0x2000 } else { 0x1000 });
            }
            1
        }
        (1, 0x0E) => open_th(sys, a0, a1, a2),
        (1, 0x0F) => {
            if let Some(t) = tcb(sys, a0) {
                wr32(sys, t, 0x1000);
            }
            1
        }
        (1, 0x10) => {
            // ChangeTh: SYS(03h) with the new TCB, the way the kernel does it.
            match tcb(sys, a0) {
                Some(t) => {
                    fake_syscall(sys, cpu, 3, t);
                    return;
                }
                None => 0xFFFF_FFFF,
            }
        }
        // A(72h) _96_remove: psx-spx, "does NOT work due to SysDeqIntRP bug".
        (0, 0x72) | (0, 0x56) => 0,
        (1, 0x12) => super::pad::init(sys, a0, a1, a2, a3),
        (1, 0x13) => super::pad::start(sys),
        (1, 0x14) => super::pad::stop(sys),
        (1, 0x15) => super::pad::init_old(sys, a0, a1),
        (1, 0x16) => super::pad::dr(sys),
        (1, 0x4A) | (1, 0x4B) | (1, 0x4C) => {
            // Card setup: InitCARD2's pad_enable, StartCARD2 / StopCARD2 (the card I/O itself
            // comes with the bu: device).
            match n {
                0x4A => sys.kernel.pad.enabled = a0 != 0,
                0x4B => {
                    super::pad::start(sys);
                }
                _ => {}
            }
            1
        }
        // Memory cards (card.rs).
        (0, 0x55) | (0, 0x70) => super::card::bu_init(sys),
        (0, 0xAB) | (1, 0x4D) => super::card::info(sys, a0),
        (0, 0xAC) => super::card::load(sys, a0),
        (0, 0xAD) => super::card::set_auto(sys, a0),
        (0, 0xAF) => super::card::write_test(sys, a0),
        (0, 0xA7..=0xAA) | (0, 0xAE) => 0, // bufs_cb_0..4: the driver's own callbacks
        (1, 0x4E) => super::card::rw(sys, a0, a1, a2, true),
        (1, 0x4F) => super::card::rw(sys, a0, a1, a2, false),
        (1, 0x50) => super::card::new_card(sys),
        (1, 0x58) => super::card::chan(sys),
        (1, 0x5C) => super::card::status(sys, a0, false),
        (1, 0x5D) => super::card::status(sys, a0, true),
        (2, 0x1A) => super::card::set_find_mode(sys, a0),
        (2, 0x1D) => super::card::find_mode(sys),
        (1, 0x41) => {
            let name = rd_str(sys, a0, 128);
            super::card::format(sys, &name)
        }
        (1, 0x42) => {
            let name = rd_str(sys, a0, 128);
            if sys.kernel.trace {
                let line = format!(
                    "[fig] firstfile {}
",
                    String::from_utf8_lossy(&name)
                );
                sys.tty.push_str(&line);
            }
            if super::card::is_card_device(&name) { super::card::first_file(sys, &name, a1) } else { 0 }
        }
        (1, 0x43) => super::card::next_file(sys, a0),
        (1, 0x44) => {
            let (old, new) = (rd_str(sys, a0, 128), rd_str(sys, a1, 128));
            super::card::rename(sys, &old, &new)
        }
        (1, 0x45) | (1, 0x46) => {
            let name = rd_str(sys, a0, 128);
            super::card::erase(sys, &name, n == 0x46)
        }
        (1, 0x54) => super::file::errno(sys, None),
        (1, 0x55) => super::file::errno(sys, Some(a0)),
        (1, 0x51) => super::krom::raw_add(a0),
        (1, 0x53) => super::krom::offset(a0),
        (1, 0x5B) => {
            // ChangeClearPAD: stores the flag, returns nothing useful (psx-spx).
            sys.kernel.clear_pad = a0 != 0;
            0
        }
        (1, 0x17) => {
            exc::return_from_exception(sys, cpu);
            return;
        }
        (1, 0x18) => reset_entry_int(sys),
        (1, 0x19) => {
            wr32(sys, 0x8000_0000 | (EXIT_STRUCT + 0x30), a0);
            0
        }
        (1, 0x20) => {
            let (base, count) = exc::evcb_table(sys);
            for i in 0..count {
                let e = base + i * 0x1C;
                if rd32(sys, e) == a0 && rd32(sys, e + 8) == a1 && rd32(sys, e + 4) == 0x4000 && rd32(sys, e + 12) == 0x2000 {
                    wr32(sys, e + 4, 0x2000);
                }
            }
            0
        }
        (1, 0x56) => 0x8000_0000 | C_TABLE,
        (1, 0x57) => 0x8000_0000 | B_TABLE,
        (1, 0x11) | (1, 0x24..=0x29) | (1, 0x2C..=0x31) => {
            cpu.jump(0);
            return;
        }

        // ---- C ----------------------------------------------------------------------------
        (2, 0x00) | (2, 0x01) | (2, 0x0C) | (2, 0x07) | (2, 0x09) | (2, 0x1C) | (2, 0x12) | (2, 0x13) => 0,
        (2, 0x02) => {
            exc::enqueue(sys, a0, a1);
            0
        }
        (2, 0x03) => {
            exc::dequeue(sys, a0, a1);
            0
        }
        (2, 0x04) => {
            let (base, count) = exc::evcb_table(sys);
            (0..count).find(|&i| rd32(sys, base + i * 0x1C + 4) == 0).unwrap_or(0xFFFF_FFFF)
        }
        (2, 0x05) => {
            let (base, count) = exc::tcb_table(sys);
            (0..count).find(|&i| rd32(sys, base + i * 0xC0) == 0x1000).unwrap_or(0xFFFF_FFFF)
        }
        (2, 0x06) => {
            // ExceptionHandler called directly: enter as from the vector.
            exc::entry(sys, cpu);
            return;
        }
        (2, 0x08) => 0,
        (2, 0x0A) => {
            let t = (a0 & 3) as usize;
            let old = sys.kernel.clear_rcnt[t] as u32;
            sys.kernel.clear_rcnt[t] = a1 != 0;
            old
        }
        (2, 0x0D) => {
            if a0 < 11 {
                if a1 != 0 {
                    sys.kernel.auto_ack |= 1 << a0;
                } else {
                    sys.kernel.auto_ack &= !(1 << a0);
                }
            }
            0
        }
        (2, 0x0E..=0x11) | (2, 0x14) => 0,
        (2, 0x1E..) => {
            cpu.jump(0);
            return;
        }
        _ => {
            missing(sys, table, n);
            0
        }
    };
    ret(cpu, v);
}

/// Raises a syscall exception from the function's return address (EPC = RA - 4, so the
/// kernel's EPC+4 lands on RA), as the kernel's own wrappers do with a syscall opcode.
fn fake_syscall(sys: &mut System, cpu: &mut Cpu, a0: u32, a1: u32) {
    cpu.r[reg::A0] = a0;
    cpu.r[reg::A1] = a1;
    let ra = cpu.r[reg::RA];
    cpu.cop0.enter(crate::cpu::cop0::Exc::Syscall, ra.wrapping_sub(4), false, false, 0);
    exc::entry(sys, cpu);
}

/// A(40h) SystemErrorUnresolvedException, the default: the machine stops (psx-spx: the BIOS
/// shows an error and locks up). Fig logs the exception and halts.
pub fn system_error_unresolved(sys: &mut System, cpu: &mut Cpu) -> Flow {
    let tcb = current_tcb(sys);
    let cause = rd32(sys, tcb + exc::TCB_CAUSE);
    let epc = rd32(sys, tcb + TCB_EPC);
    let msg = format!("unresolved exception {:#x} (cause {cause:08x}) at {epc:08x}", (cause >> 2) & 0x1F);
    sys.tty.push_str(&format!("[fig] {msg}\n"));
    sys.kernel.halted = Some(msg);
    sys.kernel.tasks.clear();
    cpu.jump(crate::bios::BOOT_RETURN);
    Flow::Exited
}

/// B(18h) ResetEntryInt: the default Exit structure (ReturnFromException, the exception
/// stacktop minus 4, zeroes), made current; returns its address.
pub fn reset_entry_int(sys: &mut System) -> u32 {
    let s = 0x8000_0000 | EXIT_STRUCT;
    wr32(sys, s, b_tramp(0x17));
    wr32(sys, s + 4, (0x8000_0000 | EXC_STACK_TOP) - 4);
    for i in 2..12 {
        wr32(sys, s + i * 4, 0);
    }
    wr32(sys, 0x8000_0000 | (EXIT_STRUCT + 0x30), s);
    s
}

fn putchar(sys: &mut System, c: u8) {
    // putchar expands TAB to spaces up to the next multiple of 8, LF to CR LF; the log keeps
    // LF only.
    match c {
        b'\t' => {
            let col = sys.tty.len() - sys.tty.rfind('\n').map_or(0, |p| p + 1);
            for _ in 0..(8 - col % 8) {
                sys.tty.push(' ');
            }
        }
        b'\r' => {}
        c => sys.tty.push(c as char),
    }
}

fn io_write(sys: &mut System, addr: u32, v: u32) {
    let _ = crate::cpu::Bus::write(sys, addr, v, crate::cpu::Size::Word);
}

fn io_read(sys: &mut System, addr: u32) -> u32 {
    crate::cpu::Bus::read(sys, addr, crate::cpu::Size::Word).unwrap_or(0)
}

fn strcpy(sys: &mut System, dst: u32, src: u32) {
    let s = rd_str(sys, src, 0x10_0000);
    for (i, &c) in s.iter().enumerate() {
        wr8(sys, dst + i as u32, c);
    }
    wr8(sys, dst + s.len() as u32, 0);
}

fn copy_bytes(sys: &mut System, dst: u32, src: u32, len: u32) {
    for i in 0..len {
        let c = rd8(sys, src + i);
        wr8(sys, dst + i, c);
    }
}

fn strcmp(sys: &System, a: u32, b: u32, max: usize) -> u32 {
    match (a, b) {
        (0, 0) => return 0,
        (0, _) => return 0xFFFF_FFFF,
        (_, 0) => return 1,
        _ => {}
    }
    for i in 0..max as u32 {
        let x = rd8(sys, a + i) as i8 as i32;
        let y = rd8(sys, b + i) as i8 as i32;
        if x != y {
            return (x - y) as u32;
        }
        if x == 0 {
            return 0;
        }
    }
    0
}

/// memcmp / bcmp, with psx-spx's bug: the difference of the bytes after the first mismatch.
fn memcmp(sys: &System, a: u32, b: u32, len: u32) -> u32 {
    if a == 0 || b == 0 {
        return 0;
    }
    for i in 0..len {
        if rd8(sys, a + i) != rd8(sys, b + i) {
            return (rd8(sys, a + i + 1) as i32 - rd8(sys, b + i + 1) as i32) as u32;
        }
    }
    0
}

/// strstr with psx-spx's bug: after a partial match it continues at the current position.
fn strstr(sys: &System, s: u32, sub: u32) -> u32 {
    let hay = rd_str(sys, s, 0x10_0000);
    let needle = rd_str(sys, sub, 0x1000);
    if needle.is_empty() {
        return s;
    }
    let mut i = 0;
    while i < hay.len() {
        let mut j = 0;
        let start = i;
        while i < hay.len() && j < needle.len() && hay[i] == needle[j] {
            i += 1;
            j += 1;
        }
        if j == needle.len() {
            return s + start as u32;
        }
        if j == 0 {
            i += 1;
        }
    }
    0
}

/// strtol / strtoul / atoi (psx-spx "Number/String/Character Conversion"): blanks 09h-0Dh and
/// 20h skipped; a "-" sign (strtol, atoi; "+" ends the string); the prefixes "0b", "0x" and "o"
/// override the base (so bases above 11 misread such strings, as on hardware); a base outside
/// 2..36 means 10; atoi additionally treats a leading "0" as octal. The end address goes to
/// `end_ptr` when it is nonzero; a null `src` returns 0 and leaves it alone.
fn strtol(sys: &mut System, src: u32, end_ptr: u32, base: u32, signed: bool, atoi: bool) -> u32 {
    if src == 0 {
        return 0;
    }
    let s = rd_str(sys, src, 0x1000);
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    while matches!(at(i), 0x09..=0x0D | 0x20) {
        i += 1;
    }
    let mut neg = false;
    if signed && at(i) == b'-' {
        neg = true;
        i += 1;
    }
    let mut base = if (2..=36).contains(&base) { base } else { 10 };
    if at(i) == b'0' && at(i + 1) | 0x20 == b'b' {
        base = 2;
        i += 2;
    } else if at(i) == b'0' && at(i + 1) | 0x20 == b'x' {
        base = 16;
        i += 2;
    } else if at(i) | 0x20 == b'o' {
        base = 8;
        i += 1;
    } else if atoi && at(i) == b'0' {
        base = 8;
    }
    let mut v: u32 = 0;
    loop {
        let d = match at(i) {
            c @ b'0'..=b'9' => (c - b'0') as u32,
            c @ b'a'..=b'z' => (c - b'a' + 10) as u32,
            c @ b'A'..=b'Z' => (c - b'A' + 10) as u32,
            _ => break,
        };
        if d >= base {
            break;
        }
        v = v.wrapping_mul(base).wrapping_add(d);
        i += 1;
    }
    if end_ptr != 0 {
        wr32(sys, end_ptr, src + i as u32);
    }
    if neg { v.wrapping_neg() } else { v }
}

// ---- heap -----------------------------------------------------------------------------------
//
// Fig's own allocator over the InitHeap region: each block is a 4-byte header (size in bytes,
// bit 0 = free) followed by the data; free() sets bit 0 as psx-spx describes.

fn init_heap(sys: &mut System, addr: u32, size: u32) {
    let start = (addr + 3) & !3;
    let end = (addr + size) & !3;
    sys.kernel.heap_start = start;
    sys.kernel.heap_end = end;
    if end > start + 4 {
        wr32(sys, start, (end - start - 4) | 1);
    }
}

fn malloc(sys: &mut System, size: u32) -> u32 {
    let want = (size + 3) & !3;
    let (start, end) = (sys.kernel.heap_start, sys.kernel.heap_end);
    let mut p = start;
    while p + 4 <= end {
        let h = rd32(sys, p);
        let len = h & !3;
        if len == 0 && h & 1 == 0 {
            break;
        }
        if h & 1 != 0 {
            // Merge following free blocks.
            let mut total = len;
            let mut q = p + 4 + len;
            while q + 4 <= end {
                let hq = rd32(sys, q);
                if hq & 1 == 0 {
                    break;
                }
                total += 4 + (hq & !3);
                q = p + 4 + total;
            }
            if total >= want {
                if total >= want + 8 {
                    wr32(sys, p + 4 + want, (total - want - 4) | 1);
                    wr32(sys, p, want);
                } else {
                    wr32(sys, p, total);
                }
                return p + 4;
            }
            wr32(sys, p, total | 1);
            p += 4 + total;
        } else {
            p += 4 + len;
        }
    }
    0
}

fn kmalloc(sys: &mut System, size: u32) -> u32 {
    let a = sys.kernel_kmem_next();
    let next = (a + size + 3) & !3;
    if next > KMEM + KMEM_SIZE {
        return 0;
    }
    sys.kernel.set_kmem_next(next);
    0x8000_0000 | a
}

impl System {
    fn kernel_kmem_next(&self) -> u32 {
        self.kernel.kmem_next()
    }
}

impl Kernel {
    pub(super) fn kmem_next(&self) -> u32 {
        self.kmem_next
    }
    pub(super) fn set_kmem_next(&mut self, v: u32) {
        self.kmem_next = v;
    }
}

// ---- events and threads ---------------------------------------------------------------------

fn evcb(sys: &System, handle: u32) -> Option<u32> {
    let i = handle & 0xFFFF;
    let (base, count) = exc::evcb_table(sys);
    (handle >> 24 == 0xF1 && i < count).then(|| base + i * 0x1C)
}

fn tcb(sys: &System, handle: u32) -> Option<u32> {
    let i = handle & 0xFFFF;
    let (base, count) = exc::tcb_table(sys);
    (handle >> 24 == 0xFF && i < count).then(|| base + i * 0xC0)
}

fn open_event(sys: &mut System, class: u32, spec: u32, mode: u32, func: u32) -> u32 {
    let (base, count) = exc::evcb_table(sys);
    for i in 0..count {
        let e = base + i * 0x1C;
        if rd32(sys, e + 4) == 0 {
            wr32(sys, e, class);
            wr32(sys, e + 4, 0x1000);
            wr32(sys, e + 8, spec);
            wr32(sys, e + 12, mode);
            wr32(sys, e + 16, func);
            return 0xF100_0000 | i;
        }
    }
    0xFFFF_FFFF
}

fn open_th(sys: &mut System, pc: u32, sp: u32, gp: u32) -> u32 {
    let (base, count) = exc::tcb_table(sys);
    for i in 0..count {
        let t = base + i * 0xC0;
        if rd32(sys, t) == 0x1000 {
            wr32(sys, t, 0x4000);
            wr32(sys, t + 4, 0x1000);
            wr32(sys, t + TCB_EPC, pc);
            wr32(sys, t + TCB_REGS + 28 * 4, gp);
            wr32(sys, t + TCB_REGS + 29 * 4, sp);
            wr32(sys, t + TCB_REGS + 30 * 4, sp);
            return 0xFF00_0000 | i;
        }
    }
    0xFFFF_FFFF
}

/// One step of DeliverEvent from EvCB `next`: ready events get marked, callback events run
/// their function (a guest call; scanning resumes after it).
pub fn deliver_step(sys: &mut System, cpu: &mut Cpu, class: u32, spec: u32, next: u32) -> Flow {
    let (base, count) = exc::evcb_table(sys);
    for i in next..count {
        let e = base + i * 0x1C;
        if rd32(sys, e + 4) != 0x2000 || rd32(sys, e) != class || rd32(sys, e + 8) != spec {
            continue;
        }
        match rd32(sys, e + 12) {
            0x2000 => wr32(sys, e + 4, 0x4000),
            0x1000 => {
                let f = rd32(sys, e + 16);
                if f != 0 {
                    sys.kernel.tasks.push(Task::Deliver { class, spec, next: i + 1 });
                    return call_guest(cpu, f, &[], None);
                }
            }
            _ => {}
        }
    }
    Flow::Value(1)
}
