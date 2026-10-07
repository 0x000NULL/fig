//! ps1-tests GPU programs against their hardware-recorded VRAM dumps (`vram.png`, from
//! FIG_TESTS_DIR): each runs headless and all of VRAM (1024x512, 15-bit colour; the mask bit is
//! not in the dumps) must equal the dump, pixel for pixel.

/// Frames each program runs: they draw once (or every frame, the same picture) and idle.
const FRAMES: u32 = 120;

fn check(name: &str) {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping gpu/{name}");
        return;
    };
    let base = dir.join("ps1-tests/gpu").join(name);
    let want = fig_test::load_vram_png(&base.join("vram.png")).unwrap();
    let psx = fig_test::run(&base.join(format!("{name}.exe")), FRAMES).unwrap();
    let diff = fig_test::vram_diff(&psx, &want);
    let first: Vec<String> = diff.iter().take(8).map(|(x, y, g, w)| format!("({x},{y}) {g:04x} want {w:04x}")).collect();
    assert!(diff.is_empty(), "gpu/{name}: {} pixels differ from vram.png: {}", diff.len(), first.join(", "));
    assert!(psx.sys.kernel.halted.is_none(), "gpu/{name}: halted: {:?}", psx.sys.kernel.halted);
}

#[test]
fn triangle() {
    check("triangle");
}

#[test]
fn quad() {
    check("quad");
}

#[test]
fn rectangles() {
    check("rectangles");
}

#[test]
fn clipping() {
    check("clipping");
}

#[test]
fn uv_interpolation() {
    check("uv-interpolation");
}

#[test]
fn texture_flip() {
    check("texture-flip");
}

#[test]
fn texture_overflow() {
    check("texture-overflow");
}

#[test]
fn clut_cache() {
    check("clut-cache");
}

#[test]
fn vram_to_vram_overlap() {
    check("vram-to-vram-overlap");
}
