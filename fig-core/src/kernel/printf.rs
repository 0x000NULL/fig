//! A(3Fh) printf (psx-spx "TTY Console"): conversions c s i d D u U o O p x X n, flags + space
//! - # 0, width and precision (digits or `*`), and the h/l/L sizes (h sign-extends 16 bits, as
//! psx-spx notes). Arguments come from A1-A3, then the stack from [SP+10h].

use super::*;

pub fn format(sys: &mut System, cpu: &Cpu) -> Vec<u8> {
    let fmt = rd_str(sys, cpu.r[reg::A0], 0x1_0000);
    let mut next_arg = 1usize;
    let mut take = |sys: &System| {
        let i = next_arg;
        next_arg += 1;
        if i < 4 { cpu.r[reg::A0 + i] } else { rd32(sys, cpu.r[reg::SP].wrapping_add(0x10 + 4 * (i as u32 - 4))) }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != b'%' {
            out.push(c);
            continue;
        }
        // Prefixes in any order (psx-spx lists them without one; hardware takes "%2-d"): flags,
        // a width (first digit 1-9, or `*`), `.` and a precision, sizes h/l/L.
        let (mut plus, mut space, mut left, mut alt, mut zero, mut half) = (false, false, false, false, false, false);
        let mut width: Option<usize> = None;
        let mut prec: Option<usize> = None;
        while i < fmt.len() {
            match fmt[i] {
                b'+' => plus = true,
                b' ' => space = true,
                b'-' => left = true,
                b'#' => alt = true,
                b'0' => zero = true,
                b'h' => half = true,
                b'l' | b'L' => half = false,
                b'*' => {
                    let w = take(sys) as i32;
                    if w < 0 {
                        left = true;
                    }
                    width = Some(w.unsigned_abs() as usize);
                }
                b'1'..=b'9' => {
                    let mut w = 0;
                    while i < fmt.len() && fmt[i].is_ascii_digit() {
                        w = w * 10 + (fmt[i] - b'0') as usize;
                        i += 1;
                    }
                    width = Some(w);
                    continue;
                }
                b'.' => {
                    i += 1;
                    if i < fmt.len() && fmt[i] == b'*' {
                        prec = Some(take(sys) as i32 as usize);
                        i += 1;
                    } else {
                        let mut p = 0;
                        while i < fmt.len() && fmt[i].is_ascii_digit() {
                            p = p * 10 + (fmt[i] - b'0') as usize;
                            i += 1;
                        }
                        prec = Some(p);
                    }
                    continue;
                }
                _ => break,
            }
            i += 1;
        }
        let Some(&conv) = fmt.get(i) else { break };
        i += 1;
        let mut body: Vec<u8>;
        let mut sign: &[u8] = b"";
        let mut prefix: &[u8] = b"";
        let mut numeric = true;
        match conv {
            b'%' => {
                out.push(b'%');
                continue;
            }
            b'c' => {
                body = vec![take(sys) as u8];
                numeric = false;
            }
            b's' => {
                let p = take(sys);
                body = if p == 0 { b"<NULL>".to_vec() } else { rd_str(sys, p, 0x1_0000) };
                if let Some(p) = prec {
                    body.truncate(p);
                }
                numeric = false;
            }
            b'd' | b'i' | b'D' => {
                let mut v = take(sys) as i32;
                if half && conv != b'D' {
                    v = v as i16 as i32;
                }
                if v < 0 {
                    sign = b"-";
                } else if plus {
                    sign = b"+";
                } else if space {
                    sign = b" ";
                }
                body = v.unsigned_abs().to_string().into_bytes();
            }
            b'u' | b'U' | b'o' | b'O' | b'x' | b'X' | b'p' => {
                let mut v = take(sys);
                if half && !matches!(conv, b'U' | b'O' | b'p') {
                    v = v as i16 as i32 as u32;
                }
                body = match conv {
                    b'u' | b'U' => v.to_string(),
                    b'o' | b'O' => format!("{v:o}"),
                    b'X' => format!("{v:X}"),
                    _ => format!("{v:x}"),
                }
                .into_bytes();
                if alt {
                    match conv {
                        // As in C, and on hardware (cpu/io-access-bitwidth prints "%#10x" of 0
                        // as "0"): no prefix for zero.
                        b'x' | b'p' if body != b"0" => prefix = b"0x",
                        b'X' if body != b"0" => prefix = b"0X",
                        b'o' | b'O' if body[0] != b'0' => prefix = b"0",
                        _ => {}
                    }
                }
            }
            b'n' => {
                let p = take(sys);
                if half {
                    wr16(sys, p, out.len() as u16);
                } else {
                    wr32(sys, p, out.len() as u32);
                }
                continue;
            }
            other => {
                // Unknown conversions print as themselves.
                out.push(b'%');
                out.push(other);
                continue;
            }
        }
        if numeric && let Some(p) = prec {
            while body.len() < p {
                body.insert(0, b'0');
            }
        }
        let len = sign.len() + prefix.len() + body.len();
        let pad = width.unwrap_or(0).saturating_sub(len);
        if left {
            out.extend_from_slice(sign);
            out.extend_from_slice(prefix);
            out.extend_from_slice(&body);
            out.extend(std::iter::repeat_n(b' ', pad));
        } else if zero && numeric {
            out.extend_from_slice(sign);
            out.extend_from_slice(prefix);
            out.extend(std::iter::repeat_n(b'0', pad));
            out.extend_from_slice(&body);
        } else {
            out.extend(std::iter::repeat_n(b' ', pad));
            out.extend_from_slice(sign);
            out.extend_from_slice(prefix);
            out.extend_from_slice(&body);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(fmt: &str, args: &[u32]) -> String {
        let mut sys = System::new();
        let mut cpu = Cpu::default();
        let at = 0x8001_0000;
        for (i, b) in fmt.bytes().chain([0]).enumerate() {
            wr8(&mut sys, at + i as u32, b);
        }
        cpu.r[reg::A0] = at;
        cpu.r[reg::SP] = 0x8002_0000;
        for (i, &a) in args.iter().enumerate() {
            if i < 3 {
                cpu.r[reg::A1 + i] = a;
            } else {
                wr32(&mut sys, 0x8002_0010 + (i as u32 - 3) * 4, a);
            }
        }
        String::from_utf8(format(&mut sys, &cpu)).unwrap()
    }

    #[test]
    fn conversions_and_prefixes() {
        assert_eq!(run("%2d.%2-d|", &[5, 3]), " 5.3 |", "hardware takes '-' after the width");
        assert_eq!(run("%08x %X %#x %o", &[0xBEEF, 0xBEEF, 0x1F, 8]), "0000beef BEEF 0x1f 10");
        assert_eq!(run("[%#x][%#5x]", &[0, 0]), "[0][    0]");
        assert_eq!(run("%+d % d %d %u", &[7, 7, -7i32 as u32, -1i32 as u32]), "+7  7 -7 4294967295");
        assert_eq!(run("[%-4s][%4s][%.2s]", &[0x8001_0100, 0x8001_0100, 0x8001_0100]), "[    ][    ][]");
        assert_eq!(run("%c%c%%", &[b'o' as u32, b'k' as u32]), "ok%");
        assert_eq!(run("%d %d %d %d", &[1, 2, 3, 4]), "1 2 3 4", "the fourth argument from [SP+10h]");
        assert_eq!(run("%hd", &[0x1_FFFF]), "-1");
    }
}
