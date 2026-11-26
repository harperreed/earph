// ABOUTME: Reads driver-reported channel gain through the control node belonging to an open PCM.
// ABOUTME: Returns unknown when it cannot bind the live handles to a supported USB playback chain.
use super::{Pcm, check, sys};
use crate::{AlsaError, DeviceIdentity, DriverGainReadback};
use earph_core::{ErrorCode, ids::Epochs};
use std::{
    ffi::CString,
    fs::{self, File},
    io::Read,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    ptr,
};

#[cfg(test)]
mod tests;
mod topology;

parameters!(
    ElementInfo,
    sys::snd_ctl_elem_info_t,
    snd_ctl_elem_info_malloc,
    snd_ctl_elem_info_free
);
parameters!(
    ElementId,
    sys::snd_ctl_elem_id_t,
    snd_ctl_elem_id_malloc,
    snd_ctl_elem_id_free
);
parameters!(
    ElementValue,
    sys::snd_ctl_elem_value_t,
    snd_ctl_elem_value_malloc,
    snd_ctl_elem_value_free
);

fn bounded_read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 <= limit).then_some(data)
}

fn matches_node(fd: i32, name: &str) -> bool {
    let Ok(held) = fs::metadata(format!("/proc/self/fd/{fd}")) else {
        return false;
    };
    let Ok(selected) = fs::metadata(Path::new("/dev/snd").join(name)) else {
        return false;
    };
    held.file_type().is_char_device()
        && held.dev() == selected.dev()
        && held.ino() == selected.ino()
        && held.rdev() == selected.rdev()
}

struct Control(*mut sys::snd_ctl_t);
impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: open transferred one control handle to this owner.
        unsafe {
            sys::snd_ctl_close(self.0);
        }
    }
}

impl Control {
    fn open(card: i32) -> Option<Self> {
        // Use the numeric hardware card from the PCM. User control aliases may redirect elsewhere.
        let definition = CString::new(format!("ctl.selected {{ type hw card {card} }}")).ok()?;
        let mut config = ptr::null_mut();
        let mut handle = ptr::null_mut();
        // SAFETY: ALSA owns the parsed tree until deletion. The C strings and out pointers are live.
        unsafe {
            if sys::snd_config_load_string(
                &mut config,
                definition.as_ptr(),
                definition.as_bytes().len(),
            ) < 0
            {
                return None;
            }
            let result = sys::snd_ctl_open_lconf(
                &mut handle,
                c"selected".as_ptr(),
                (sys::SND_CTL_NONBLOCK | sys::SND_CTL_READONLY) as i32,
                config,
            );
            sys::snd_config_delete(config);
            if result < 0 || handle.is_null() {
                return None;
            }
        }
        Some(Self(handle))
    }

