//! `fig-make-test-disc OUTDIR`: writes the test disc the Fruit Basket app CIs use to exercise
//! CORE-ABI v1.3's `FbFile` path through `fb_fig_create_disc` (docs/ffi-v1.3.md): a cue sheet and
//! two bins, made by fig-core's `testdisc` builder around Fig's own MIT test EXE
//! `tests/roms/bin/hello.exe`.
//!
//! - `fig-test-disc.cue`
//! - `fig-test-disc.track1.bin`: MODE2/2352, an ISO9660 volume with SYSTEM.CNF and HELLO.EXE
//! - `fig-test-disc.track2.bin`: AUDIO, 5 seconds of a quiet 441 Hz triangle tone (so the cue has a
//!   second FILE, as multi-bin dumps do)
//! - `fig-test-disc.NOTICE.txt`: what it contains and the licences
//!
//! No spaces in the names: GitHub rewrites them in release assets, which would break the cue.
//! The output is deterministic: the same inputs give the same bytes (the release workflow
//! publishes it beside a .sha256).

use std::path::{Path, PathBuf};

fn main() -> anyhow::Result<()> {
    let out = PathBuf::from(std::env::args().nth(1).ok_or_else(|| anyhow::anyhow!("usage: fig-make-test-disc OUTDIR"))?);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let exe = std::fs::read(root.join("tests/roms/bin/hello.exe"))?;
    let files = fig_test::write_test_disc(&out, &exe)?;
    for f in files {
        println!("{}", f.display());
    }
    Ok(())
}
