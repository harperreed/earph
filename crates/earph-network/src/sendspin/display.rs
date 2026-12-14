// ABOUTME: Applies authenticated track and artwork updates for the active display roles.
// ABOUTME: Drops withdrawn roles and publishes only the current display across the worker boundary.
use crate::sendspin::{
    DriverError,
    artwork::{self, AlbumImage, ArtworkReceiver},
};
use earph_core::{queue::TrackCover, sendspin_control::SendspinNowPlaying};
use earph_sendspin::{
    message::{Complete, Envelope},
    metadata::{MetadataUpdate, TrackTimeline},
};
use std::{
    sync::{Arc, mpsc},
    thread,
};

#[derive(Default)]
pub(super) struct Receiver {
    metadata: Option<TrackTimeline>,
    artwork: Option<ArtworkReceiver>,
    decoder: Option<Decoder>,
}
/// Owns one decode at a time for the connection, including across role changes.
struct Decoder {
    requests: Option<mpsc::SyncSender<AlbumImage>>,
    results: mpsc::Receiver<Option<TrackCover>>,
    thread: Option<thread::JoinHandle<()>>,
    busy: bool,
}
impl Decoder {
    fn start(
        decode: impl Fn(AlbumImage) -> Option<TrackCover> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (requests, jobs) = mpsc::sync_channel(1);
        let (completed, results) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("earph-cover".into())
            .spawn(move || {
                while let Ok(bytes) = jobs.recv() {
                    if completed.send(decode(bytes)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            results,
            thread: Some(thread),
            busy: false,
        })
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
#[derive(Clone, Default)]
pub struct Display {
    pub track: Option<SendspinNowPlaying>,
    pub cover: Option<Arc<TrackCover>>,
}
impl std::fmt::Debug for Display {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Display")
            .field("track", &self.track.is_some())
            .field("cover", &self.cover.is_some())
            .finish()
    }
}
impl Receiver {
    pub fn activate(&mut self, metadata: bool, artwork: bool) {
        if metadata {
            self.metadata.get_or_insert_with(Default::default);
        } else {
            self.metadata = None;
        }
        if artwork {
            self.artwork.get_or_insert_with(Default::default);
        } else {
            self.artwork = None;
        }
    }

    /// A state may contain metadata and controller updates in the same message.
    pub fn receive(&mut self, message: &Complete, now: Option<i64>) -> Result<bool, DriverError> {
        if (8..=11).contains(&message.id) {
            if let Some(artwork) = self.artwork.as_mut() {
                artwork
                    .receive_record(message.id, &message.body)
                    .map_err(|_| DriverError::Protocol)?;
            }
            return Ok(true);
        }
        if message.id != 0 || (self.metadata.is_none() && self.artwork.is_none()) {
            return Ok(false);
        }
        let env = Envelope::parse(&message.body).map_err(|_| DriverError::Protocol)?;
        let mut handled = false;
        if let Some(timeline) = self.metadata.as_mut()
            && let Some(update) = MetadataUpdate::decode(&env)
        {
            match update {
                Ok(update) => timeline.receive(update, now),
                Err(_) => *timeline = TrackTimeline::default(),
            }
            handled = true;
        }
        if let Some(artwork) = self.artwork.as_mut() {
            match env.kind.as_str() {
                "stream/start" => {
                    if let Some(info) = env.payload.get("artwork") {
                        artwork.start(info).map_err(|_| DriverError::Protocol)?;
                    }
                }
                "stream/end"
                    if env.payload.get("roles").is_none_or(|list| {
                        list.as_array()
                            .is_some_and(|v| v.iter().any(|r| r == "artwork"))
                    }) =>
                {
                    artwork.end().map_err(|_| DriverError::Protocol)?;
                }
                _ => {}
            }
        }
        Ok(handled)
    }
    /// Poll outside the shared observation lock. A dead decoder retires only its image.
    pub fn tick(&mut self, now: Option<i64>) -> Display {
        self.poll_decode();
        self.advance(now)
    }

    fn poll_decode(&mut self) {
        if let Some(decoder) = &mut self.decoder
            && decoder.busy
        {
            let cover = match decoder.results.try_recv() {
                Ok(cover) => {
                    decoder.busy = false;
                    cover
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.decoder = None;
                    None
                }
            };
            if let Some(artwork) = &mut self.artwork {
                artwork.finish_decode(cover);
            }
        }

        let Some(artwork) = &mut self.artwork else {
            return;
        };
        let Some(bytes) = artwork.take_encoded() else {
            return;
        };
        if self.decoder.is_none() {
            self.decoder = Decoder::start(artwork::decode).ok();
        }
        if let Some(decoder) = &mut self.decoder
            && decoder
                .requests
                .as_ref()
                .expect("a live decoder owns its sender")
                .try_send(bytes)
                .is_ok()
        {
            decoder.busy = true;
        } else {
            self.decoder = None;
            artwork.finish_decode(None);
        }
    }

    pub fn advance(&mut self, now: Option<i64>) -> Display {
        if let Some(timeline) = self.metadata.as_mut() {
            timeline.advance(now);
        }
        let track = self.metadata.as_ref().and_then(TrackTimeline::current);
        if let (Some(artwork), Some(now)) = (&mut self.artwork, now) {
            artwork.advance(now);
        }
        Display {
            track: track.map(|t| SendspinNowPlaying {
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: t.album.clone(),
                position_ms: t.position_ms(now),
                duration_ms: t.progress.map(|p| p.duration_ms).filter(|&v| v != 0),
            }),
            cover: self.artwork.as_ref().and_then(|a| a.current()).cloned(),
        }
    }
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;
