// ABOUTME: Sends one control envelope through the public Rust client.
// ABOUTME: Prints the owner's reply bytes for comparison with other control surfaces.
use std::{
    env,
    error::Error,
    io::{self, Read, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn Error>> {
    let runtime = env::args()
        .nth(1)
        .ok_or("usage: request RUNTIME < ENVELOPE")?;
    let mut command = Vec::new();
    io::stdin().take(1_048_577).read_to_end(&mut command)?;
    io::stdout().write_all(&earph_engine::request(Path::new(&runtime), &command)?)?;
    Ok(())
}
