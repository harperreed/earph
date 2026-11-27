// ABOUTME: Reads listener-facing title and artist from the admitted container's metadata.
// ABOUTME: Prefers tags on the selected audio track and falls back to media-wide tags.
use earph_core::queue::LocalTrackLabels;
use std::{
    fs::File,
    io::{self, BufReader, Read},
};
use symphonia::core::meta::{
    Metadata, MetadataBuilder, MetadataInfo, StandardTag, Tag, well_known::METADATA_ID_WAVE,
};
use symphonia::default::meta::embedded::riff::parse_riff_info_chunk;

pub(super) fn read(
    mut metadata: Metadata<'_>,
    track_id: u32,
    mut media: LocalTrackLabels,
) -> (LocalTrackLabels, Option<earph_core::queue::TrackCover>) {
    let mut selected = None;
    let mut track = LocalTrackLabels::default();
    while let Some(revision) = metadata.current() {
        crate::cover::select(&mut selected, &revision.media.visuals, false);
        overlay(&mut media, first_usable(&revision.media.tags));
        for entry in &revision.per_track {
            if entry.track_id == u64::from(track_id) {
                crate::cover::select(&mut selected, &entry.metadata.visuals, true);
                overlay(&mut track, first_usable(&entry.metadata.tags));
            }
        }
        if metadata.pop().is_none() {
            break;
        }
    }
    (
        LocalTrackLabels {
            title: track.title.or(media.title),
            artist: track.artist.or(media.artist),
        },
        selected.and_then(|(_, bytes)| crate::cover::thumbnail(&bytes)),
    )
}

/// Symphonia 0.6.1 reads WAVE INFO but omits it from the returned reader's metadata log.
pub(super) fn wave_info(
    file: &mut File,
    size: u64,
    fields_left: &mut usize,
    labels: &mut LocalTrackLabels,
) -> io::Result<()> {
    let mut list = BufReader::new(file.take(size));
    let mut form = [0; 4];
    if size < 4 {
        return Ok(());
    }
    list.read_exact(&mut form)?;
    if &form != b"INFO" {
        return Ok(());
    }
    let mut remaining = size - 4;
    let mut current = LocalTrackLabels::default();
    while remaining >= 8 && *fields_left > 0 {
        *fields_left -= 1;
        let mut header = [0; 8];
        list.read_exact(&mut header)?;
        let name: [u8; 4] = header[..4].try_into().unwrap();
        let len = u32::from_le_bytes(header[4..].try_into().unwrap());
        let padded = u64::from(len) + u64::from(len % 2);
        if padded > remaining - 8 {
            break;
        }
        if matches!(&name, b"INAM" | b"IART") && len as usize <= crate::MAX_TAG_BYTES {
            let mut bytes = vec![0; len as usize];
            list.read_exact(&mut bytes)?;
            let mut tags = MetadataBuilder::new(MetadataInfo {
                metadata: METADATA_ID_WAVE,
                short_name: "wave",
                long_name: "Waveform Audio File Format",
            });
            if parse_riff_info_chunk(name, &bytes, &mut tags).is_ok() {
                fill_missing(&mut current, &tags.build().media.tags);
            }
            io::copy(&mut list.by_ref().take(u64::from(len % 2)), &mut io::sink())?;
        } else {
            io::copy(&mut list.by_ref().take(padded), &mut io::sink())?;
        }
        remaining -= 8 + padded;
    }
    overlay(labels, current);
    Ok(())
}

fn first_usable(tags: &[Tag]) -> LocalTrackLabels {
    let mut labels = LocalTrackLabels::default();
    fill_missing(&mut labels, tags);
    labels
}

fn fill_missing(labels: &mut LocalTrackLabels, tags: &[Tag]) {
    for tag in tags {
        match &tag.std {
            Some(StandardTag::TrackTitle(value)) if labels.title.is_none() => {
                labels.title = LocalTrackLabels::new(Some(value), None).title;
            }
            Some(StandardTag::Artist(value)) if labels.artist.is_none() => {
                labels.artist = LocalTrackLabels::new(None, Some(value)).artist;
            }
            _ => {}
        }
    }
}

fn overlay(labels: &mut LocalTrackLabels, newer: LocalTrackLabels) {
    if newer.title.is_some() {
        labels.title = newer.title;
    }
    if newer.artist.is_some() {
        labels.artist = newer.artist;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::meta::{
        METADATA_ID_NULL, MetadataBuilder, MetadataInfo, MetadataLog, PerTrackMetadataBuilder,
    };

    #[test]
    fn selected_track_tags_take_priority_across_revisions_and_other_tracks_are_excluded() {
        let info = MetadataInfo {
            metadata: METADATA_ID_NULL,
            short_name: "test",
            long_name: "track metadata",
        };
        let title = |name: &str| {
            Tag::new_from_parts(
                "TITLE",
                name,
                Some(StandardTag::TrackTitle(name.to_owned().into())),
            )
        };
        let artist = |name: &str| {
            Tag::new_from_parts(
                "ARTIST",
                name,
                Some(StandardTag::Artist(name.to_owned().into())),
            )
        };
        let mut selected = PerTrackMetadataBuilder::new(7);
        selected.add_tag(title("Selected"));
        let mut other = PerTrackMetadataBuilder::new(8);
        other
            .add_tag(title("Other title"))
            .add_tag(artist("Other artist"));
        let mut first = MetadataBuilder::new(info);
        first.add_track(selected.build()).add_track(other.build());
        let mut second = MetadataBuilder::new(info);
        second.add_tag(title("Container")).add_tag(artist("Artist"));
        let mut log = MetadataLog::default();
        log.push(first.build());
        log.push(second.build());
        assert_eq!(
            read(log.metadata(), 7, LocalTrackLabels::default()).0,
            LocalTrackLabels::new(Some("Selected"), Some("Artist"))
        );
    }
}
