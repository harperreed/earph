// ABOUTME: Opens the native Earph controller on the same runtime as the local CLI.
// ABOUTME: Connects the window to one owner without starting playback.
fn main() -> eframe::Result {
    earph_desktop::gui::run()
}
