//! The committed sample files are the ones the generator builds (so they can be rebuilt and
//! hold only our own content), and stay small.

use std::path::{Path, PathBuf};

use manthan_media::testing::samples;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples")
}

#[test]
fn committed_samples_match_the_generator() {
    let write = std::env::var_os("MANTHAN_MEDIA_WRITE_SAMPLES").is_some_and(|v| v == "1");
    for (name, bytes) in samples::all() {
        let path = dir().join(name);
        if write {
            std::fs::write(&path, &bytes).unwrap();
            continue;
        }
        let committed = std::fs::read(&path).unwrap_or_else(|e| {
            panic!("{name}: {e}; run MANTHAN_MEDIA_WRITE_SAMPLES=1 cargo test -p manthan-media --test samples")
        });
        assert!(
            committed == bytes,
            "{name} differs from the generator; run MANTHAN_MEDIA_WRITE_SAMPLES=1 cargo test -p manthan-media --test samples"
        );
    }
}

#[test]
fn every_sample_is_small() {
    let mut count = 0;
    for entry in std::fs::read_dir(dir()).unwrap() {
        let entry = entry.unwrap();
        let len = entry.metadata().unwrap().len();
        assert!(
            len <= 64 * 1024,
            "{} is {len} bytes; samples stay in kilobytes",
            entry.path().display()
        );
        count += 1;
    }
    // Generated here, plus table.xls, speech.mp3, clip.mp4 and the script.
    assert_eq!(count, samples::all().len() + 4);
}
