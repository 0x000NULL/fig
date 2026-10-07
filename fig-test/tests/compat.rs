//! Commercial-title checkpoints (tests/compat.toml) from FIG_ROMS: each disc's files must match
//! FIG_ROMS/MANIFEST (sha1), then the disc direct-boots to its pinned boot file and entry PC.
//! Skipped when FIG_ROMS is unset. `FIG_COMPAT_ONLY=name` runs one title.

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
        let folder = t.cue.split('/').next().unwrap();
        let files: Vec<(&String, &String)> = sums.iter().filter(|(f, _)| f.starts_with(&format!("{folder}/"))).collect();
        assert!(files.iter().any(|(f, _)| **f == t.cue), "{}: {} is not in the MANIFEST", t.name, t.cue);
        for (file, want) in files {
            assert_eq!(&sha1_file(&dir.join(file)), want, "{}: {file} sha1", t.name);
        }
        let psx = fig_test::open(&dir.join(&t.cue)).unwrap_or_else(|e| panic!("{}: {e:#}", t.name));
        let b = psx.boot.as_ref().unwrap();
        assert_eq!(b.path.as_deref(), Some(t.boot.path.as_str()), "{}: boot file", t.name);
        assert_eq!(format!("{:08x}", psx.cpu.pc), t.boot.pc, "{}: entry PC", t.name);
        eprintln!("{}: ok", t.name);
    }
}
