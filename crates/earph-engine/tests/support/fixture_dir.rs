// ABOUTME: Owns private files for each playback test through owner and worker restarts.
// ABOUTME: Releases only directories created by the calling test thread.
use std::{
    cell::RefCell,
    fs::Permissions,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};

thread_local! {
    static DIRECTORIES: RefCell<Vec<TempDir>> = const { RefCell::new(Vec::new()) };
}

pub fn fixture_dir_in(parent: &Path) -> PathBuf {
    let directory = Builder::new()
        .prefix("ep-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .expect("create private playback fixture");
    let path = directory.path().to_owned();
    DIRECTORIES.with_borrow_mut(|owned| owned.push(directory));
    path
}
