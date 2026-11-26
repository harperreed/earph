// ABOUTME: Hosts the production owner with an explicitly configured helper in the isolated USB guest.
// ABOUTME: The guest operator holds that helper before exec to check Stop, replacement and replay.
#![cfg(target_os = "linux")]

#[test]
#[ignore = "requires the isolated two-DAC guest and its private controller"]
fn serve_virtual_usb_gain_fixture() {
    use earph_engine::{DeviceDiscoveryHelper, EngineOwner};
    use std::{fs, path::Path};

    let pcm = fs::canonicalize("/sys/class/sound/pcmC0D0p").unwrap();
    let usb = pcm
        .ancestors()
        .find(|path| path.join("serial").is_file())
        .unwrap();
    assert_eq!(
        fs::read_to_string(usb.join("serial")).unwrap().trim(),
        "EARPH-SYNTH-A"
    );
    let helper = DeviceDiscoveryHelper::from_executable(Path::new("/gain-helper")).unwrap();
    EngineOwner::bind(Path::new("/tmp/private/runtime"))
        .unwrap()
        .with_device_discovery(helper)
        .serve()
        .unwrap();
}
