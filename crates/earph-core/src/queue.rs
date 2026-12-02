// ABOUTME: Owns the bounded ordered queue for local file playback.
// ABOUTME: Keeps preparation results and selection attached to stable entry identities.
use crate::{
    EngineError, ErrorCode,
    audio::PcmFormat,
    ids::{QueueEntryId, increment},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

const INVALID: EngineError = EngineError::new(ErrorCode::AssetInvalid, "invalid queue entry");
const FULL: EngineError =
    EngineError::new(ErrorCode::ResourceBudgetExceeded, "local queue is full");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum PreparationStatus {
    Unprepared,
    Ready {
        format: PcmFormat,
        total_frames: u64,
    },
    DsdReady {
        format: crate::dop::DsdSourceFormat,
        total_source_bits: u64,
    },
    Failed {
        code: ErrorCode,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueEntry {
    pub id: QueueEntryId,
    pub path: String,
    pub status: PreparationStatus,
}

/// A bounded straight-alpha RGBA8 thumbnail. The standard base64 text is row-major.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackCover {
    pub width: u16,
    pub height: u16,
    pub rgba: Arc<str>,
    /// Pixel-only PNG for large displays, present when the source has more detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_png: Option<String>,
}

impl TrackCover {
    pub const SIDE: u16 = 96;
    pub const MAX_DETAIL_SIDE: u32 = 680;
    pub const MAX_DETAIL_BYTES: usize = 256 * 1024;

    fn bytes(width: u16, height: u16) -> Option<usize> {
        ((1..=Self::SIDE).contains(&width) && (1..=Self::SIDE).contains(&height))
            .then(|| usize::from(width) * usize::from(height) * 4)
    }

    pub fn from_pixels(width: u16, height: u16, pixels: &[u8]) -> Option<Self> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        (Self::bytes(width, height) == Some(pixels.len())).then(|| Self {
            width,
            height,
            rgba: STANDARD.encode(pixels).into(),
            detail_png: None,
        })
    }

    pub(crate) fn for_read(self: &Arc<Self>, include_detail: bool) -> Arc<Self> {
        if include_detail || self.detail_png.is_none() {
            return self.clone();
        }
        Arc::new(Self {
            width: self.width,
            height: self.height,
            rgba: self.rgba.clone(),
            detail_png: None,
        })
    }

    pub fn pixels(&self) -> Option<Vec<u8>> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let len = Self::bytes(self.width, self.height)?;
        if self.rgba.len() != len.div_ceil(3) * 4 {
            return None;
        }
        STANDARD
            .decode(self.rgba.as_bytes())
            .ok()
            .filter(|rgba| rgba.len() == len)
    }
}

#[cfg(feature = "artwork")]
mod artwork;

/// Current PCM entry and its prepared embedded cover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueCover {
    pub entry_id: QueueEntryId,
    #[serde(flatten)]
    pub image: Arc<TrackCover>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueCoverRead {
    #[serde(deserialize_with = "crate::serde_helpers::nullable")]
    pub cover: Option<Arc<QueueCover>>,
}

impl QueueCover {
    pub(crate) fn for_read(self: &Arc<Self>, include_detail: bool) -> Arc<Self> {
        if include_detail || self.image.detail_png.is_none() {
            return self.clone();
        }
        Arc::new(Self {
            entry_id: self.entry_id.clone(),
            image: self.image.for_read(false),
        })
    }
}

/// Keep the active cover through prefetch, plus at most one prepared successor.
#[derive(Debug, Clone, Default)]
pub(crate) struct PreparedCovers {
    entries: [Option<Arc<QueueCover>>; 2],
}

impl PreparedCovers {
    pub(crate) fn get(&self, id: &QueueEntryId) -> Option<Arc<QueueCover>> {
        self.entries
            .iter()
            .flatten()
            .find(|entry| &entry.entry_id == id)
            .cloned()
    }

