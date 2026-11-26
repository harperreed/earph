// ABOUTME: Checks USB playback identity using private files shaped like the kernel's per-device attributes.
// ABOUTME: Verifies same-serial port separation, interface ambiguity and PCM substream scope.
use super::*;
use std::{
    os::unix::fs::{DirBuilderExt, symlink},
    time::SystemTime,
};

fn port_fixture(root: &Path, port: u8) -> PathBuf {
    let usb = root.join(format!("pci-test/controller/usb1/1-{port}"));
    let control = usb.join(format!("1-{port}:1.0"));
    let pcm = control.join("sound/card0/pcmC0D0p");
    fs::create_dir_all(&pcm).unwrap();
    symlink("/sys/bus/usb/drivers/snd-usb-audio", control.join("driver")).unwrap();
    fs::write(control.join("bInterfaceNumber"), "00\n").unwrap();
    for (key, value) in [
        ("serial", "GUEST-TWIN"),
        ("idVendor", "46f4"),
        ("idProduct", "0002"),
        ("bConfigurationValue", "1"),
    ] {
        fs::write(usb.join(key), format!("{value}\n")).unwrap();
    }
    fs::write(usb.join("devpath"), format!("{port}\n")).unwrap();
    for i in [1, 2] {
        let stream = usb.join(format!("1-{port}:1.{i}"));
        fs::create_dir(&stream).unwrap();
        for (key, value) in [
            ("bInterfaceNumber", format!("{i:02x}")),
            ("bInterfaceClass", "01".into()),
            ("bInterfaceSubClass", "02".into()),
        ] {
            fs::write(stream.join(key), format!("{value}\n")).unwrap();
        }
    }
    pcm
}

#[test]
fn capture_identity_separates_usb_ports_interfaces_and_pcm_substreams() {
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("earph-test-usb-{}-{time}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let a = port_fixture(&root, 1);
    let b = port_fixture(&root, 2);
    let description = "USB DAC\n\nPlayback:\n  Status: Stop\n  Interface 1\n    Altset 1\n  Interface 1\n    Altset 2\n\nCapture:\n  Interface 9\n";
    let identity = |path: &Path, stream: &str, device: u32, subdevice: u32| {
        port_identity(&root, path, stream, device, subdevice)
    };
    let original = identity(&a, description, 0, 0).unwrap();
    assert_ne!(original, identity(&b, description, 0, 0).unwrap());
    assert_ne!(original, identity(&a, description, 1, 0).unwrap());
    assert_ne!(original, identity(&a, description, 0, 1).unwrap());
    assert_ne!(
        original,
        identity(&a, &description.replace("Interface 1", "Interface 2"), 0, 0).unwrap()
    );
    assert!(
        identity(
            &a,
            &description.replacen("Interface 1", "Interface 2", 1),
            0,
            0
        )
        .is_none()
    );
    let serial = a.ancestors().nth(4).unwrap().join("serial");
    fs::write(&serial, "ANOTHER\n").unwrap();
    assert_ne!(original, identity(&a, description, 0, 0).unwrap());
    fs::remove_file(&serial).unwrap();
    assert!(identity(&a, description, 0, 0).is_none());
    fs::remove_dir_all(root).unwrap();
}
