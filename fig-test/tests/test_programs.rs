//! Public test programs that print their results (ps1-tests, from FIG_TESTS_DIR): each runs
//! headless and what it printed through the kernel must contain its hardware-recorded psx.log.
//!
//! The comparison rule: in both texts, a leading "% " is removed (the capture tool's prefix in
//! some logs), trailing spaces are trimmed, empty lines are dropped, and Fig's own kernel notes
//! (`[fig] ...`) are dropped from the TTY. The reference lines must then appear in the TTY as one
//! contiguous run, in order. Lines the program prints before its own banner (PSn00bSDK's
//! ResetGraph debug output) are outside that run and do not matter.

fn normalize(text: &str, drop_fig: bool) -> Vec<String> {
    text.lines()
        .map(|l| l.strip_prefix("% ").unwrap_or(l).trim_end().to_string())
        .filter(|l| !l.is_empty() && !(drop_fig && l.starts_with("[fig]")))
        .collect()
}

/// Runs `rel` for `frames` frames and checks its psx.log.
fn check(rel: &str, frames: u32) {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping {rel}");
        return;
    };
    let exe = dir.join("ps1-tests").join(rel);
    let log = exe.with_file_name("psx.log");
    let want = normalize(&std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display())), false);
    let psx = fig_test::run(&exe, frames).unwrap();
    let got = normalize(psx.tty(), true);
    let found = got.windows(want.len()).any(|w| w == want.as_slice());
    assert!(found, "{rel}: psx.log not matched\n--- want ---\n{}\n--- got ---\n{}", want.join("\n"), got.join("\n"));
    assert!(psx.sys.kernel.halted.is_none(), "{rel}: halted: {:?}", psx.sys.kernel.halted);
}

/// The one exception to the contiguous rule (agreed 2026-10-07): a psx.log
/// recorded with an older build of its program. From the log's first line to its last, the TTY
/// must hold the log in order plus exactly the `extra` lines (each once, in any position); any
/// other line, or any FAIL anywhere, fails.
fn check_stale_log(rel: &str, frames: u32, extra: &[&str]) {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping {rel}");
        return;
    };
    let exe = dir.join("ps1-tests").join(rel);
    let log = exe.with_file_name("psx.log");
    let want = normalize(&std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display())), false);
    let psx = fig_test::run(&exe, frames).unwrap();
    let got = normalize(psx.tty(), true);
    let dump = || format!("--- want ---\n{}\n--- got ---\n{}", want.join("\n"), got.join("\n"));
    assert!(!got.iter().any(|l| l.contains("FAIL")), "{rel}: a FAIL line\n{}", dump());
    let start = got.iter().position(|l| *l == want[0]).unwrap_or_else(|| panic!("{rel}: no {:?}\n{}", want[0], dump()));
    let (mut i, mut seen) = (0, Vec::new());
    for g in &got[start..] {
        if i == want.len() {
            break;
        }
        if *g == want[i] {
            i += 1;
        } else if extra.contains(&g.as_str()) && !seen.contains(g) {
            seen.push(g.clone());
        } else {
            panic!("{rel}: unexpected line {g:?}\n{}", dump());
        }
    }
    assert_eq!(i, want.len(), "{rel}: psx.log not matched\n{}", dump());
    assert_eq!(seen.len(), extra.len(), "{rel}: extra lines {seen:?}, want exactly {extra:?}\n{}", dump());
    assert!(psx.sys.kernel.halted.is_none(), "{rel}: halted: {:?}", psx.sys.kernel.halted);
}

/// otc-test's psx.log predates build-158's binary, which runs two more tests (COMPAT).
#[test]
fn dma_otc_test() {
    let extra = ["pass - testOtcBigTransfer", "pass - testOtcControlBitsAfterTransferWithChopping"];
    assert_eq!(extra.len(), 2);
    check_stale_log("dma/otc-test/otc-test.exe", 120, &extra);
}

/// spu/memory-transfer's psx.log predates build-158's binary, which runs two more tests (COMPAT;
/// stale-log rule, ruled 2026-10-07).
#[test]
fn spu_memory_transfer() {
    let extra = ["pass - testDMAWriteToRamSyncMode0", "pass - testDMAReadToRamSyncMode0"];
    assert_eq!(extra.len(), 2);
    check_stale_log("spu/memory-transfer/memory-transfer.exe", 300, &extra);
}

