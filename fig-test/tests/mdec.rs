//! ps1-tests MDEC programs against their hardware results, under the tolerance gate
//! ruled on 2026-10-07 (COMPAT "MDEC"): the floors are `fig_core::mdec::gate`, and
//! each test prints what it measured so an improvement is visible.

use fig_core::mdec::gate;

/// The decoded bytes a program printed with ps1-tests' hexdump (`   1c: 41 34 33 11 `).
fn hexdump(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((off, rest)) = line.split_once(": ") else { continue };
        if off.trim().is_empty() || !off.trim().chars().all(|c| c.is_ascii_hexdigit()) || !line.starts_with(' ') {
            continue;
        }
        out.extend(rest.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()));
    }
    out
}

fn base(rel: &str) -> Option<std::path::PathBuf> {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping mdec/{rel}");
        return None;
    };
    Some(dir.join("ps1-tests/mdec").join(rel))
}

/// Runs a single-block program; returns (Fig's bytes, hardware's bytes, VRAM pixels differing,
/// the largest 5-bit channel step among them).
fn block(name: &str) -> Option<(Vec<u8>, Vec<u8>, usize, u16)> {
    let dir = base(name)?;
    let psx = fig_test::run(&dir.join(format!("{name}.exe")), 120).unwrap();
    let got = hexdump(psx.tty());
    let want = hexdump(&std::fs::read_to_string(dir.join("psx.log")).unwrap());
    assert_eq!(want.len(), got.len(), "mdec/{name}: decoded byte count (TTY: {})", psx.tty());
    let diff = fig_test::vram_diff(&psx, &fig_test::load_vram_png(&dir.join("vram.png")).unwrap());
    let step = diff.iter().map(|&(_, _, g, w)| max_step(g, w)).max().unwrap_or(0);
    Some((got, want, diff.len(), step))
}

/// The largest difference of a 5-bit channel between two 15-bit colours.
fn max_step(a: u16, b: u16) -> u16 {
    (0..3).map(|i| ((a >> (5 * i)) & 31).abs_diff((b >> (5 * i)) & 31)).max().unwrap()
}

/// psx.log's other lines come from an older build (it prints `blockSize=0x8`; the build-158
/// EXE uses 20h, so its 8-word read is 0 blocks, 10000h, and times out): only the decoded bytes
/// are compared (COMPAT "MDEC").
#[test]
fn bit4_exact() {
    let Some((got, want, vram, _)) = block("4bit") else { return };
    assert_eq!(got, want, "mdec/4bit: decoded bytes");
    assert_eq!(vram, 0, "mdec/4bit: VRAM pixels differing");
}

#[test]
fn bit8_within_one() {
    let Some((got, want, vram, step)) = block("8bit") else { return };
    let exact = got.iter().zip(&want).filter(|(g, w)| g == w).count();
    let worst = got.iter().zip(&want).map(|(g, w)| g.abs_diff(*w)).max().unwrap();
    println!("mdec/8bit: {exact}/64 bytes exact, worst {worst}; VRAM {vram} pixels differ, worst step {step}");
    assert!(worst <= 1, "mdec/8bit: a byte differs by {worst}");
    assert!(exact >= gate::BIT8_EXACT_BYTES, "mdec/8bit: {exact} bytes exact, floor {}", gate::BIT8_EXACT_BYTES);
    assert!(vram <= gate::BIT8_VRAM_DIFFERING && step <= 1, "mdec/8bit: VRAM {vram} pixels differ, worst step {step}");
}

/// Runs a frame build; compares its 320x240 picture (15-bit) or 480x240 words (24-bit) at
/// VRAM's top left, up to `width` words across.
fn frame(exe: &str, dump: &str, width: usize) -> Option<(Vec<u16>, Vec<u16>)> {
    let dir = base("frame")?;
    let psx = fig_test::run(&dir.join(exe), 300).unwrap();
    let want = fig_test::load_vram_png(&dir.join(dump)).unwrap();
    let (mut g, mut w) = (Vec::new(), Vec::new());
    for y in 0..240 {
        for x in 0..width {
            g.push(psx.sys.gpu.vram[y * 1024 + x] & 0x7FFF);
            w.push(want[y * 1024 + x] & 0x7FFF);
        }
    }
    Some((g, w))
}

