// ABOUTME: Reads public server selectors for an explicit session-only desktop launch.
// ABOUTME: Binds every choice to the runtime and store that supplied it.
use earph_engine::sendspin_launch;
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
    servers: Vec<String>,
    read: Option<JoinHandle<Result<Vec<String>, String>>>,
}

impl Paired {
    pub fn read(
        &mut self,
        read_id: earph_core::ids::RequestId,
        runtime: String,
        keychain: Option<String>,
    ) -> Result<(), String> {
        if self.read.is_some() {
            return Err("A paired server read is already pending".into());
        }
        self.cancel.store(false, Ordering::Release);
        let cancel = self.cancel.clone();
        self.servers.clear();
        self.read_id = Some(read_id);
        self.source = Some((runtime.clone(), keychain.clone()));
        self.read = Some(
            thread::Builder::new()
                .name("earph-paired-servers".into())
                .spawn(move || {
                    sendspin_launch::paired_servers(
                        Path::new(&runtime),
                        keychain.as_deref(),
                        &cancel,
                    )
                })
                .map_err(|_| "Cannot start paired server read")?,
        );
        Ok(())
    }
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        if !self.read.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.read
                .take()?
                .join()
                .map_err(|_| String::from("Paired server read failed"))
                .and_then(|result| result)
                .and_then(|servers| {
                    self.servers = servers;
                    if self.servers.is_empty() {
                        Err("This store has no paired servers".into())
                    } else {
                        Ok(())
                    }
                }),
        )
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn reading(&self) -> bool {
        self.read.is_some()
    }
    pub fn servers(&self) -> &[String] {
        &self.servers
    }
    pub fn selected(
        &self,
        runtime: &str,
        keychain: Option<String>,
        server: String,
        key: String,
    ) -> Result<Selection, String> {
        if !self
            .source
            .as_ref()
            .is_some_and(|(r, k)| r == runtime && *k == keychain)
            || !self.servers.contains(&key)
        {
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