    pub(crate) fn set(
        &mut self,
        active: Option<&QueueEntryId>,
        id: &QueueEntryId,
        image: Option<Arc<TrackCover>>,
    ) {
        if let Some(slot) = self
            .entries
            .iter_mut()
            .find(|entry| entry.as_ref().is_some_and(|e| &e.entry_id == id))
        {
            *slot = None;
        }
        if let Some(image) = image {
            let free = self.entries.iter().position(Option::is_none);
            let index = free.unwrap_or_else(|| {
                usize::from(
                    self.entries[0]
                        .as_ref()
                        .is_some_and(|e| Some(&e.entry_id) == active),
                )
            });
            self.entries[index] = Some(Arc::new(QueueCover {
                entry_id: id.clone(),
                image,
            }));
        }
    }
}

/// Display text from the selected audio track's embedded tags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalTrackLabels {
    #[serde(deserialize_with = "crate::serde_helpers::nullable")]
    pub title: Option<String>,
    #[serde(deserialize_with = "crate::serde_helpers::nullable")]
    pub artist: Option<String>,
}

impl LocalTrackLabels {
    pub fn new(title: Option<&str>, artist: Option<&str>) -> Self {
        Self {
            title: title.and_then(display_tag),
            artist: artist.and_then(display_tag),
        }
    }
}

fn display_tag(raw: &str) -> Option<String> {
    let mut text = String::new();
    let mut space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            space = !text.is_empty();
            continue;
        }
        if ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if text.len() + usize::from(space) + ch.len_utf8() > 256 {
            break;
        }
        if space {
            text.push(' ');
            space = false;
        }
        text.push(ch);
    }
    (!text.is_empty()).then_some(text)
}

