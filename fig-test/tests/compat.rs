//! Commercial-title checkpoints (tests/compat.toml) from FIG_ROMS: each disc's files must match
//! FIG_ROMS/MANIFEST (sha1), then the disc direct-boots to its pinned boot file and entry PC,
//! then runs with its input script and each shot's frame hash must match. Skipped when FIG_ROMS
//! is unset. `FIG_COMPAT_ONLY=name` runs one title; `FIG_COMPAT_RECORD=1` writes each shot to
//! target/compat/<title>-<name>.png and prints its hash (PNGs are game art: never committed).
//!
//! `reboot_at = N` powers the console off after frame N and boots the disc again with the memory
//! cards it had (as a frontend keeps a card image): the save-persistence checkpoints (M4). A card
//! must have been written by then. Frame numbers, and the input script's, keep counting across
//! the reboot.
//!
//! `swap = [{ at = N, cue = "..." }]` changes discs after frame N the way a player does
//! (`Psx::swap_disc`: the door opens, stays open 60 frames, closes on the new disc): the
//! multi-disc checkpoints (M7). The swapped-in disc's files are sha1-checked too.

use std::collections::HashMap;
use std::path::Path;

#[derive(serde::Deserialize)]
struct Compat {
    title: Vec<Title>,
}

#[derive(serde::Deserialize)]
struct Title {
    name: String,
    cue: String,
    boot: Boot,
    input: Option<String>,
    reboot_at: Option<u32>,
    #[serde(default)]
    swap: Vec<Swap>,
    #[serde(default)]
    shot: Vec<Shot>,
}

#[derive(serde::Deserialize)]
struct Swap {
    at: u32,
    cue: String,
}

#[derive(serde::Deserialize)]
struct Shot {
    frame: u32,
    name: String,
    hash: String,
}

#[derive(serde::Deserialize)]
struct Boot {
    path: String,
    pc: String,
}

/// MANIFEST lines: `sha1  folder/file`.
fn manifest(dir: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(dir.join("MANIFEST")).expect("FIG_ROMS/MANIFEST");
    text.lines().filter_map(|l| l.split_once("  ")).map(|(sum, file)| (file.trim().to_string(), sum.trim().to_ascii_lowercase())).collect()
}

fn sha1_file(p: &Path) -> String {
    use std::io::Read;
    let mut f = std::fs::File::open(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut h = sha1_smol::Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    h.digest().to_string()
}

#[test]
fn compat_titles() {
    let Some(dir) = fig_test::roms_dir() else {
        eprintln!("FIG_ROMS unset: skipping the commercial checkpoints");
        return;
    };
    let only = std::env::var("FIG_COMPAT_ONLY").ok();
    let toml_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/compat.toml");
    let compat: Compat = toml::from_str(&std::fs::read_to_string(toml_path).unwrap()).unwrap();
    let sums = manifest(&dir);
    for t in compat.title.iter().filter(|t| only.as_deref().is_none_or(|o| o == t.name)) {
        for cue in std::iter::once(&t.cue).chain(t.swap.iter().map(|s| &s.cue)) {
            let folder = cue.split('/').next().unwrap();
            let files: Vec<(&String, &String)> = sums.iter().filter(|(f, _)| f.starts_with(&format!("{folder}/"))).collect();
            assert!(files.iter().any(|(f, _)| *f == cue), "{}: {cue} is not in the MANIFEST", t.name);
            for (file, want) in files {
                assert_eq!(&sha1_file(&dir.join(file)), want, "{}: {file} sha1", t.name);
            }
        }
        let mut psx = fig_test::open(&dir.join(&t.cue)).unwrap_or_else(|e| panic!("{}: {e:#}", t.name));
        let b = psx.boot.as_ref().unwrap();
        assert_eq!(b.path.as_deref(), Some(t.boot.path.as_str()), "{}: boot file", t.name);
        assert_eq!(format!("{:08x}", psx.cpu.pc), t.boot.pc, "{}: entry PC", t.name);
        if let Some(last) = t.shot.iter().map(|s| s.frame).max() {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            let script = match &t.input {
                Some(i) => fig_test::InputScript::load(&root.join("tests/inputs").join(i)).unwrap(),
                None => fig_test::InputScript::default(),
            };
            let record = std::env::var("FIG_COMPAT_RECORD").as_deref() == Ok("1");
            let out = root.join("target/compat");
            if record {
                std::fs::create_dir_all(&out).unwrap();
            }
            let mut bad = Vec::new();
            let mut check = |f: u32, p: &mut fig_core::Psx| {
                for s in t.swap.iter().filter(|s| s.at == f) {
                    let disc = fig_test::open_disc(&dir.join(&s.cue)).unwrap_or_else(|e| panic!("{}: {e:#}", t.name));
                    p.swap_disc(disc);
                }
                for s in t.shot.iter().filter(|s| s.frame == f) {
                    let got = format!("{:016x}", fig_test::frame_hash(p));
                    if record {
                        fig_test::write_png(p, &out.join(format!("{}-{}.png", t.name, s.name))).unwrap();
                        println!("{} {} frame {f}: {got}", t.name, s.name);
                    }
                    if got != s.hash {
                        bad.push(format!("{} (frame {f}): {got}, want {}", s.name, s.hash));
                    }
                }
            };
            let reboot = t.reboot_at.unwrap_or(last).min(last);
            fig_test::run_with_input(&mut psx, &script, reboot, &mut check).unwrap();
            if reboot < last {
                let cards = psx.sys.sio0.cards.clone();
                assert!(cards.iter().any(|c| c.dirty), "{}: no memory card written by the reboot (frame {reboot})", t.name);
                psx = fig_test::open(&dir.join(&t.cue)).unwrap_or_else(|e| panic!("{}: {e:#}", t.name));
                for (slot, c) in psx.sys.sio0.cards.iter_mut().zip(&cards) {
                    if c.inserted {
                        *slot = fig_core::sio::Card::with_data(&c.data);
                    }
                }
                fig_test::run_with_input_from(&mut psx, &script, reboot, last, &mut check).unwrap();
            }
            assert!(bad.is_empty(), "{}: shots differ: {}", t.name, bad.join(", "));
        }
        eprintln!("{}: ok", t.name);
    }
}
