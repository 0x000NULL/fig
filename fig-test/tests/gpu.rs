//! ps1-tests GPU programs against their hardware-recorded VRAM dumps (`vram.png`, from
//! FIG_TESTS_DIR): each runs headless and all of VRAM (1024x512, 15-bit colour; the mask bit is
//! not in the dumps) must equal the dump, pixel for pixel.

/// Frames each program runs: they draw once (or every frame, the same picture) and idle.
const FRAMES: u32 = 120;

/// Differing pixels: (x, y, Fig's colour, the dump's).
type Diff = Vec<(usize, usize, u16, u16)>;

/// Runs `name` and returns the pixels that differ from its vram.png.
fn run(name: &str) -> Option<(fig_core::Psx, Diff)> {
    let Some(dir) = fig_test::tests_dir() else {
        eprintln!("FIG_TESTS_DIR unset: skipping gpu/{name}");
        return None;
    };
    let base = dir.join("ps1-tests/gpu").join(name);
    let want = fig_test::load_vram_png(&base.join("vram.png")).unwrap();
    let psx = fig_test::run(&base.join(format!("{name}.exe")), FRAMES).unwrap();
    assert!(psx.sys.kernel.halted.is_none(), "gpu/{name}: halted: {:?}", psx.sys.kernel.halted);
    let diff = fig_test::vram_diff(&psx, &want);
    Some((psx, diff))
}

fn assert_none(name: &str, diff: &[(usize, usize, u16, u16)]) {
    let first: Vec<String> = diff.iter().take(8).map(|(x, y, g, w)| format!("({x},{y}) {g:04x} want {w:04x}")).collect();
    assert!(diff.is_empty(), "gpu/{name}: {} pixels differ from vram.png: {}", diff.len(), first.join(", "));
}

/// All of VRAM equals the dump.
fn check(name: &str) {
    if let Some((_, diff)) = run(name) {
        assert_none(name, &diff);
    }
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

/// transparency (agreed 2026-10-07): the program first clears all of VRAM
/// to black (clearScreen's four fills cover 1024x512 after GP0(02h)'s size masking), but the dump
/// is white outside the 320x240 it draws, so it was not taken from this program's state. The
/// drawn 320x240 must equal the dump, and everything else must be black, as the program leaves it.
#[test]
fn transparency() {
    let Some((psx, diff)) = run("transparency") else { return };
    let inside: Vec<_> = diff.iter().copied().filter(|&(x, y, ..)| x < 320 && y < 240).collect();
    assert_none("transparency", &inside);
    let vram = &psx.sys.gpu.vram;
    let lit = (0..vram.len()).filter(|&i| (i % 1024 >= 320 || i / 1024 >= 240) && vram[i] & 0x7FFF != 0).count();
    assert_eq!(lit, 0, "gpu/transparency: {lit} pixels outside 320x240 are not black");
}

/// lines (agreed 2026-10-07): gouraudMultiLine never sets its last vertex's
/// colour (setRGB2 twice, no setRGB3), so the last segment of each of its two polylines is
/// coloured from whatever was on the stack. Exactly those segments' pixels, the diagonals from
/// (150,140) and (210,140), 32 each (the shared corner at the far end is exact), are masked;
/// every other pixel must equal the dump.
#[test]
fn lines() {
    let Some((_, diff)) = run("lines") else { return };
    let masked = |x: usize, y: usize| (140..172).contains(&y) && (x + 140 == y + 150 || x + 140 == y + 210);
    let count = (0..1024 * 512).filter(|&i| masked(i % 1024, i / 1024)).count();
    assert_eq!(count, 64, "the mask covers exactly the two 32-pixel segments");
    let rest: Vec<_> = diff.into_iter().filter(|&(x, y, ..)| !masked(x, y)).collect();
    assert_none("lines", &rest);
}
