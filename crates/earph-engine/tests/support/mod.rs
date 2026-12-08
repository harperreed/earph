// ABOUTME: Chooses short private runtime paths for real Unix socket scenarios.
// ABOUTME: Allocates private test storage without relying on a short system TMPDIR.
use std::path::PathBuf;

pub fn runtime() -> PathBuf {
    earph_test::socket_path()
}
