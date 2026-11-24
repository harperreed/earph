// ABOUTME: Reads the source format that a controller declares in DIDL-Lite metadata.
// ABOUTME: Reports a format only when one resource declares all of it, and never guesses.
use earph_core::network_source::DeclaredSourceFormat;
use quick_xml::{
    events::{BytesStart, Event},
    reader::Reader,
};

/// Returns the format that the metadata's single `res` element declares.
/// The caller bounds the text. The format is an upstream claim, never a received format.
pub fn declared_source_format(metadata: &str) -> Option<DeclaredSourceFormat> {
    let mut reader = Reader::from_str(metadata);
    let mut open_elements = 0_usize;
    let mut resources = 0;
    let mut declared = None;
    loop {
        // Malformed text ends the read with nothing, even after a complete resource.
        let event = reader.read_event().ok()?;
        match &event {
            Event::Start(element) | Event::Empty(element)
                if element.local_name().as_ref() == b"res" =>
            {
                // Two resources may differ, and nothing says which one the URI names.
                resources += 1;
                if resources > 1 {
                    return None;
                }
                declared = resource_format(element);
            }
            // A document type can define entities, and this reader expands none.
            Event::DocType(_) => return None,
            // The reader reports no element that the text leaves open.
            Event::Eof => return declared.filter(|_| open_elements == 0),
            _ => {}
        }
        match event {
            Event::Start(_) => open_elements += 1,
            Event::End(_) => open_elements = open_elements.checked_sub(1)?,
            _ => {}
        }
    }
}

fn resource_format(element: &BytesStart<'_>) -> Option<DeclaredSourceFormat> {
    let (mut rate, mut channels, mut bits) = (None, None, None);
    for attribute in element.attributes().with_checks(true) {
        let attribute = attribute.ok()?;
        let field = match attribute.key.as_ref() {
            b"sampleFrequency" => &mut rate,
            b"nrAudioChannels" => &mut channels,
            b"bitsPerSample" => &mut bits,
            _ => continue,
        };
        // Only a plain positive decimal number declares a value.
        let digits = std::str::from_utf8(&attribute.value).ok()?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *field = Some(digits.parse::<u32>().ok().filter(|value| *value != 0)?);
    }
    Some(DeclaredSourceFormat {
        sample_rate_hz: rate?,
        channels: channels?,
        bits_per_sample: bits?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn didl(resources: &str) -> String {
        format!(
            "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
             xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><item id=\"1\" parentID=\"0\" \
             restricted=\"1\"><dc:title>Track</dc:title>{resources}</item></DIDL-Lite>"
        )
    }
    const FULL: &str = "<res protocolInfo=\"http-get:*:audio/flac:*\" sampleFrequency=\"192000\" \
        bitsPerSample=\"24\" nrAudioChannels=\"2\">http://media.invalid/track.flac</res>";

    #[test]
    fn one_resource_with_a_complete_declaration_gives_its_format() {
        assert_eq!(
            declared_source_format(&didl(FULL)),
            Some(DeclaredSourceFormat {
                sample_rate_hz: 192000,
                channels: 2,
                bits_per_sample: 24,
            })
        );
        let empty = "<res sampleFrequency=\"44100\" bitsPerSample=\"16\" nrAudioChannels=\"6\"/>";
        assert_eq!(
            declared_source_format(&didl(empty)),
            Some(DeclaredSourceFormat {
                sample_rate_hz: 44100,
                channels: 6,
                bits_per_sample: 16,
            })
        );
    }

    #[test]
    fn anything_less_than_one_complete_declaration_gives_nothing() {
        let partial =
            "<res sampleFrequency=\"48000\" nrAudioChannels=\"2\">http://media.invalid/a</res>";
        let zero = FULL.replace("\"24\"", "\"0\"");
        let text = FULL.replace("\"192000\"", "\"192 kHz\"");
        let entity = FULL.replace("\"2\"", "\"&#50;\"");
        let repeated = FULL.replace(
            "bitsPerSample=\"24\"",
            "bitsPerSample=\"24\" bitsPerSample=\"16\"",
        );
        for metadata in [
            String::new(),
            "private opaque metadata".into(),
            didl(""),
            didl(partial),
            didl(&zero),
            didl(&text),
            didl(&entity),
            didl(&repeated),
            // Two resources may differ, and nothing says which one the URI names.
            didl(&format!("{FULL}{FULL}")),
            // Malformed text after a complete declaration still declares nothing.
            format!("{}<unclosed>", didl(FULL)),
            didl(FULL).replace("</item>", "</other>"),
            format!("<!DOCTYPE d [<!ENTITY e \"2\">]>{}", didl(FULL)),
        ] {
            assert_eq!(declared_source_format(&metadata), None, "{metadata}");
        }
    }
}
