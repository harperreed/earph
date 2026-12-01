// ABOUTME: Reads public server selectors for an explicit session-only desktop launch.
// ABOUTME: Binds every choice to the runtime and store that supplied it.
use earph_engine::sendspin_launch::{self, PairedReadError};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(super) struct Selection {
    pub server: String,
    pub key: String,
    pub keychain: Option<String>,
}

impl Selection {
    pub fn check(&self, runtime: &Path) -> Result<(), String> {
        sendspin_launch::address(&self.server).map_err(|e| e.message.to_owned())?;
        if !sendspin_launch::paired_servers(
            runtime,
            self.keychain.as_deref(),
            &AtomicBool::new(false),
        )?
        .contains(&self.key)
        {
            return Err(
                "The selected server is no longer in this store. Read paired servers again.".into(),
            );
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Paired {
    cancel: Arc<AtomicBool>,
    pub read_id: Option<earph_core::ids::RequestId>,
    source: Option<(String, Option<String>)>,
    catalog: Option<Result<Vec<String>, PairedReadError>>,
    read: Option<JoinHandle<Result<Vec<String>, PairedReadError>>>,
}

impl Paired {
    pub fn read(
        &mut self,
        read_id: earph_core::ids::RequestId,
        runtime: String,
        keychain: Option<String>,
        authorize_after: Option<earph_core::ids::RequestId>,
    ) -> Result<(), String> {
        if self.read.is_some() {
            return Err("A paired server read is already pending".into());
        }
        if let Some(previous) = &authorize_after
            && (self.read_id.as_ref() != Some(previous)
                || previous == &read_id
                || !self.read_error().is_some_and(|e| e.can_authorize)
                || !self
                    .source
                    .as_ref()
                    .is_some_and(|(r, k)| r == &runtime && k == &keychain))
        {
            return Err("Check access to the selected keychain again.".into());
        }
        self.cancel.store(false, Ordering::Release);
        let cancel = self.cancel.clone();
        self.catalog = None;
        self.read_id = Some(read_id);
        self.source = Some((runtime.clone(), keychain.clone()));
        match thread::Builder::new()
            .name("earph-paired-servers".into())
            .spawn(move || {
                let read = if authorize_after.is_some() {
                    sendspin_launch::authorize_paired_servers
                } else {
                    sendspin_launch::read_paired_servers
                };
                read(Path::new(&runtime), keychain.as_deref(), &cancel)
            }) {
            Ok(worker) => self.read = Some(worker),
            Err(_) => {
                let error = "Cannot start paired server read";
                self.catalog = Some(Err(PairedReadError {
                    message: error.into(),
                    can_authorize: false,
                }));
                return Err(error.into());
            }
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        if !self.read.as_ref()?.is_finished() {
            return None;
        }
        let result = self.read.take()?.join().unwrap_or_else(|_| {
            Err(PairedReadError {
                message: "Paired server read failed".into(),
                can_authorize: false,
            })
        });
        let outcome = result.as_ref().map(|_| ()).map_err(|e| e.message.clone());
        self.catalog = Some(result);
        Some(outcome)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn reading(&self) -> bool {
        self.read.is_some()
    }
    pub fn servers(&self) -> &[String] {
        self.catalog
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map_or(&[], Vec::as_slice)
    }
    pub fn read_error(&self) -> Option<&PairedReadError> {
        self.catalog.as_ref()?.as_ref().err()
    }
    pub fn read_status(&self) -> &'static str {
        match &self.catalog {
            Some(Ok(_)) => "ready",
            Some(Err(_)) => "failed",
            None if self.reading() => "reading",
            None => "idle",
        }
    }
    pub fn has_server(&self, runtime: &str, keychain: Option<&str>, key: &str) -> bool {
        self.source
            .as_ref()
            .is_some_and(|(r, k)| r == runtime && k.as_deref() == keychain)
            && self.servers().iter().any(|server_key| server_key == key)
    }
    pub fn selected(
        &self,
        runtime: &str,
        keychain: Option<String>,
        server: String,
        key: String,
    ) -> Result<Selection, String> {
        if !self.has_server(runtime, keychain.as_deref(), &key) {
            return Err("Read paired servers from this store and select a stored identity".into());
        }
        sendspin_launch::address(&server).map_err(|e| e.message.to_owned())?;
        Ok(Selection {
            server,
            key,
            keychain,
        })
    }
}

impl Drop for Paired {
    fn drop(&mut self) {
        self.cancel();
        if let Some(read) = self.read.take() {
            let _ = read.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::ids::RequestId;

    #[test]
    fn permission_retry_belongs_to_the_failed_read_and_selected_store() {
        let mut paired = Paired {
            read_id: Some(RequestId::new("failed").unwrap()),
            source: Some(("/tmp/rt".into(), Some("/tmp/store".into()))),
            catalog: Some(Err(PairedReadError {
                message: "Permission needed".into(),
                can_authorize: true,
            })),
            cancel: Default::default(),
            read: None,
        };
        for (next, previous, runtime, store) in [
            ("new", "older", "/tmp/rt", "/tmp/store"),
            ("failed", "failed", "/tmp/rt", "/tmp/store"),
            ("new", "failed", "/tmp/another", "/tmp/store"),
            ("new", "failed", "/tmp/rt", "/tmp/another"),
        ] {
            assert!(
                paired
                    .read(
                        RequestId::new(next).unwrap(),
                        runtime.into(),
                        Some(store.into()),
                        Some(RequestId::new(previous).unwrap())
                    )
                    .is_err()
            );
            assert_eq!(paired.read_status(), "failed");
            assert!(!paired.reading());
        }
    }
}
