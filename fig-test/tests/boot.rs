//! M0 exit on real test programs (FIG_TESTS_DIR): a PS-X EXE from ps1-tests direct-boots to its
//! entry point with Exec's register state, its text loaded byte for byte.
//!
//! The entry PCs are pinned from each file's header (read once with a hex dump), so the header
//! parser is checked against something other than itself.

use fig_core::bios::BOOT_RETURN;
use fig_core::cnf::DEFAULT_STACK;
use fig_core::cpu::reg;

fn check(rel: &str, pc: u32, text_size: u32) {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping {rel}");
        return;
    };
    let path = dir.join(rel);
    let file = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e} (run scripts/fetch-tests.ps1)", path.display()));
    let psx = fig_test::open(&path).unwrap();
    let c = &psx.cpu;
    assert_eq!((c.pc, c.next_pc), (pc, pc + 4), "{rel}: PC at the entry point");
    assert_eq!(c.r[reg::GP], 0, "{rel}: GP from the header (0)");
    assert_eq!((c.r[reg::SP], c.r[reg::FP]), (DEFAULT_STACK, DEFAULT_STACK), "{rel}: stack base 0 -> default stacktop");
    assert_eq!((c.r[reg::A0], c.r[reg::A1], c.r[reg::RA]), (1, 0, BOOT_RETURN), "{rel}: Exec(header, 1, 0)");
    let others = (1..32).filter(|&r| ![reg::GP, reg::SP, reg::FP, reg::A0, reg::A1, reg::RA].contains(&r));
    assert!(others.map(|r| c.r[r]).all(|v| v == 0), "{rel}: the other registers zero");
    assert_eq!(c.r[0], 0);
    let b = psx.boot.as_ref().unwrap();
    assert_eq!((b.header.t_addr, b.header.t_size), (0x8001_0000, text_size), "{rel}: text");
    let n = text_size as usize;
    assert_eq!(&psx.sys.mem.ram[0x1_0000..0x1_0000 + n], &file[0x800..0x800 + n], "{rel}: text loaded at 80010000h");
}

/// M7 (PAL): in PAL video mode, one `run_frame` is one 314-line frame, VBlank to VBlank.
#[test]
fn a_pal_frame_is_one_run_frame() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut psx = fig_test::open(&root.join("tests/roms/bin/hello.exe")).unwrap();
    for pal in [false, true, false] {
        psx.sys.gpu.gp1(0x0800_0000 | (pal as u32) << 3);
        psx.run_frame(); // the frame the mode changed in
        // A frame ends on the instruction that crosses VBlank: a few cycles over, never a line.
        assert_eq!(psx.pal(), pal);
        let want = if pal { fig_core::CYCLES_PER_FRAME_PAL } else { fig_core::CYCLES_PER_FRAME };
        for _ in 0..3 {
            let before = psx.cycles();
            psx.run_frame();
            let got = psx.cycles() - before;
            assert!(got.abs_diff(want) <= 64, "pal {pal}: a run_frame of {got} cycles, want {want}");
        }
    }
}

#[test]
fn cop_exe_boots_to_entry() {
    check("ps1-tests/cpu/cop/cop.exe", 0x8001_1BF8, 0x3800);
}

#[test]
fn triangle_exe_boots_to_entry() {
    check("ps1-tests/gpu/triangle/triangle.exe", 0x8001_0E94, 0x2800);
}

#[test]
fn gte_test_all_boots_to_entry() {
    check("ps1-tests/gte/test-all/test-all.exe", 0x8001_1898, 0xA_3800);
}
