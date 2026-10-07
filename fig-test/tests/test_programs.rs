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

#[test]
fn cpu_cop() {
    check("cpu/cop/cop.exe", 120);
}

#[test]
fn cpu_code_in_io() {
    check("cpu/code-in-io/code-in-io.exe", 120);
}

#[test]
fn normalization_rule() {
    let n = normalize("% a\n\n%b \n[fig] note\nc\n", true);
    assert_eq!(n, ["a", "%b", "c"]);
}