    fn bound(&self, name: &str) -> bool {
        let mut descriptor = libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        };
        // SAFETY: The control remains owned, the one-element poll buffer is writable, and F_GETFL takes no argument.
        unsafe {
            if sys::snd_ctl_type(self.0) != sys::SND_CTL_TYPE_HW
                || sys::snd_ctl_poll_descriptors_count(self.0) != 1
                || sys::snd_ctl_poll_descriptors(self.0, &mut descriptor, 1) != 1
            {
                return false;
            }
            let flags = libc::fcntl(descriptor.fd, libc::F_GETFL);
            flags >= 0
                && flags & libc::O_ACCMODE == libc::O_RDONLY
                && matches_node(descriptor.fd, name)
        }
    }

    fn element(
        &self,
        name: &str,
        kind: sys::snd_ctl_elem_type_t,
        channels: u32,
    ) -> Option<(ElementInfo, ElementId, ElementValue)> {
        let name = CString::new(name).ok()?;
        let info = ElementInfo::new().ok()?;
        let id = ElementId::new().ok()?;
        let value = ElementValue::new().ok()?;
        // SAFETY: The live element containers have ALSA's required sizes. The setter copies the name.
        unsafe {
            sys::snd_ctl_elem_info_set_interface(info.0, sys::SND_CTL_ELEM_IFACE_MIXER);
            sys::snd_ctl_elem_info_set_name(info.0, name.as_ptr());
            if sys::snd_ctl_elem_info(self.0, info.0) < 0
                || sys::snd_ctl_elem_info_is_readable(info.0) == 0
                || sys::snd_ctl_elem_info_is_inactive(info.0) != 0
                || sys::snd_ctl_elem_info_get_type(info.0) != kind
                || sys::snd_ctl_elem_info_get_count(info.0) != channels
            {
                return None;
            }
            sys::snd_ctl_elem_info_get_id(info.0, id.0);
            sys::snd_ctl_elem_value_set_id(value.0, id.0);
            if sys::snd_ctl_elem_read(self.0, value.0) < 0 {
                return None;
            }
        }
        Some((info, id, value))
    }

    fn gain(&self, name: &str) -> Option<[i32; 2]> {
        let (info, id, value) = self.element(name, sys::SND_CTL_ELEM_TYPE_INTEGER, 2)?;
        let mut channels = [0; 2];
        // SAFETY: element verified an integer stereo value; each channel index and out pointer is valid.
        unsafe {
            let (mut minimum, mut maximum) = (0, 0);
            if sys::snd_ctl_elem_info_is_tlv_readable(info.0) == 0
                || sys::snd_ctl_get_dB_range(self.0, id.0, &mut minimum, &mut maximum) < 0
            {
                return None;
            }
            for (index, channel) in channels.iter_mut().enumerate() {
                let raw = sys::snd_ctl_elem_value_get_integer(value.0, index as u32);
                let raw_range =
                    sys::snd_ctl_elem_info_get_min(info.0)..=sys::snd_ctl_elem_info_get_max(info.0);
                let mut level = 0;
                if !raw_range.contains(&raw)
                    || sys::snd_ctl_convert_to_dB(self.0, id.0, raw, &mut level) < 0
                    || !(minimum..=maximum).contains(&level)
                    || level == libc::c_long::from(sys::SND_CTL_TLV_DB_GAIN_MUTE)
                {
                    return None;
                }
                *channel = i32::try_from(level).ok()?;
            }
        }
        Some(channels)
    }

    fn enabled(&self, name: &str) -> Option<bool> {
        let (_, _, value) = self.element(name, sys::SND_CTL_ELEM_TYPE_BOOLEAN, 1)?;
        // SAFETY: element verified a readable Boolean value with exactly one channel.
        match unsafe { sys::snd_ctl_elem_value_get_boolean(value.0, 0) } {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

/// Boot-local node identity taken from the selected native file description. Carries no handle.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverGainNode {
    card: i32,
    device: u64,
    inode: u64,
    rdev: u64,
}

impl Pcm {
    pub(crate) fn gain_node(&self, identity: &DeviceIdentity) -> Option<DriverGainNode> {
        if identity.card_index < 0
            || identity.device_index != 0
            || identity.subdevice_index != 0
            || self.kind() != sys::SND_PCM_TYPE_HW
        {
            return None;
        }
        let mut descriptor = libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        };
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: The native handle is live; ALSA and fstat write into correctly sized local objects.
        let stat = unsafe {
            if sys::snd_pcm_poll_descriptors_count(self.pointer) != 1
                || sys::snd_pcm_poll_descriptors(self.pointer, &mut descriptor, 1) != 1
                || libc::fstat(descriptor.fd, stat.as_mut_ptr()) != 0
            {
                return None;
            }
            stat.assume_init()
        };
        (stat.st_mode & libc::S_IFMT == libc::S_IFCHR).then_some(DriverGainNode {
            card: identity.card_index,
            device: stat.st_dev,
            inode: stat.st_ino,
            rdev: stat.st_rdev,
        })
    }
    pub(crate) fn read_driver_gain(
        &self,
        identity: &DeviceIdentity,
        epochs: Epochs,
    ) -> Option<DriverGainReadback> {
        let node = self.gain_node(identity)?;
        let valid = || {
            // SAFETY: This borrow retains the same live PCM.
            matches!(
                unsafe { sys::snd_pcm_state(self.pointer) },
                sys::SND_PCM_STATE_PREPARED
                    | sys::SND_PCM_STATE_RUNNING
                    | sys::SND_PCM_STATE_PAUSED
                    | sys::SND_PCM_STATE_DRAINING
            ) && self.identity().ok().flatten().as_ref() == Some(identity)
        };
        if !valid() {
            return None;
        }
        let levels = node.read_levels()?;
        valid().then_some(DriverGainReadback {
            epochs,
            card_index: node.card,
            device_index: 0,
            subdevice_index: 0,
            channel_centidb: levels.channel_centidb,
            playback_enabled: levels.playback_enabled,
        })
    }
}

