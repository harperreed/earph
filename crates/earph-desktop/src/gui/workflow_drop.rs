// ABOUTME: Adds dropped local paths in order through the normal fenced queue edit.
// ABOUTME: Classifies paths off the window thread and waits for each exact owner receipt.
use super::*;
use std::collections::VecDeque;

const MAX_DROPPED_PATHS: usize = 1024;

#[derive(Default)]
pub(super) struct DroppedFiles {
    batch: Option<Batch>,
    metadata: Option<JoinHandle<Result<VecDeque<Command>, String>>>,
}

struct Batch {
    owner: OwnerId,
    minimum_revision: u64,
    zone: ZoneId,
    admitted: usize,
    paths: Vec<String>,
    commands: VecDeque<Command>,
    request: Option<RequestId>,
}

impl DroppedFiles {
    pub(super) fn cancel(&mut self) {
        self.batch = None;
        // A stalled filesystem read retains this one slot until its thread exits.
    }
}

impl GuiController {
    pub(in crate::gui) fn drop_music(&mut self, files: Vec<eframe::egui::DroppedFileHandle>) {
        if let Err(error) = self.accept_drop(files) {
            self.error = Some(error);
        }
    }

    fn accept_drop(&mut self, files: Vec<eframe::egui::DroppedFileHandle>) -> Result<(), String> {
        let state = self.state().ok_or("Connect before dropping music.")?;
        let owner = state
            .owner_id
            .clone()
            .ok_or("Connect before dropping music.")?;
        let minimum_revision = state.revision;
        let zone = state.zone_id.clone();
        if !self.connected || self.closing || self.quit.is_some() {
            return Err("Connect before dropping music.".into());
        }
        if let Some(batch) = &self.dropped_files.batch {
            if batch.owner != owner || batch.zone != zone {
                return Err("The player changed. Drop the music again.".into());
            }
        } else if !self.queue_edit_available() || self.dropped_files.metadata.is_some() {
            return Err("Wait for the queue to refresh, then drop the music again.".into());
        }
        let admitted = self
            .dropped_files
            .batch
            .as_ref()
            .map_or(0, |batch| batch.admitted);
        if files.len() > MAX_DROPPED_PATHS - admitted {
            return Err("Drop at most 1024 paths in one queue import.".into());
        }
        let paths = files
            .iter()
            .map(|file| {
                let path = file.path();
                let text = path
                    .to_str()
                    .filter(|s| s.len() <= 1024 && !s.contains('\0'));
                if !path.is_absolute() {
                    return Err("Drop local files or folders with an absolute path.");
                }
                text.map(str::to_owned)
                    .ok_or("A dropped path cannot be represented in the queue.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let batch = self.dropped_files.batch.get_or_insert_with(|| Batch {
            owner,
            minimum_revision,
            zone,
            admitted: 0,
            paths: Vec::new(),
            commands: VecDeque::new(),
            request: None,
        });
        batch.admitted += paths.len();
        batch.paths.extend(paths);
        Ok(())
    }

    pub(super) fn poll_dropped_files(&mut self) {
        let mut drops = std::mem::take(&mut self.dropped_files);
        if let Err(message) = drops.advance(self) {
            if let Some(id) = drops
                .batch
                .as_ref()
                .and_then(|batch| batch.request.as_ref())
            {
                let matches_request = |task: &Task| matches!(task, Task::Preflight { mutation_id, .. } if mutation_id == id);
                if self.waiting_edit.as_ref().is_some_and(matches_request) {
                    self.waiting_edit = None;
                }
                if let Some((_, task)) = self.pending.as_mut()
                    && matches_request(task)
                {
                    *task = Task::Before;
                }
            }
            drops.cancel();
            self.error = Some(message);
        }
        self.dropped_files = drops;
    }
}

impl DroppedFiles {
    fn advance(&mut self, gui: &mut GuiController) -> Result<(), String> {
        if self.metadata.as_ref().is_some_and(|job| job.is_finished()) {
            let result = self.metadata.take().unwrap().join();
            if let Some(batch) = &mut self.batch {
                batch
                    .commands
                    .extend(result.map_err(|_| "The dropped files could not be read.")??);
            }
        }
        let Some(batch) = &mut self.batch else {
            return Ok(());
        };
        if !gui.connected
            || gui.closing
            || gui.quit.is_some()
            || gui.state().is_none_or(|state| {
                state.owner_id.as_ref() != Some(&batch.owner) || state.zone_id != batch.zone
            })
        {
            return Err(
                "The player connection changed. Remaining dropped paths were not added.".into(),
            );
        }
        if let Some(id) = &batch.request {
            if let Some(record) = gui.model().record(id) {
                if record.owner_changed || record.presentation == Presentation::Uncertain {
                    return Err("The player could not confirm the last dropped path. Check the queue before adding more.".into());
                }
                if record.in_flight
                    || matches!(
                        record.presentation,
                        Presentation::Queued | Presentation::Accepted
                    )
                {
                    return Ok(());
                }
                let Some(Ok(Reply::Receipt(receipt))) = &record.outcome else {
                    return Err("The queue import stopped. Inspect the last queue request.".into());
                };
                if record.presentation != Presentation::Applied {
                    let reason = receipt
                        .error
                        .as_ref()
                        .map_or("The player refused a dropped path.", |error| {
                            error.message.as_str()
                        });
                    return Err(format!("Queue import stopped. {reason}"));
                }
                batch.minimum_revision = receipt.revision;
                batch.request = None;
            } else {
                let preflight = |task: &Task| matches!(task, Task::Preflight { mutation_id, .. } if mutation_id == id);
                if gui.waiting_edit.as_ref().is_some_and(preflight)
                    || gui.pending.as_ref().is_some_and(|(_, t)| preflight(t))
                {
                    return Ok(());
                }
                return Err("The queue changed before a dropped path could be added. Check the queue and try again.".into());
            }
        }
        if batch.commands.is_empty() {
            if self.metadata.is_some() {
                return Ok(());
            }
            if batch.paths.is_empty() {
                self.batch = None;
                return Ok(());
            }
            let paths = std::mem::take(&mut batch.paths);
            self.metadata = Some(
                thread::Builder::new()
                    .name("earph-drop-metadata".into())
                    .spawn(move || classify(paths))
                    .map_err(|_| "Could not start reading the dropped paths.")?,
            );
            return Ok(());
        }
        if !gui.queue_edit_available() || gui.play_local_pending() {
            return Ok(());
        }
        let basis = gui.queue_basis.as_ref().unwrap().clone();
        if basis.revision < batch.minimum_revision {
            return Ok(());
        }
        let command = batch.commands.pop_front().unwrap();
        batch.request = Some(gui.queue_edit(basis, command)?);
        Ok(())
    }
}

fn classify(paths: Vec<String>) -> Result<VecDeque<Command>, String> {
    paths
        .into_iter()
        .map(|path| {
            let metadata = std::fs::metadata(&path)
                .map_err(|error| format!("Could not read dropped path {path}: {error}"))?;
            if metadata.is_file() {
                Ok(Command::QueueAppend { path })
            } else if metadata.is_dir() {
                Ok(Command::QueueAppendDirectory { path })
            } else {
                Err(format!(
                    "Dropped path is not a regular file or folder: {path}"
                ))
            }
        })
        .collect()
}
