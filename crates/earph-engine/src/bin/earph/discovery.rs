// ABOUTME: Finds candidate Sendspin URLs on one explicitly chosen interface.
// ABOUTME: Applies the pairing address policy before printing any discovery result.
use crate::{
    link::{Failure, Outcome},
    play::INTERRUPTED,
    sendspin_launch,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[cfg(target_os = "linux")]
#[path = "discovery/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "discovery/macos.rs"]
mod platform;

const BROWSE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CANDIDATES: usize = 16;

fn candidate(address: IpAddr, port: u16, path: &[u8]) -> Option<String> {
    // A single TXT item holds at most 255 bytes, including "path=".
    if path.len() > 250 || !path.starts_with(b"/") || path.starts_with(b"//") {
        return None;
    }
    if !path
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(c))
    {
        return None;
    }
    let path = std::str::from_utf8(path).ok()?;
    let endpoint = format!("ws://{}{path}", SocketAddr::new(address, port));
    sendspin_launch::address(&endpoint).ok()?;
    Some(endpoint)
}

pub fn run(interface: Option<i32>, interrupted: &AtomicBool) -> Outcome<u8> {
    let interface =
        interface.ok_or_else(|| Failure::usage("--interface needs a positive interface index"))?;
    let result = platform::browse(interface, interrupted);
    if interrupted.load(Ordering::Relaxed) {
        return Ok(INTERRUPTED);
    }
    for endpoint in result.map_err(Failure::engine)? {
        println!("{endpoint}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_prints_endpoints_admitted_for_explicit_pairing() {
        let ip = "10.1.2.3".parse().unwrap();
        assert_eq!(
            candidate(ip, 8927, b"/sendspin").as_deref(),
            Some("ws://10.1.2.3:8927/sendspin")
        );
        for path in [
            b"missing/slash".as_slice(),
            b"//host",
            b"/?query",
            b"/#fragment",
            b"/%2e",
            b"/line\nfeed",
            &[b'/'; 251],
        ] {
            assert!(candidate(ip, 8927, path).is_none());
        }
        assert!(candidate(ip, 0, b"/").is_none());
        for blocked in ["127.0.0.1", "169.254.1.2", "::1", "100.64.0.1"] {
            assert!(candidate(blocked.parse().unwrap(), 8927, b"/").is_none());
        }
    }
}