impl DriverGainNode {
    /// Called by the read-only exec helper. The enclosing process must still own this exact PCM.
    pub fn read_for_parent(&self) -> Option<earph_core::devices::DriverGainLevels> {
        let open_by_parent = || {
            let status = bounded_read(
                &PathBuf::from(format!("/proc/asound/card{}/pcm0p/sub0/status", self.card)),
                4096,
            )?;
            let tid = std::str::from_utf8(&status)
                .ok()?
                .lines()
                .find_map(|line| {
                    let (key, val) = line.split_once(':')?;
                    (key.trim() == "owner_pid")
                        .then(|| val.trim().parse::<u32>().ok())
                        .flatten()
                })?;
            // SAFETY: getppid takes no arguments and returns a process ID.
            let parent = unsafe { libc::getppid() };
            (parent > 1 && PathBuf::from(format!("/proc/{parent}/task/{tid}")).is_dir())
                .then_some(())
        };
        open_by_parent()?;
        let levels = self.read_levels()?;
        open_by_parent()?;
        Some(levels)
    }
    fn read_levels(&self) -> Option<earph_core::devices::DriverGainLevels> {
        let card = self.card;
        let pcm_node = format!("pcmC{card}D0p");
        let ctl_node = format!("controlC{card}");
        let matches_pcm = || {
            fs::metadata(Path::new("/dev/snd").join(&pcm_node)).is_ok_and(|n| {
                n.file_type().is_char_device()
                    && (n.dev(), n.ino(), n.rdev()) == (self.device, self.inode, self.rdev)
            })
        };
        if !matches_pcm() {
            return None;
        }
        let class = Path::new("/sys/class/sound");
        let pcm = fs::canonicalize(class.join(&pcm_node)).ok()?;
        let ctl = fs::canonicalize(class.join(&ctl_node)).ok()?;
        let parent = pcm.parent()?;
        if ctl.parent()? != parent {
            return None;
        }
        let usb_interface = parent.parent()?.parent()?;
        if !fs::read_link(usb_interface.join("driver"))
            .ok()?
            .ends_with("snd-usb-audio")
        {
            return None;
        }
        let number = bounded_read(&usb_interface.join("bInterfaceNumber"), 4)?;
        let interface = u8::from_str_radix(std::str::from_utf8(&number).ok()?.trim(), 16).ok()?;
        let descriptors = bounded_read(&usb_interface.parent()?.join("descriptors"), 4096)?;
        let feature = topology::stereo_feature(&descriptors, interface)?;
        let mixer = bounded_read(
            &PathBuf::from(format!("/proc/asound/card{card}/usbmixer")),
            4096,
        )?;
        let (gain, switch) =
            topology::mixer_controls(std::str::from_utf8(&mixer).ok()?, interface, feature)?;
        let control = Control::open(card)?;
        if !control.bound(&ctl_node) {
            return None;
        }
        let channel_centidb = control.gain(gain)?;
        let playback_enabled = control.enabled(switch)?;
        if !control.bound(&ctl_node) || !matches_pcm() {
            return None;
        }
        Some(earph_core::devices::DriverGainLevels {
            channel_centidb,
            playback_enabled,
        })
    }
}
