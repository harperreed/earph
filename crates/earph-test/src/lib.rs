// ABOUTME: Owns private fixture directories for the lifetime of each Rust test thread.
// ABOUTME: Keeps bulk data on disk and Unix socket paths within native owner limits.
use std::{
    cell::RefCell,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};

thread_local! {
    static FIXTURES: RefCell<Vec<TempDir>> = const { RefCell::new(Vec::new()) };
}

/// Own a private child of an existing test root until the current test thread exits.
pub fn directory_in(parent: &Path) -> PathBuf {
    let directory = Builder::new()
        .prefix("er-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .unwrap_or_else(|error| {
            panic!(
                "cannot create test fixture in {}: {error}",
                parent.display()
            )
        });
    let path = directory.path().to_owned();
    FIXTURES.with_borrow_mut(|fixtures| fixtures.push(directory));
    path
}

/// Allocate private storage for a test and its children. Join children before the test returns.
pub fn directory() -> PathBuf {
    let root = std::env::var_os("TMPDIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    fs::create_dir_all(&root).expect("create test storage");
    directory_in(&root.canonicalize().expect("resolve test storage"))
}

/// Create an owned, private directory for Unix sockets and prepared owner state.
pub fn socket_directory() -> PathBuf {
    let root = std::env::var_os("EARPH_TEST_SOCKET_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"));
    directory_in(&root.canonicalize().expect("resolve short socket storage"))
}

/// Return an absent path where an owner can create its runtime with its required permissions.
pub fn socket_path() -> PathBuf {
    socket_directory().join("r")
}
