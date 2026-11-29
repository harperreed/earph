// ABOUTME: Reads plain-text track information from an authenticated Sendspin metadata state.
// ABOUTME: Applies complete replacements and bounds retained track text.
use crate::message::Envelope;
use std::sync::Arc;

pub const ROLE: &str = "metadata@v1";

#[derive(Clone, Default, PartialEq, Eq)]
pub struct MetadataUpdate {
    pub timestamp_us: i64,
    pub title: Option<Arc<str>>,
    pub artist: Option<Arc<str>>,
    pub album: Option<Arc<str>>,
    pub progress: Option<TrackProgress>,
}

impl MetadataUpdate {
    /// Other messages leave current and scheduled metadata untouched.
    pub fn decode(envelope: &Envelope) -> Option<Result<Self, &'static str>> {
        if envelope.kind != "server/state" {
            return None;
        }
        let metadata = envelope.payload.get("metadata")?;
        Some((|| {
            let field = |name: &str| {
                metadata
                    .get(name)
                    .map(|v| {
                        v.as_str()
                            .map(|s| Arc::from(&s[..s.floor_char_boundary(255)]))
                            .ok_or("invalid metadata text")
                    })
                    .transpose()
            };
            Ok(Self {
                timestamp_us: metadata
                    .get("timestamp")
                    .and_then(|v| v.as_i64())
                    .ok_or("invalid metadata timestamp")?,
                title: field("title")?,
                artist: field("artist")?,
                album: field("album")?,
                progress: metadata
                    .get("progress")
                    .map(|v| {
                        Ok::<_, &'static str>(TrackProgress {
                            position_ms: v["track_progress"]
                                .as_u64()
                                .ok_or("invalid track position")?,
                            duration_ms: v["track_duration"]
                                .as_u64()
                                .ok_or("invalid track duration")?,
                            speed: v["playback_speed"]
                                .as_i64()
                                .ok_or("invalid playback speed")?,
                        })
                    })
                    .transpose()?,
            })
        })())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TrackProgress {
    pub position_ms: u64,
    pub duration_ms: u64,
    pub speed: i64,
}

impl MetadataUpdate {
    pub fn position_ms(&self, server_now_us: Option<i64>) -> Option<u64> {
        let progress = self.progress?;
        let now = server_now_us.unwrap_or(self.timestamp_us);
        let elapsed_us = i128::from(now) - i128::from(self.timestamp_us);
        let advanced = elapsed_us.saturating_mul(i128::from(progress.speed)) / 1_000_000;
        let position = i128::from(progress.position_ms).saturating_add(advanced);
        let limit = if progress.duration_ms == 0 {
            u64::MAX
        } else {
            progress.duration_ms
        };
        Some(position.clamp(0, i128::from(limit)) as u64)
    }
}

/// A state becomes current only after the server clock reaches its timestamp.
#[derive(Clone, Default)]
pub struct TrackTimeline {
    current: Option<MetadataUpdate>,
    pending: Option<MetadataUpdate>,
}
impl TrackTimeline {
    pub fn current(&self) -> Option<&MetadataUpdate> {
        self.current.as_ref()
    }
    pub fn receive(&mut self, next: MetadataUpdate, server_now_us: Option<i64>) {
        self.advance(server_now_us);
        if server_now_us.is_some_and(|now| next.timestamp_us <= now) {
            self.current = Some(next);
            self.pending = None;
        } else {
            self.pending = Some(next);
        }
    }
    pub fn advance(&mut self, server_now_us: Option<i64>) {
        if self
            .pending
            .as_ref()
            .zip(server_now_us)
            .is_some_and(|(next, now)| next.timestamp_us <= now)
        {
            self.current = self.pending.take();
        }
    }
}
impl std::fmt::Debug for TrackTimeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrackTimeline")
            .field("current", &self.current.is_some())
            .field("pending", &self.pending.is_some())
            .finish()
    }
}
