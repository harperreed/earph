// ABOUTME: Opens the guest USB function using both typed output owners and compares their route identity.
// ABOUTME: Both native streams stay prepared with zero frames submitted.
#[test]
fn silent_dop_identifies_the_same_direct_usb_port_as_pcm() {
    use earph_core::audio::{ChannelLayout, PcmRepresentation};
    let port = match std::env::var("EARPH_TEST_USB_PORT").as_deref() {
        Ok("2") => 2,
        Ok("1") => 1,
        _ => panic!("expected an explicit virtual USB test port"),
    };
    let usb = format!("/sys/bus/usb/devices/1-{port}");
    assert_eq!(
        fs::read_to_string(format!("{usb}/serial")).unwrap().trim(),
        "EARPH-OFFLINE"
    );
    let (settings, _, _) = fixture(&[PathBuf::from("/tmp/unused")], "unused");
    let mut config = settings.snapshot.output.unwrap();
    config.route = OutputRoute::DirectHardware;
    let interface = format!("{usb}/1-{port}:1.0/sound");
    let mut cards = fs::read_dir(interface).unwrap();
    let name = cards.next().unwrap().unwrap().file_name();
    let card: u32 = name
        .to_str()
        .unwrap()
        .strip_prefix("card")
        .unwrap()
        .parse()
        .unwrap();
    assert!(cards.next().is_none());
    config.endpoint = format!("hw:{card},0");
    config.period_frames = 1024;
    config.buffer_frames = 4096;
    let epochs = Epochs::default();
    let stream = DopStream {
        bit_rate_hz: 2_822_400,
        channels: ChannelLayout::Stereo,
        epochs,
        source_sample_position: 0,
    };
    let carrier = PcmFormat::new(176400, stream.channels, PcmRepresentation::Signed24).unwrap();
    let mut pcm = output::open(&config, carrier, epochs).unwrap();
    let identity = pcm
        .observation()
        .unwrap()
        .device_identity_sha256
        .expect("the prepared USB PCM has a port-bound digest");
    assert_eq!(pcm.progress().unwrap().submitted, 0);
    pcm.stop().unwrap();
    drop(pcm);
    for route in [OutputRoute::System, OutputRoute::DirectHardware] {
        config.route = route;
        let mut dop = output::DsdOutput::open(&config, stream).unwrap();
        let observed = dop.observation(epochs).unwrap();
        assert_eq!(observed.submitted_carrier_frames, 0);
        assert_eq!(observed.backend.preservation, PreservationState::Unverified);
        assert_eq!(observed.backend.client_format.sample_rate_hz, 176400.0);
        assert_eq!(observed.backend.client_format.channels, 2);
        assert_eq!(observed.backend.client_format.bytes_per_frame, 6);
        let expected = (route == OutputRoute::DirectHardware).then_some(identity);
        assert_eq!(
            observed.backend.device_identity_sha256, expected,
            "DoP route identity must match the direct PCM observation for this USB port"
        );
        assert!(
            fs::read_to_string(format!("/proc/asound/card{card}/pcm0p/sub0/status"))
                .unwrap()
                .contains("PREPARED")
        );
        dop.stop().unwrap();
    }
    if port == 1 {
        fs::write("/tmp/first-port", identity.as_str()).unwrap();
    } else {
        assert_ne!(
            fs::read_to_string("/tmp/first-port").unwrap(),
            identity.as_str()
        );
    }
    println!(
        "USB_DOP_RESULT {}",
        serde_json::json!({"usb_port":port,"direct_identity_sha256":identity,"system_identity":null,"carrier_rate_hz":176400,"kernel_state":"PREPARED","submitted_frames":0,"payload_preservation":"unverified"})
    );
}
