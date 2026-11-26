// ABOUTME: Holds a real ALSA PCM while reading the matching emulated USB mixer.
// ABOUTME: Runs only in the isolated two-device guest and checks removal without selecting its peer.
#![cfg(target_os = "linux")]

use earph_alsa::{AlsaOutput, OpenRequest};
use earph_core::ids::Epochs;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

fn virtual_usb(card: u32, serial: &str) -> PathBuf {
    let pcm = fs::canonicalize(format!("/sys/class/sound/pcmC{card}D0p")).unwrap();
    let usb = pcm
        .ancestors()
        .find(|p| p.join("idVendor").is_file())
        .unwrap();
    assert_eq!(
        fs::read_to_string(usb.join("idVendor")).unwrap().trim(),
        "46f4"
    );
    assert_eq!(
        fs::read_to_string(usb.join("idProduct")).unwrap().trim(),
        "0002"
    );
    assert_eq!(
        fs::read_to_string(usb.join("serial")).unwrap().trim(),
        serial
    );
    usb.to_owned()
}

#[test]
#[ignore = "requires the isolated two-DAC QEMU guest and its controlled unplug operator"]
fn open_pcm_reads_only_its_supported_mixer_and_loses_readback_after_unplug() {
    let selected = virtual_usb(0, "EARPH-SYNTH-A");
    let peer = virtual_usb(1, "EARPH-SYNTH-B");
    let request: OpenRequest = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "device": "hw:0,0,0", "route": "direct_hardware",
        "format": {"sample_rate_hz": 48000, "representation": "signed16", "channels": "stereo"},
        "period_frames": 2048, "buffer_frames": 32768
    }))
    .unwrap();
    let epochs = Epochs {
        session: 4,
        stream: 1,
    };
    let mut output = AlsaOutput::open(request, epochs).unwrap();
    let gain = output
        .read_driver_gain()
        .expect("matching live emulated USB mixer");
    assert_eq!(gain.epochs, epochs);
    assert_eq!(
        (gain.card_index, gain.device_index, gain.subdevice_index),
        (0, 0, 0)
    );
    assert_eq!(gain.channel_centidb, [-50, -50]);
    assert!(gain.playback_enabled);
    assert_eq!(output.progress().unwrap().submitted_frames, 0);
    let next = Epochs {
        session: 4,
        stream: 2,
    };
    output.suspend(next).unwrap();
    assert_eq!(output.read_driver_gain().unwrap().epochs, next);
    println!("OBSERVE_UNPLUG_NOW");
    std::io::stdout().flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while selected.join("idVendor").exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(output.read_driver_gain().is_none());
    assert!(peer.join("idVendor").exists());
    assert_eq!(
        fs::read_to_string(Path::new("/proc/asound/card1/pcm0p/sub0/status"))
            .unwrap()
            .trim(),
        "closed"
    );
}
