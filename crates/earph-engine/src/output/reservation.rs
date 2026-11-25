// ABOUTME: Reserves one exact backend endpoint across same-user Engine runtimes.
// ABOUTME: Keeps a stable lock inode so waiting and newly opened handles always contend.
use crate::runtime::{self, OwnerLock};
use earph_core::{
    EngineError, ErrorCode,
    control::{OutputBackend, OutputConfiguration},
};
use std::{fs::TryLockError, path::Path, sync::Arc};

pub(super) fn acquire(config: &OutputConfiguration) -> Result<Arc<OwnerLock>, EngineError> {
    let uid = rustix::process::geteuid().as_raw();
    let root = runtime::directory(&Path::new("/tmp").join(format!("earph-output-{uid}")), true)?;
    let backend = match config.backend {
        OutputBackend::Alsa => "alsa",
        OutputBackend::CoreAudio => "coreaudio",
    };
    let digest = runtime::digest(config.endpoint.as_bytes());
    let file = runtime::open_lock(&root.join(format!("{backend}-{digest}")))?;
    OwnerLock::try_acquire(file)
        .map(Arc::new)
        .map_err(|failure| match failure {
            TryLockError::WouldBlock => EngineError::new(
                ErrorCode::SourceBusy,
                "another Engine owns this output; select another endpoint or stop its owner",
            ),
            TryLockError::Error(_) => runtime::IO,
        })
}
