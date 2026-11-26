// ABOUTME: Recognizes one USB Audio Class 1 stereo playback chain with a single gain stage.
// ABOUTME: Joins its feature-unit selectors to the corresponding Linux USB mixer element names.

/// Read one descriptor of the expected size, including its USB bLength byte.
fn descriptor<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (field, rest) = bytes.split_at_checked(N)?;
    if usize::from(*field.first()?) != N {
        return None;
    }
    *bytes = rest;
    field.try_into().ok()
}

/// Only this complete layout has a qualified channel map and a unique playback feature unit.
pub(super) fn stereo_feature(mut bytes: &[u8], interface: u8) -> Option<u8> {
    let [18, 1, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, 1] = descriptor(&mut bytes)? else {
        return None;
    };
    let config_size = bytes.len();
    let [9, 2, lo, hi, 2, _, _, _, _] = descriptor(&mut bytes)? else {
        return None;
    };
    if usize::from(u16::from_le_bytes([lo, hi])) != config_size {
        return None;
    }
    let [9, 4, control, 0, 0, 1, 1, 0, _] = descriptor(&mut bytes)? else {
        return None;
    };
    let [9, 0x24, 1, 0, 1, 43, 0, 1, streaming] = descriptor(&mut bytes)? else {
        return None;
    };
    let [12, 0x24, 2, input, 1, 1, 0, 2, 3, 0, _, _] = descriptor(&mut bytes)? else {
        return None;
    };
    let [13, 0x24, 6, unit, feature_source, 2, 1, 0, 2, 0, 2, 0, _] = descriptor(&mut bytes)?
    else {
        return None;
    };
    let [9, 0x24, 3, speaker, 1, 3, 0, speaker_source, _] = descriptor(&mut bytes)? else {
        return None;
    };
    if control != interface
        || streaming == control
        || feature_source != input
        || speaker_source != unit
        || [input, unit, speaker].contains(&0)
        || input == unit
        || input == speaker
        || unit == speaker
    {
        return None;
    }
    let [9, 4, idle, 0, 0, 1, 2, 0, _] = descriptor(&mut bytes)? else {
        return None;
    };
    let [9, 4, active, 1, 1, 1, 2, 0, _] = descriptor(&mut bytes)? else {
        return None;
    };
    let [7, 0x24, 1, stream_terminal, _, 1, 0] = descriptor(&mut bytes)? else {
        return None;
    };
    let [11, 0x24, 2, 1, 2, 2, 16, 1, 0x80, 0xbb, 0] = descriptor(&mut bytes)? else {
        return None;
    };
    let [9, 5, endpoint, 0x0d, 192, 0, 1, 0, 0] = descriptor(&mut bytes)? else {
        return None;
    };
    let [7, 0x25, 1, 0, 0, 0, 0] = descriptor(&mut bytes)? else {
        return None;
    };
    (idle == streaming
        && active == streaming
        && stream_terminal == input
        && (1..=15).contains(&endpoint)
        && bytes.is_empty())
    .then_some(unit)
}

/// Names come from the kernel's unit/selector mapping, independent of localized device strings.
pub(super) fn mixer_controls(text: &str, interface: u8, feature: u8) -> Option<(&str, &str)> {
    let mut lines = text.lines().map(str::trim);
    let header = lines.next()?.strip_prefix("USB Mixer: usb_id=")?;
    if !header.ends_with(&format!(", ctrlif={interface}, ctlerr=0")) {
        return None;
    }
    lines.next()?.strip_prefix("Card: ")?;
    let unit = format!("Unit: {feature}");
    let volume_info = format!("Info: id={feature}, control=2, cmask=0x3, channels=2, type=\"S16\"");
    let switch_info =
        format!("Info: id={feature}, control=1, cmask=0x0, channels=1, type=\"INV_BOOLEAN\"");
    let mut gain = None;
    let mut enabled = None;
    for _ in 0..2 {
        if lines.next()? != unit {
            return None;
        }
        let name = lines
            .next()?
            .strip_prefix("Control: name=\"")?
            .strip_suffix("\", index=0")?;
        if name.is_empty() || name.len() > 43 || name.contains(['"', '\0']) {
            return None;
        }
        let info = lines.next()?;
        let slot = if info == volume_info {
            &mut gain
        } else if info == switch_info {
            &mut enabled
        } else {
            return None;
        };
        if slot.replace(name).is_some() {
            return None;
        }
        lines.next()?.strip_prefix("Volume: ")?;
    }
    let (gain, enabled) = (gain?, enabled?);
    (lines.all(|line| line.is_empty()) && gain != enabled).then_some((gain, enabled))
}
