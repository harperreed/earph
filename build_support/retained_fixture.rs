// ABOUTME: Reserves an empty directory for each test that retains its input and output files.
// ABOUTME: Skips existing captures when a later process receives the same process ID.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub fn directory(root: PathBuf) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    reserve(&root, &NEXT)
        .unwrap_or_else(|error| panic!("cannot reserve fixture in {root:?}: {error}"))
}

fn reserve(root: &Path, sequence: &AtomicU64) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    loop {
        let index = sequence.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{}-{index}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

#[test]
fn restarted_sequence_preserves_the_previous_capture() {
    let root = directory(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/retained-fixture-tests"),
    );
    let previous = reserve(&root, &AtomicU64::new(0)).unwrap();
    fs::write(previous.join("capture"), b"retained").unwrap();
    let next = reserve(&root, &AtomicU64::new(0)).unwrap();
    assert_ne!(previous, next);
    assert_eq!(fs::read_dir(next).unwrap().count(), 0);
    assert_eq!(fs::read(previous.join("capture")).unwrap(), b"retained");
    fs::remove_dir_all(root).unwrap();
}
