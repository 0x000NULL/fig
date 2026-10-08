//! CHD images read exactly as the cue/bin they were made from: every sector byte-identical,
//! the same tracks and gaps, and the same frames when booted.

use fig_core::disc::{Disc, MemSource, SECTOR, cue};
use fig_test::chd::{chd_from_disc, open_chd_reader};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fig-chd-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn hello() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/roms/bin/hello.exe")).unwrap()
}

/// The tracks as a disc reads them (where each sits in its files aside).
fn layout(d: &Disc) -> Vec<(u8, fig_core::disc::TrackKind, u32, u32, u32, u32)> {
    d.tracks.iter().map(|t| (t.number, t.kind, t.gap_start, t.stored_start, t.start, t.end)).collect()
}

/// Every LBA of the program area, gaps included, reads the same from both discs.
fn same_sectors(a: &mut Disc, b: &mut Disc) {
    assert_eq!(layout(a), layout(b));
    let (mut ra, mut rb) = ([0u8; SECTOR], [0u8; SECTOR]);
    for lba in a.tracks[0].gap_start..a.lead_out() {
        let ka = a.read_raw(lba, &mut ra).unwrap();
        let kb = b.read_raw(lba, &mut rb).unwrap();
        assert_eq!(ka, kb, "lba {lba}: kind");
        assert!(ra == rb, "lba {lba}: sector bytes differ");
    }
}

#[test]
fn the_test_disc_as_a_chd_reads_byte_identical() {
    let dir = temp_dir("testdisc");
    let files = fig_test::write_test_disc(&dir, &hello()).unwrap();
    let cue_path = files.iter().find(|p| p.extension().is_some_and(|e| e == "cue")).unwrap();
    let mut from_cue = fig_test::open_disc(cue_path).unwrap();
    let chd = chd_from_disc(&mut from_cue).unwrap();
    let chd_path = dir.join("test.chd");
    std::fs::write(&chd_path, &chd).unwrap();
    let mut from_chd = fig_test::open_disc(&chd_path).unwrap();
    assert_eq!(from_chd.tracks.len(), 2, "data and audio");
    same_sectors(&mut from_cue, &mut from_chd);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pregaps_stored_and_not_round_trip() {
    // track 2's pregap is in the image (INDEX 00), track 3's is not (PREGAP): silence
    let text = "FILE \"a.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 00:10:00\n    INDEX 01 00:12:00\n  TRACK 03 AUDIO\n    PREGAP 00:02:00\n    INDEX 01 00:20:00\n";
    let sectors = 30 * 75 + 3; // odd lengths, so the CHD pads every track
    let bin: Vec<u8> = (0..sectors * SECTOR).map(|i| (i * 7 + i / SECTOR) as u8).collect();
    let len = bin.len() as u64;
    let sheet = cue::parse(text, |_| Ok(len)).unwrap();
    let mut from_cue = Disc::new(sheet.tracks, Box::new(MemSource(vec![bin])));
    assert!(from_cue.tracks[1].stored_start < from_cue.tracks[1].start, "a stored pregap");
    assert!(from_cue.tracks[2].gap_start < from_cue.tracks[2].stored_start, "a pregap the image lacks");
    let chd = chd_from_disc(&mut from_cue).unwrap();
    let mut from_chd = open_chd_reader(std::io::Cursor::new(chd)).unwrap();
    same_sectors(&mut from_cue, &mut from_chd);
}

#[test]
fn a_chd_boots_to_the_same_frames() {
    let dir = temp_dir("boot");
    let files = fig_test::write_test_disc(&dir, &hello()).unwrap();
    let cue_path = files.iter().find(|p| p.extension().is_some_and(|e| e == "cue")).unwrap().clone();
    let chd = chd_from_disc(&mut fig_test::open_disc(&cue_path).unwrap()).unwrap();
    let chd_path = dir.join("test.chd");
    std::fs::write(&chd_path, &chd).unwrap();
    let (a, b) = (fig_test::run(&cue_path, 180).unwrap(), fig_test::run(&chd_path, 180).unwrap());
    assert_eq!(fig_test::frame_hash(&a), fig_test::frame_hash(&b));
    assert_eq!(a.tty(), b.tty());
    let _ = std::fs::remove_dir_all(&dir);
}
