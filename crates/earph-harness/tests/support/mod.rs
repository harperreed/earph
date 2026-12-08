// ABOUTME: Owns isolated filesystem state for real executable tests.
// ABOUTME: Cleans only directories created by the current test process.
use std::path::PathBuf;
pub struct TestDir(pub PathBuf);
impl TestDir {
    pub fn new() -> Self {
        let path = earph_test::directory().join("workspace");
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
