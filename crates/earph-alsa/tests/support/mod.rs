// ABOUTME: Creates owned ALSA test artifacts under the ignored target directory.
// ABOUTME: Releases fixtures when the test thread exits.
use std::path::PathBuf;

pub fn directory() -> PathBuf {
    earph_test::directory()
}