#[test]
fn dma_dpcr() {
    check("dma/dpcr/dpcr.exe", 300);
}

#[test]
fn cpu_cop() {
    check("cpu/cop/cop.exe", 120);
}

#[test]
fn cpu_code_in_io() {
    check("cpu/code-in-io/code-in-io.exe", 120);
}

#[test]
fn gpu_gp0_e1() {
    check("gpu/gp0-e1/gp0-e1.exe", 120);
}

#[test]
fn gpu_mask_bit() {
    check("gpu/mask-bit/mask-bit.exe", 120);
}

fn roms() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/roms")
}

/// Runs one of Fig's own EXEs (tests/roms/bin, committed; built by scripts/build-test-roms.ps1)
/// for `frames` frames. Its expected.txt lines must appear in the TTY in order (its "ok - " lines
/// may come between them), and no line may start with "FAIL".
fn own(name: &str, frames: u32) {
    let exe = roms().join("bin").join(format!("{name}.exe"));
    let expected = roms().join(name).join("expected.txt");
    let want = normalize(&std::fs::read_to_string(&expected).unwrap_or_else(|e| panic!("{}: {e}", expected.display())), false);
    let psx = fig_test::run(&exe, frames).unwrap_or_else(|e| panic!("{}: {e}", exe.display()));
    let got = normalize(psx.tty(), true);
    let fails: Vec<&String> = got.iter().filter(|l| l.starts_with("FAIL")).collect();
    assert!(fails.is_empty(), "{name}: failed checks\n{}", got.join("\n"));
    let mut rest = got.iter();
    for w in &want {
        assert!(rest.any(|g| g == w), "{name}: missing {w:?}\n--- got ---\n{}", got.join("\n"));
    }
    assert!(psx.sys.kernel.halted.is_none(), "{name}: halted: {:?}", psx.sys.kernel.halted);
}

#[test]
fn own_kernel() {
    own("kernel", 60);
}

#[test]
fn own_hello() {
    own("hello", 60);
}

/// The committed EXEs are built from the committed sources: tests/roms/bin/MANIFEST (written by
/// the build scripts) must list the SHA-1 of every source (all of tests/roms but bin/ and the
/// expected.txt files) and of every EXE, as they are now.
#[test]
fn own_roms_are_current() {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                out.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let root = roms();
    let mut all = Vec::new();
    walk(&root, &root, &mut all);
    let mut src: Vec<&String> = all.iter().filter(|p| !p.starts_with("bin/") && !p.ends_with("/expected.txt")).collect();
    let mut exe: Vec<&String> = all.iter().filter(|p| p.starts_with("bin/") && p.ends_with(".exe")).collect();
    src.sort();
    exe.sort();
    let line = |p: &String| format!("{}  {p}", sha1_smol::Sha1::from(std::fs::read(root.join(p)).unwrap()).digest());
    let want: Vec<String> = src.into_iter().chain(exe).map(line).collect();
    let manifest = std::fs::read_to_string(root.join("bin/MANIFEST")).unwrap();
    let got: Vec<&str> = manifest.lines().collect();
    assert_eq!(got, want, "tests/roms/bin is stale: rebuild with `pwsh -File scripts/build-test-roms.ps1` and commit bin/");
}

#[test]
fn normalization_rule() {
    let n = normalize("% a\n\n%b \n[fig] note\nc\n", true);
    assert_eq!(n, ["a", "%b", "c"]);
}

/// gte/test-all: the 50 register tests and 1100 command tests, expected values built in. Its
/// psx.log predates the build, whose tests.c also prints "Total tests: %d" (stale-log rule,
/// ruled 2026-10-07; COMPAT).
#[test]
fn gte_test_all() {
    let extra = ["Total tests: 1150"];
    assert_eq!(extra.len(), 1);
    check_stale_log("gte/test-all/test-all.exe", 900, &extra);
}

