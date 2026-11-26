// ABOUTME: Binds reviewed PCM evidence to the physical USB port and interface of a direct playback handle.
// ABOUTME: Reduces bounded kernel observations to one digest and leaves ambiguous routes unidentified.
use super::{Pcm, gain::bounded_read, gain::matches_node, sys};
use crate::DeviceIdentity;
use earph_core::profiles::ProfileObjectHash;
use std::{
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

impl Pcm {
    pub(crate) fn usb_identity(&self, id: &DeviceIdentity) -> Option<ProfileObjectHash> {
        let fd = self.single_hw_descriptor()?;
        let name = format!("pcmC{}D{}p", id.card_index, id.device_index);
        let live = || {
            // SAFETY: This method borrows the same configured PCM throughout the observation.
            (unsafe { sys::snd_pcm_state(self.pointer) == sys::SND_PCM_STATE_PREPARED })
                && matches_node(fd, &name)
        };
        if !live() {
            return None;
        }
        let class = Path::new("/sys/class/sound").join(&name);
        let pcm = fs::canonicalize(&class).ok()?;
        let stream = bounded_read(
            &PathBuf::from(format!(
                "/proc/asound/card{}/stream{}",
                id.card_index, id.device_index
            )),
            16 * 1024,
        )?;
        let hash = port_identity(
            Path::new("/sys/devices"),
            &pcm,
            std::str::from_utf8(&stream).ok()?,
            id.device_index,
            id.subdevice_index,
        )?;
        (fs::canonicalize(class).ok()? == pcm && live()).then_some(hash)
    }
}

fn attribute(path: &Path, name: &str) -> Option<String> {
    let bytes = bounded_read(&path.join(name), 512)?;
    let text = std::str::from_utf8(&bytes).ok()?.strip_suffix('\n')?;
    (!text.trim().is_empty() && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

fn playback_interface(stream: &str) -> Option<u8> {
    let (_, section) = stream.split_once("\nPlayback:\n")?;
    let mut selected = None;
    for line in section.lines().take_while(|line| *line != "Capture:") {
        if let Some(value) = line.trim().strip_prefix("Interface ") {
            let number = value.parse::<u8>().ok()?;
            if selected.replace(number).is_some_and(|old| old != number) {
                return None;
            }
        }
    }
    selected
}

fn port_identity(
    root: &Path,
    pcm: &Path,
    stream: &str,
    device: u32,
    subdevice: u32,
) -> Option<ProfileObjectHash> {
    let sound = pcm.parent()?.parent()?;
    if sound.file_name()? != "sound" {
        return None;
    }
    let interface = sound.parent()?;
    if !fs::read_link(interface.join("driver"))
        .ok()?
        .ends_with("snd-usb-audio")
    {
        return None;
    }
    let usb = interface.parent()?;
    let address = usb.file_name()?.to_str()?;
    let (_, ports) = address.split_once('-')?;
    if attribute(usb, "devpath")? != ports {
        return None;
    }
    let topology = usb.strip_prefix(root).ok()?.as_os_str().as_bytes();
    let control = u8::from_str_radix(&attribute(interface, "bInterfaceNumber")?, 16).ok()?;
    let config = attribute(usb, "bConfigurationValue")?.parse::<u8>().ok()?;
    let streaming = playback_interface(stream)?;
    let active = usb.join(format!("{address}:{config}.{streaming}"));
    if u8::from_str_radix(&attribute(&active, "bInterfaceNumber")?, 16).ok()? != streaming
        || attribute(&active, "bInterfaceClass")? != "01"
        || attribute(&active, "bInterfaceSubClass")? != "02"
    {
        return None;
    }
    let vendor = u16::from_str_radix(&attribute(usb, "idVendor")?, 16).ok()?;
    let product = u16::from_str_radix(&attribute(usb, "idProduct")?, 16).ok()?;
    let serial = attribute(usb, "serial")?;
    let parts = (
        "earph-alsa-usb-playback/1",
        topology,
        vendor,
        product,
        serial,
        config,
        control,
        streaming,
        device,
        subdevice,
    );
    Some(ProfileObjectHash::digest(&serde_json::to_vec(&parts).ok()?))
}

#[cfg(test)]
mod tests;
