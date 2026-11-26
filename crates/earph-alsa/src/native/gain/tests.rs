// ABOUTME: Checks how the driver maps stereo playback controls to a single USB feature unit.
// ABOUTME: Uses descriptor bytes and mixer text from two emulated DACs seen by the Linux kernel.
use super::topology::{mixer_controls, stereo_feature};

const GUEST: &str =
    include_str!("../../../../../docs/evidence/safety/usb-mixer-topology-20261126/guest.txt");

fn section(kind: &str, device: &str) -> &'static str {
    GUEST
        .split_once(&format!("{kind}_BEGIN EARPH-SYNTH-{device}\n"))
        .unwrap()
        .1
        .split_once(&format!("{kind}_END EARPH-SYNTH-{device}\n"))
        .unwrap()
        .0
}

fn descriptors(device: &str) -> Vec<u8> {
    section("USB_BYTES", device)
        .split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

#[test]
fn only_a_single_connected_stereo_feature_supplies_control_names() {
    for device in ["A", "B"] {
        let feature = stereo_feature(&descriptors(device), 0).unwrap();
        assert_eq!(feature, 2);
        let (gain, enabled) = mixer_controls(section("MIXER", device), 0, feature).unwrap();
        assert_eq!(gain, "Audio Output Volume Control Playback Volume");
        assert_eq!(enabled, "Audio Output Volume Control Playback Switch");
    }
}

#[test]
fn another_channel_map_or_speaker_source_has_no_verified_stereo_gain() {
    let original = descriptors("A");
    for (prefix, field, value) in [
        (&[12, 0x24, 2][..], 8, 0x0c), // front center and low-frequency instead of FL/FR
        (&[9, 0x24, 3][..], 7, 1),     // speaker connects to the input, bypassing the feature
        (&[7, 0x24, 1][..], 3, 3),     // stream connects to a different terminal
    ] {
        let mut bytes = original.clone();
        let offset = bytes
            .windows(prefix.len())
            .position(|window| window == prefix)
            .unwrap();
        bytes[offset + field] = value;
        assert!(stereo_feature(&bytes, 0).is_none());
    }
    assert!(stereo_feature(&original, 1).is_none());
}

#[test]
fn unmatched_ambiguous_or_unhealthy_kernel_mixer_maps_have_no_readback() {
    let original = section("MIXER", "A");
    let units = &original[original.find("  Unit:").unwrap()..];
    for other in [
        format!("{original}{units}"),
        original.replace("cmask=0x3", "cmask=0x1"),
        original.replace("ctlerr=0", "ctlerr=1"),
        original.replace(
            "Audio Output Volume Control Playback Volume",
            "Audio Output Volume Control Playback Switch",
        ),
    ] {
        assert!(mixer_controls(&other, 0, 2).is_none());
    }
    assert!(mixer_controls(original, 0, 3).is_none());
    assert!(mixer_controls(original, 1, 2).is_none());
}
