// ABOUTME: Opens the guest USB function using both typed output owners and compares their route identity.
// ABOUTME: Both native streams stay prepared with zero frames submitted.
#[test]
fn silent_dop_identifies_the_same_direct_usb_port_as_pcm() {
    use earph_core::audio::{ChannelLayout, PcmRepresentation};
    let usb = "/sys/bus/usb/devices/1-1";
    assert_eq!(
        fs::read_to_string(format!("{usb}/serial")).unwrap().trim(),
        "EARPH-OFFLINE"
    );
    let (settings, _, _) = fixture(&[PathBuf::from("/tmp/unused")], "unused");
    let mut config = settings.snapshot.output.unwrap();
    config.route = OutputRoute::DirectHardware;
    config.endpoint = "hw:1,0".into();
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
            "DoP route identity must match the same live PCM handle's identity on this port"
        );
        assert!(
            fs::read_to_string("/proc/asound/card1/pcm0p/sub0/status")
                .unwrap()
                .contains("PREPARED")
        );
        dop.stop().unwrap();
    }
    println!(
        "USB_DOP_RESULT {}",
        serde_json::json!({"direct_identity_sha256":identity,"system_identity":null,"carrier_rate_hz":176400,"kernel_state":"PREPARED","submitted_frames":0,"payload_preservation":"unverified"})
    );
}