fn check15(exe: &str, width: usize, floor: u32) {
    let Some((got, want)) = frame(exe, "vram-15bit.png", width) else { return };
    let exact = got.iter().zip(&want).filter(|(g, w)| g == w).count();
    let worst = got.iter().zip(&want).map(|(&g, &w)| max_step(g, w)).max().unwrap();
    let bp = (exact * 10_000 / got.len()) as u32;
    println!("mdec/frame {exe}: {exact}/{} pixels exact ({bp} bp), worst step {worst}", got.len());
    assert!(worst <= 1, "mdec/frame {exe}: a channel differs by {worst} steps");
    assert!(bp >= floor, "mdec/frame {exe}: {bp} bp exact, floor {floor}");
}

/// 24-bit pixels are bytes packed into VRAM words; the dump keeps a word's 15 bits, so a high
/// byte's bit 7 (bit 15) is not compared: a byte pair is compared as the low byte exactly and the
/// high byte's 7 bits with the difference taken modulo 128 (-64..63), so a small step across
/// 7Fh/80h counts as that step (COMPAT "MDEC").
fn check24(exe: &str, width: usize) {
    let Some((got, want)) = frame(exe, "vram-24bit.png", width) else { return };
    let mut hist = std::collections::BTreeMap::<i32, usize>::new();
    for (&g, &w) in got.iter().zip(&want) {
        let lo = (g & 0xFF) as i32 - (w & 0xFF) as i32;
        let hi = (((g >> 8) as i32 - (w >> 8) as i32) + 64).rem_euclid(128) - 64;
        *hist.entry(lo).or_default() += 1;
        *hist.entry(hi).or_default() += 1;
    }
    let total: usize = hist.values().sum();
    let within = |n: i32| hist.iter().filter(|(d, _)| d.abs() <= n).map(|(_, c)| c).sum::<usize>() as u64 * 10_000 / total as u64;
    let worst = hist.keys().map(|d| d.abs()).max().unwrap();
    let (e, w1, w3) = (within(0) as u32, within(1) as u32, within(3) as u32);
    println!("mdec/frame {exe}: bytes exact {e}, within 1 {w1}, within 3 {w3} (bp of {total}); worst {worst}");
    assert!(e >= gate::FRAME24_EXACT_BP, "mdec/frame {exe}: exact {e} bp, floor {}", gate::FRAME24_EXACT_BP);
    assert!(w1 >= gate::FRAME24_WITHIN1_BP, "mdec/frame {exe}: within 1 {w1} bp, floor {}", gate::FRAME24_WITHIN1_BP);
    assert!(w3 >= gate::FRAME24_WITHIN3_BP, "mdec/frame {exe}: within 3 {w3} bp, floor {}", gate::FRAME24_WITHIN3_BP);
    assert!(worst <= gate::FRAME24_WORST, "mdec/frame {exe}: worst {worst}, limit {}", gate::FRAME24_WORST);
}

#[test]
fn frame_15bit_dma() {
    check15("frame-15bit-dma.exe", 320, gate::FRAME15_DMA_EXACT_BP);
}

/// The PIO build never writes its last 16-pixel stripe: its reader waits for "out FIFO not
/// empty" after every word, the last one included, and hardware's FIFO is empty there too
/// (step-by-step-log ends on status 8604FFFFh). The dump is the DMA build's.
#[test]
fn frame_15bit_pio() {
    check15("frame-15bit.exe", 304, gate::FRAME15_PIO_EXACT_BP);
}

#[test]
fn frame_24bit_dma() {
    check24("frame-24bit-dma.exe", 480);
}