/// A portable view. Restore it through `LocalQueue::restore` before use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueSnapshot {
    pub entries: Vec<QueueEntry>,
    pub selected: Option<QueueEntryId>,
    counter: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueuePage {
    pub entries: Vec<QueueEntry>,
    pub selected: Option<QueueEntryId>,
    pub offset: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueueDisplayPage {
    pub queue: QueuePage,
    pub labels: BTreeMap<QueueEntryId, Arc<LocalTrackLabels>>,
}

#[derive(Debug, Default, Clone)]
pub struct LocalQueue {
    pub(crate) covers: PreparedCovers,
    labels: Arc<BTreeMap<QueueEntryId, Arc<LocalTrackLabels>>>,
    entries: Vec<QueueEntry>,
    selected: Option<QueueEntryId>,
    counter: u64,
}

impl LocalQueue {
    pub const MAX_ENTRIES: usize = 256;

    pub(crate) fn page(&self, offset: usize, limit: usize) -> Result<QueuePage, EngineError> {
        if limit == 0 || limit > 64 || offset > self.entries.len() {
            return Err(INVALID);
        }
        let end = offset.saturating_add(limit).min(self.entries.len());
        Ok(QueuePage {
            entries: self.entries[offset..end].to_vec(),
            selected: self.selected.clone(),
            offset,
            total: self.entries.len(),
        })
    }
    pub(crate) fn display_page(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<QueueDisplayPage, EngineError> {
        let queue = self.page(offset, limit)?;
        let labels = queue
            .entries
            .iter()
            .filter_map(|entry| {
                self.labels
                    .get(&entry.id)
                    .map(|labels| (entry.id.clone(), labels.clone()))
            })
            .collect();
        Ok(QueueDisplayPage { queue, labels })
    }

    pub(crate) fn set_labels(&mut self, id: &QueueEntryId, labels: Option<Arc<LocalTrackLabels>>) {
        if let Some(labels) = labels {
            Arc::make_mut(&mut self.labels).insert(id.clone(), labels);
        } else if self.labels.contains_key(id) {
            Arc::make_mut(&mut self.labels).remove(id);
        }
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            entries: self.entries.clone(),
            selected: self.selected.clone(),
            counter: self.counter,
        }
    }

    pub fn restore(snapshot: QueueSnapshot) -> Result<Self, EngineError> {
        if snapshot.entries.len() > Self::MAX_ENTRIES {
            return Err(FULL);
        }
        for (index, entry) in snapshot.entries.iter().enumerate() {
            validate_path(&entry.path)?;
            let number = entry
                .id
                .as_str()
                .strip_prefix("local-")
                .and_then(|id| id.parse::<u64>().ok())
                .ok_or(INVALID)?;
            if number == 0
                || number > snapshot.counter
                || entry.id.as_str() != format!("local-{number}")
                || snapshot.entries[..index]
                    .iter()
                    .any(|prior| prior.id == entry.id)
            {
                return Err(INVALID);
            }
        }
        if snapshot
            .selected
            .as_ref()
            .is_some_and(|id| !snapshot.entries.iter().any(|entry| &entry.id == id))
        {
            return Err(INVALID);
        }
        let entries = snapshot
            .entries
            .into_iter()
            .map(|mut entry| {
                entry.status = PreparationStatus::Unprepared;
                entry
            })
            .collect();
        Ok(Self {
            entries,
            covers: PreparedCovers::default(),
            labels: Arc::default(),
            selected: snapshot.selected,
            counter: snapshot.counter,
        })
    }

    pub fn append(&mut self, path: impl Into<String>) -> Result<QueueEntryId, EngineError> {
        let path = path.into();
        validate_path(&path)?;
        if self.entries.len() >= Self::MAX_ENTRIES {
            return Err(FULL);
        }
        let counter = increment(self.counter)?;
        let id = QueueEntryId::new(format!("local-{counter}"))?;
        self.entries.push(QueueEntry {
            id: id.clone(),
            path,
            status: PreparationStatus::Unprepared,
        });
        self.counter = counter;
        Ok(id)
    }

    pub fn entries(&self) -> &[QueueEntry] {
        &self.entries
    }

    pub fn selected(&self) -> Option<&QueueEntryId> {
        self.selected.as_ref()
    }

    pub fn remove(&mut self, id: &QueueEntryId) -> Result<(), EngineError> {
        let index = self.index(id)?;
        self.entries.remove(index);
        self.covers.set(None, id, None);
        self.set_labels(id, None);
        if self.selected.as_ref() == Some(id) {
            self.selected = None;
        }
        Ok(())
    }

    /// Moves an entry to its final zero-based index in the queue.
    pub fn move_entry(&mut self, id: &QueueEntryId, new_index: usize) -> Result<(), EngineError> {
        let index = self.index(id)?;
        if new_index >= self.entries.len() {
            return Err(INVALID);
        }
        let entry = self.entries.remove(index);
        self.entries.insert(new_index, entry);
        Ok(())
    }

    pub fn select(&mut self, id: Option<QueueEntryId>) -> Result<(), EngineError> {
        if let Some(id) = &id {
            self.index(id)?;
        }
        self.selected = id;
        Ok(())
    }

    pub fn update_status(
        &mut self,
        id: &QueueEntryId,
        status: PreparationStatus,
    ) -> Result<(), EngineError> {
        let index = self.index(id)?;
        self.entries[index].status = status;
        if !matches!(status, PreparationStatus::Ready { .. }) {
            self.set_labels(id, None);
            self.covers.set(None, id, None);
        }
        Ok(())
    }

    fn index(&self, id: &QueueEntryId) -> Result<usize, EngineError> {
        self.entries
            .iter()
            .position(|entry| &entry.id == id)
            .ok_or(INVALID)
    }
}

pub(crate) fn validate_path(path: &str) -> Result<(), EngineError> {
    if path.is_empty() || path.len() > 1024 || path.contains('\0') {
        Err(INVALID)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_read_preserves_optional_detail() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let png = include_bytes!("../../earph-network/tests/fixtures/sendspin-album-96.png");
        let value = serde_json::json!({
            "width": 1, "height": 1, "rgba": "AQID/w==", "detail_png": STANDARD.encode(png)
        });
        let cover: TrackCover = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(cover.pixels().unwrap(), [1, 2, 3, 255]);
        assert_eq!(serde_json::to_value(cover).unwrap(), value);
    }

    #[test]
    fn current_and_reserved_covers_follow_entry_ids_and_stay_out_of_checkpoints() {
        let mut queue = LocalQueue::default();
        let a = queue.append("a.flac").unwrap();
        let b = queue.append("b.flac").unwrap();
        let c = queue.append("c.flac").unwrap();
        let image = Arc::new(TrackCover::from_pixels(1, 1, &[3, 5, 7, 255]).unwrap());
        queue.covers.set(Some(&a), &a, Some(image.clone()));
        queue.covers.set(Some(&a), &b, Some(image.clone()));
        queue.covers.set(Some(&b), &c, Some(image.clone()));
        assert!(queue.covers.get(&a).is_none());
        assert_eq!(queue.covers.get(&b).unwrap().image, image);
        assert_eq!(queue.covers.get(&c).unwrap().image, image);
        assert!(
            LocalQueue::restore(queue.snapshot())
                .unwrap()
                .covers
                .get(&b)
                .is_none()
        );
        queue
            .update_status(&b, PreparationStatus::Unprepared)
            .unwrap();
        assert!(queue.covers.get(&b).is_none());
        queue.remove(&c).unwrap();
        assert!(queue.covers.get(&c).is_none());
        assert!(TrackCover::from_pixels(0, 4, &[]).is_none());
        assert!(TrackCover::from_pixels(97, 1, &[0; 388]).is_none());
        assert!(
            TrackCover {
                width: 1,
                height: 1,
                rgba: "AAAAAAAA".into(),
                detail_png: None,
            }
            .pixels()
            .is_none()
        );
    }

    #[test]
    fn local_track_labels_fit_a_single_line_at_utf8_boundaries() {
        let long = format!("{}é🎵", "a".repeat(254));
        let labels = LocalTrackLabels::new(Some(&long), Some(" \u{202e}Ella\nFitzgerald \t"));
        assert_eq!(labels.title.as_deref(), Some(&long[..256]));
        assert_eq!(labels.artist.as_deref(), Some("Ella Fitzgerald"));
        assert_eq!(
            LocalTrackLabels::new(Some(" \u{2067}\0 "), None),
            LocalTrackLabels::default()
        );
    }

    #[test]
    fn displayed_tags_require_both_fields_and_accept_an_unknown_artist() {
        let labels = LocalTrackLabels::new(Some("Night Ferry"), None);
        assert_eq!(
            serde_json::from_value::<LocalTrackLabels>(serde_json::to_value(&labels).unwrap())
                .unwrap(),
            labels
        );
        assert!(
            serde_json::from_value::<LocalTrackLabels>(serde_json::json!({"title":"Night Ferry"}))
                .is_err()
        );
    }

    #[test]
    fn track_labels_follow_queue_identity_and_stay_out_of_checkpoints() {
        let mut queue = LocalQueue::default();
        let first = queue.append("a.wav").unwrap();
        let next = queue.append("b.wav").unwrap();
        let labels = Arc::new(LocalTrackLabels::new(Some("First track"), None));
        queue.set_labels(&first, Some(labels.clone()));
        queue.move_entry(&first, 1).unwrap();
        assert!(queue.display_page(0, 1).unwrap().labels.is_empty());
        assert_eq!(
            queue.display_page(1, 1).unwrap().labels.get(&first),
            Some(&labels)
        );
        let restored = LocalQueue::restore(queue.snapshot()).unwrap();
        assert!(restored.display_page(0, 2).unwrap().labels.is_empty());
        queue.remove(&next).unwrap();
        queue.remove(&first).unwrap();
        assert!(queue.labels.is_empty());
    }

    #[test]
    fn restored_entries_require_fresh_preparation() {
        let mut queue = LocalQueue::default();
        let id = queue.append("file.wav").unwrap();
        queue
            .update_status(
                &id,
                PreparationStatus::Failed {
                    code: ErrorCode::AssetInvalid,
                },
            )
            .unwrap();
        let restored = LocalQueue::restore(queue.snapshot()).unwrap();
        assert_eq!(restored.entries()[0].id, id);
        assert_eq!(restored.entries()[0].status, PreparationStatus::Unprepared);
    }

    #[test]
    fn exhausted_identity_counter_rejects_append_without_mutation() {
        let mut queue = LocalQueue::default();
        let selected = queue.append("kept.wav").unwrap();
        queue.select(Some(selected.clone())).unwrap();
        queue.counter = u64::MAX;
        let before = queue.entries().to_vec();
        assert_eq!(
            queue.append("rejected.wav").unwrap_err().code,
            ErrorCode::ResourceBudgetExceeded
        );
        assert_eq!(queue.entries(), before);
        assert_eq!(queue.selected(), Some(&selected));
        assert_eq!(queue.counter, u64::MAX);
    }

    #[test]
    fn rejected_path_does_not_consume_an_identity() {
        let mut queue = LocalQueue::default();
        assert!(queue.append("").is_err());
        assert_eq!(queue.counter, 0);
        queue.append("accepted.wav").unwrap();
        assert_eq!(queue.counter, 1);
    }
}
