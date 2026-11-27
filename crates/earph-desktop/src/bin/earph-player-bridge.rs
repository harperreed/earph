// ABOUTME: Serves the native desktop controller to the gpui player over private process pipes.
// ABOUTME: Reads one action per line and completes the desktop Quit workflow when the player closes.
use earph_desktop::gui::NativeController;
use std::{
    io::{self, BufRead, Read, Write},
    thread,
    time::{Duration, Instant},
};

fn serve(controller: &NativeController) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let limit = earph_engine::control_frame_limit() as u64;
    loop {
        let mut line = String::new();
        if input.by_ref().take(limit + 1).read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line.len() as u64 > limit || !line.ends_with('\n') {
            return Err(io::Error::other("incomplete or oversized player action"));
        }
        let snapshot = if line.trim_end() == "null" {
            controller.tick()
        } else {
            controller.send(line)
        };
        let response = snapshot.unwrap_or_else(|error| {
            serde_json::json!({"bridge_error":error.to_string()}).to_string()
        });
        writeln!(output, "{response}")?;
        output.flush()?;
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let controller = NativeController::new();
    let result = serve(&controller);
    controller.send(serde_json::json!({"version":1,"kind":"quit"}).to_string())?;
    let mut quit_deadline = None;
    loop {
        let snapshot: serde_json::Value = serde_json::from_str(&controller.tick()?)?;
        if snapshot["flags"]["ready_to_close"] == true {
            break;
        }
        // The controller gives a pending launch its own timeout before it starts Quit.
        if snapshot["host"]["kind"] != "starting" {
            let deadline =
                quit_deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(6));
            if Instant::now() >= *deadline {
                return Err("desktop Quit exceeded deadline".into());
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(result?)
}
