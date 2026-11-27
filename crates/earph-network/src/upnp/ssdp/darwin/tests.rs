// ABOUTME: Exercises Darwin discovery using only an explicitly selected private loopback interface.
// ABOUTME: Checks kernel interface evidence and the entire M-SEARCH scheduling/UDP reply path.
use super::*;
use crate::upnp::DeviceIdentity;
use socket2::SockRef;

fn loopback() -> NonZeroU32 {
    // if_nametoindex expects a terminated name and retains no pointer.
    NonZeroU32::new(unsafe { libc::if_nametoindex(c"lo0".as_ptr()) }).unwrap()
}

fn advertisement(ip: Ipv4Addr) -> Advertisement {
    let identity = DeviceIdentity::new(
        "uuid:01234567-89ab-cdef-0123-456789abcdef",
        "Earph fixture",
        "FixtureOS/1 UPnP/1.0 Earph/0.1",
    )
    .unwrap();
    Advertisement::new(SocketAddrV4::new(ip, 21017), identity).unwrap()
}

#[test]
fn selected_discovery_refuses_an_unowned_address_or_missing_interface_before_joining() {
    assert!(
        SsdpEndpoint::bind_selected_multicast(
            advertisement(Ipv4Addr::new(192, 0, 2, 37)),
            1,
            loopback()
        )
        .is_err()
    );
    assert!(
        SsdpEndpoint::bind_selected_multicast(
            advertisement(Ipv4Addr::LOCALHOST),
            1,
            NonZeroU32::MAX
        )
        .is_err()
    );
}

#[test]
fn selected_discovery_observes_loopback_and_answers_an_actual_search() {
    let index = loopback();
    let mut endpoint =
        SsdpEndpoint::bind_selected_multicast(advertisement(Ipv4Addr::LOCALHOST), 1, index)
            .unwrap();
    let tx = SockRef::from(&endpoint.send);
    assert_eq!(tx.device_index_v4().unwrap(), Some(index));
    assert_eq!(
        SockRef::from(&endpoint.receive).device_index_v4().unwrap(),
        Some(index)
    );
    assert_eq!(tx.multicast_if_v4().unwrap(), Ipv4Addr::LOCALHOST);
    assert_eq!(
        endpoint.send.local_addr().unwrap().ip(),
        Ipv4Addr::LOCALHOST
    );
    tx.set_multicast_ttl_v4(0).unwrap();
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    socket.bind_device_by_index_v4(Some(index)).unwrap();
    socket
        .bind(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0).into())
        .unwrap();
    socket.set_multicast_if_v4(&Ipv4Addr::LOCALHOST).unwrap();
    socket.set_multicast_ttl_v4(0).unwrap();
    socket.set_nonblocking(true).unwrap();
    let searcher = UdpSocket::from(socket);
    let wrong = &mut Arrival {
        index: NonZeroU32::MAX,
        control: nix::cmsg_space!(libc::in_pktinfo),
    };
    searcher.send_to(b"wrong interface", GROUP).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut bytes = [0; 2048];
    loop {
        match wrong.receive(&endpoint.receive, &mut bytes) {
            Ok(None) => break,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            other => panic!("unexpected mismatched interface result: {other:?}"),
        }
    }
    let search = b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: upnp:rootdevice\r\n\r\n";
    searcher.send_to(search, GROUP).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        endpoint.poll().unwrap();
        match searcher.recv_from(&mut bytes) {
            Ok((size, peer)) => {
                assert_eq!(
                    peer,
                    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1900))
                );
                let response = std::str::from_utf8(&bytes[..size]).unwrap();
                if response.starts_with("HTTP/1.1 200 OK\r\n")
                    && response.contains("uuid:01234567-89ab-cdef-0123-456789abcdef")
                {
                    assert!(response.contains("http://127.0.0.1:21017/upnp/device.xml"));
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("{error}"),
        }
        assert!(
            Instant::now() < deadline,
            "the private SSDP reply did not arrive"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    endpoint.shutdown().unwrap();
}

#[test]
fn discovery_without_an_interface_index_preserves_the_unsupported_result() {
    let error = SsdpEndpoint::bind_multicast(advertisement(Ipv4Addr::LOCALHOST), 1)
        .err()
        .expect("an unscoped Darwin endpoint must not open");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("interface index"));
}
