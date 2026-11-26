// ABOUTME: Exercises Bonjour record handling and selected-interface discovery.
// ABOUTME: Runs the actual system responder only in the explicit loopback fixture.
use super::*;
use std::{
    io,
    process::{Child, Command, Stdio},
};

fn url(ip: IpAddr, port: u16, path: &[u8]) -> Option<String> {
    Some(format!(
        "ws://{}:{}{}",
        ip,
        port,
        std::str::from_utf8(path).ok()?
    ))
}

#[test]
fn txt_requires_one_complete_case_insensitive_path() {
    assert_eq!(txt_path(b"\x04id=x\x07PATH=/a"), Some(&b"/a"[..]));
    for txt in [
        &b""[..],
        b"\x03x=y",
        b"\x07path=/a\x07Path=/b",
        b"\x07path=/a\x04bad",
        b"\x04path\x07path=/a",
    ] {
        assert_eq!(txt_path(txt), None);
    }
}

struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "registers an owned Bonjour service only on Darwin loopback"]
fn selected_loopback_resolves_the_owned_service_and_respects_cancellation() -> io::Result<()> {
    // An actual positive lo0 index exercises the same scope that the CLI accepts.
    let iface = unsafe { libc::if_nametoindex(c"lo0".as_ptr()) } as i32;
    assert!(iface > 0);
    let name = format!("Earph private {}", std::process::id());
    let host = format!("earph-private-{}.local.", std::process::id());
    let _fixture = Fixture(
        Command::new("/usr/bin/dns-sd")
            .args([
                "-i",
                "lo0",
                "-P",
                &name,
                "_sendspin-server._tcp",
                "local.",
                "39171",
                &host,
                "127.0.0.79",
                "PaTh=/owned",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let cancelled = AtomicBool::new(false);
    let urls = browse(iface, &cancelled, Duration::from_secs(5), 16, url).unwrap();
    assert!(urls.contains("ws://127.0.0.79:39171/owned"));
    cancelled.store(true, Ordering::Release);
    let start = Instant::now();
    assert!(
        browse(iface, &cancelled, Duration::from_secs(5), 16, url)
            .unwrap()
            .is_empty()
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    Ok(())
}
