// ABOUTME: Starts bounded background writers for native error and retirement records.
// ABOUTME: Keeps blocked diagnostic I/O off the playback worker.
use std::{io, sync::mpsc};

pub(crate) const FAULT_DIAGNOSTICS: usize = 32;
pub(crate) struct FaultReporter<T> {
    sender: std::sync::OnceLock<std::sync::mpsc::SyncSender<T>>,
    initialization: std::sync::Mutex<()>,
}
impl<T> FaultReporter<T> {
    pub(crate) const fn new() -> Self {
        Self {
            sender: std::sync::OnceLock::new(),
            initialization: std::sync::Mutex::new(()),
        }
    }
    pub(crate) fn get(&self) -> Option<&std::sync::mpsc::SyncSender<T>> {
        self.sender.get()
    }
    pub(crate) fn get_or_start(
        &self,
        start: impl FnOnce() -> std::io::Result<std::sync::mpsc::SyncSender<T>>,
    ) -> std::io::Result<&std::sync::mpsc::SyncSender<T>> {
        if let Some(sender) = self.get() {
            return Ok(sender);
        }
        let _initialization = self
            .initialization
            .lock()
            .map_err(|_| std::io::Error::other("native diagnostics initialization lock failed"))?;
        if let Some(sender) = self.get() {
            return Ok(sender);
        }
        let sender = start()?;
        Ok(self.sender.get_or_init(|| sender))
    }
}

pub(crate) fn spawn<T: Send + 'static>(
    mut write: impl FnMut(T) -> io::Result<()> + Send + 'static,
) -> io::Result<mpsc::SyncSender<T>> {
    let (sender, receiver) = mpsc::sync_channel(FAULT_DIAGNOSTICS);
    // This process-owned writer may block on stderr. Playback never waits for it or joins it.
    std::thread::Builder::new()
        .name("earph-native-diagnostics".into())
        .spawn(move || {
            for record in receiver {
                if write(record).is_err() {
                    break;
                }
            }
        })?;
    Ok(sender)
}
