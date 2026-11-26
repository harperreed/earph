// ABOUTME: Runs the prior desktop's strict decoder against actual fixed-output State replies.
// ABOUTME: Requires the configured fixed route, muted volume and idle transport in each reply.
use earph_desktop::{decode_reply, Reply};
fn main() {
    let paths: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(paths.len(), 4);
    for path in paths {
        let Reply::Receipt(reply) = decode_reply(std::fs::read(&path).unwrap()).unwrap() else {
            panic!("owner error in {path}")
        };
        let state = reply.state().unwrap();
        assert!(state.muted && state.playback.is_none());
        assert_eq!(state.output.as_ref().unwrap().volume_mode, earph_core::safety::VolumeMode::Fixed);
        println!("decoded {path} at revision {}", state.revision);
    }
}
