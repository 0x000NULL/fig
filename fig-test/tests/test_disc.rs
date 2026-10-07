//! The test disc the app CIs use (`fig-make-test-disc`, docs/ffi-v1.3.md "The test disc"): it is
//! deterministic, its files are pinned here (a change to tests/roms/bin/hello.exe or the builder
//! must update them on purpose), and it boots from its cue to hello's reviewed golden.

use std::path::Path;

/// The files and their sha1s.
const PINNED: [(&str, &str); 4] = [
    ("fig-test-disc.cue", "542e74085c4ebaeeb04af74f120371f939bf0eb2"),
    ("fig-test-disc (Track 1).bin", "700ea111934f2888b72f75301081304c38fec074"),
    ("fig-test-disc (Track 2).bin", "cfff4154dbda13897a2f234496ca9bb7707659c0"),
    ("fig-test-disc.NOTICE.txt", "f6bd2d41f660339780f6850731e154b3b836c287"),
];

/// hello's frame-60 golden (tests/golden.toml, reviewed at M2): the disc boots the same EXE.
const HELLO_GOLDEN: u64 = 0xb915bf6f035c6221;

#[test]
fn the_test_disc_is_pinned_and_boots_to_hello() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let exe = std::fs::read(root.join("tests/roms/bin/hello.exe")).unwrap();
    let out = root.join("target/test-disc");
    let _ = std::fs::remove_dir_all(&out);
    fig_test::write_test_disc(&out, &exe).unwrap();
    for (name, sha) in PINNED {
        let bytes = std::fs::read(out.join(name)).unwrap();
        assert_eq!(sha1_smol::Sha1::from(&bytes).digest().to_string(), sha, "{name}");
    }
    let mut psx = fig_test::open(&out.join("fig-test-disc.cue")).unwrap();
    assert_eq!(psx.boot.as_ref().unwrap().path.as_deref(), Some("HELLO.EXE;1"));
    assert_eq!(psx.sys.cdrom.disc.as_ref().unwrap().tracks.len(), 2, "data and audio tracks");
    for _ in 0..60 {
        psx.run_frame();
    }
    assert_eq!(fig_test::frame_hash(&psx), HELLO_GOLDEN);
    assert!(psx.tty().contains("hello: 5/5 passed"), "{}", psx.tty());
}