/// gte-fuzz with START (its "fuzz valid commands" run, seed C0FFEEh, 50 samples): the TTY must
/// hold its shipped log, gte_valid_0xc0ffee_50.log (150,625 lines), under the same rule.
#[test]
fn gte_fuzz() {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping gte-fuzz");
        return;
    };
    let exe = dir.join("ps1-tests/gte-fuzz/gte-fuzz.exe");
    let log = exe.with_file_name("gte_valid_0xc0ffee_50.log");
    let want = normalize(&std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display())), false);
    let script: fig_test::InputScript = toml::from_str("[[step]]\nat = 120\nbuttons = [\"START\"]\nframes = 4\n").unwrap();
    let mut psx = fig_test::open(&exe).unwrap();
    fig_test::run_with_input(&mut psx, &script, 4000, |_, _| {}).unwrap();
    let got = normalize(psx.tty(), true);
    let start = got.iter().position(|l| *l == want[0]).expect("gte-fuzz: no banner");
    let run = &got[start..(start + want.len()).min(got.len())];
    let first_diff = run.iter().zip(&want).position(|(g, w)| g != w);
    assert!(
        first_diff.is_none() && run.len() == want.len(),
        "gte-fuzz: line {:?} of {}: got {:?}, want {:?}",
        first_diff,
        want.len(),
        first_diff.map(|i| &run[i]),
        first_diff.map(|i| &want[i])
    );
}

/// cpu/io-access-bitwidth, compared cell by cell under the agreed rule (COMPAT): the BIOS row
/// reads Sony's first opcode and is never applicable (3 lines); EXPANSION3 (DEV1) has no device
/// and its reads are bus residue psx-spx does not model (3 lines); the 32-bit reads of the
/// 16-bit I_MASK and T0_TARGET compare their low 16 bits only, the upper half being what
/// psx-spx calls "garbage in the unused 16bits" (6 cells); the 32-bit GPUSTAT reads mask bit 31,
/// which "changes per scanline" in 240-line mode (psx-spx), so it shows which line each read
/// landed on (3 cells; ruled 2026-10-08, M7). Every other line, the headers
/// and the CRASH cells included, must match exactly.
#[test]
fn cpu_io_access_bitwidth() {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping cpu/io-access-bitwidth");
        return;
    };
    let exe = dir.join("ps1-tests/cpu/io-access-bitwidth/io-access-bitwidth.exe");
    let want = normalize(&std::fs::read_to_string(exe.with_file_name("psx.log")).unwrap(), false);
    let psx = fig_test::run(&exe, 300).unwrap();
    let got = normalize(psx.tty(), true);
    let start = got.iter().position(|l| *l == want[0]).expect("no banner");
    let got = &got[start..];
    assert!(got.len() >= want.len(), "the TTY ends early:\n{}", got.join("\n"));
    let (mut skipped, mut masked) = (0, 0);
    let mut width = 0;
    for (g, w) in got.iter().zip(&want) {
        if let Some(rest) = w.strip_prefix("Reading as ") {
            width = rest.split("bit").next().unwrap().parse::<u32>().unwrap();
        }
        if w.starts_with("BIOS ") || w.starts_with("EXPANSION3 ") {
            skipped += 1;
            continue;
        }
        let odd_line = width == 32 && w.starts_with("GPUSTAT ");
        if odd_line || (width == 32 && (w.starts_with("I_MASK ") || w.starts_with("T0_TARGET "))) {
            let keep = if odd_line { 0x7FFF_FFFF } else { 0xFFFF };
            let cells = |l: &str| {
                l.split_whitespace().skip(2).map(|c| u32::from_str_radix(c.trim_start_matches("0x"), 16).unwrap()).collect::<Vec<_>>()
            };
            let (gc, wc) = (cells(g), cells(w));
            assert_eq!(gc.len(), wc.len(), "{g}\n{w}");
            for (a, b) in gc.iter().zip(&wc) {
                assert_eq!(a & keep, b & keep, "masked {keep:#x}:\n got {g}\nwant {w}");
                masked += 1;
            }
            continue;
        }
        assert_eq!(g, w);
    }
    assert_eq!((skipped, masked), (6, 9), "rule counts: 6 lines not applicable, 9 cells masked");
}
