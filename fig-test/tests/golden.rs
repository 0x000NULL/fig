//! Test-program screenshot goldens (tests/golden.toml): each program runs headless with its input
//! script (if any) and the displayed picture's hash must match at every shot.
//! `FIG_GOLDEN_RECORD=1` writes each shot to target/golden/<program>-<name>.png and prints the
//! hashes for review; it never edits the file (pin by hand, after reviewing
//! the contact sheet).

use fig_test::InputScript;
use std::path::Path;

#[derive(serde::Deserialize)]
struct Golden {
    #[serde(default)]
    program: Vec<Program>,
}

#[derive(serde::Deserialize)]
struct Program {
    name: String,
    /// Relative to FIG_TESTS_DIR, or to the repository with `in_repo = true` (the own EXEs in
    /// tests/roms/bin).
    path: String,
    #[serde(default)]
    in_repo: bool,
    input: Option<String>,
    frames: u32,
    shot: Vec<Shot>,
}

#[derive(serde::Deserialize)]
struct Shot {
    frame: u32,
    name: String,
    hash: String,
}

#[test]
fn golden_test_programs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let golden: Golden = toml::from_str(&std::fs::read_to_string(root.join("tests/golden.toml")).unwrap()).unwrap();
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping");
        return;
    };
    let record = std::env::var("FIG_GOLDEN_RECORD").as_deref() == Ok("1");
    let out = root.join("target/golden");
    if record {
        std::fs::create_dir_all(&out).unwrap();
    }
    let mut failures = Vec::new();
    let mut checked = 0;
    for p in &golden.program {
        let script = match &p.input {
            Some(i) => InputScript::load(&root.join("tests/inputs").join(i)).unwrap(),
            None => InputScript::default(),
        };
        let base = if p.in_repo { root.as_path() } else { dir.as_path() };
        let mut psx = fig_test::open(&base.join(&p.path)).unwrap_or_else(|e| panic!("{e:#}"));
        fig_test::run_with_input(&mut psx, &script, p.frames, |f, psx| {
            for s in p.shot.iter().filter(|s| s.frame == f) {
                let got = format!("{:016x}", fig_test::frame_hash(psx));
                checked += 1;
                if record {
                    fig_test::write_png(psx, &out.join(format!("{}-{}.png", p.name, s.name))).unwrap();
                    println!("{} {} frame {}: {got}", p.name, s.name, s.frame);
                }
                if got != s.hash {
                    failures.push(format!("{} {} (frame {}): {got}, want {}", p.name, s.name, s.frame, s.hash));
                }
            }
        })
        .unwrap();
    }
    let shots: usize = golden.program.iter().map(|p| p.shot.len()).sum();
    assert_eq!(checked, shots, "a shot's frame is past its program's frame count");
    println!("goldens: {checked} shots, {} failing", failures.len());
    assert!(failures.is_empty(), "golden mismatches:\n  {}", failures.join("\n  "));
}
