// ABOUTME: Validates the Sendspin peer and selects a native credential store for both launchers.
// ABOUTME: Projects only public server selectors from the native store for desktop setup.
use crate::sendspin_credentials::StoreConfiguration;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use earph_core::{EngineError, ErrorCode, ids::OwnerId};
use earph_credentials::NativeConfig;
use earph_network::sendspin::SendspinConnectPermit;
use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

fn invalid(message: &'static str) -> EngineError {
    EngineError::new(ErrorCode::AssetInvalid, message)
}

pub fn address(server: &str) -> Result<IpAddr, EngineError> {
    if server.starts_with("wss://") {
        return Err(invalid(
            "a wss:// server is refused: this player has no TLS. Use ws://IP:PORT/PATH",
        ));
    }
    // The URL can contain a password. Report the required form without echoing the input.
    let shape = invalid(
        "the server must look like ws://IP:PORT/PATH, with a numeric IP address and a port",
    );
    let (authority, _) = server
        .strip_prefix("ws://")
        .and_then(|rest| rest.split_once('/'))
        .ok_or(shape)?;
    let (host, _) = authority.rsplit_once(':').ok_or(shape)?;
    let ip = host.trim_matches(['[', ']']).parse().map_err(|_| shape)?;
    SendspinConnectPermit::new(
        OwnerId::new("earph-cli")?, 1, 1, Instant::now() + Duration::from_secs(60), server, vec![ip]
    ).map_err(|_| invalid("the Engine refuses this server address. It refuses loopback, link-local, 100.64.0.0/10, and other special-purpose addresses. Use the server's local network address as ws://IP:PORT/PATH"))?;
    Ok(ip)
}

pub fn public_key(encoded: &str) -> Result<[u8; 32], EngineError> {
    URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(invalid(
            "--server-key must be the server's public key: 43 characters of URL-safe base64",
        ))
}

pub fn store(
    runtime: &Path,
    helper: Option<&str>,
    named: Option<&str>,
    lock: Option<&str>,
) -> Result<StoreConfiguration, EngineError> {
    let helper = match helper {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe()
            .map_err(|_| {
                EngineError::new(ErrorCode::InternalFault, "cannot locate this executable")
            })?
            .with_file_name("earph-credential-helper"),
    };
    let helper = helper
        .canonicalize()
        .map_err(|_| invalid("cannot find the credential helper; pass --credential-helper PATH"))?;
    let named = named
        .map(str::to_owned)
        .or_else(|| {
            std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .ok()
                .filter(|_| !cfg!(target_os = "macos"))
        })
        .filter(|name| !name.is_empty());
    let native = if cfg!(target_os = "macos") {
        let path = PathBuf::from(named.ok_or(invalid(
            "pass --credential-store KEYCHAIN-FILE: the keychain that holds the Sendspin identity",
        ))?);
        if !path.is_absolute() {
            return Err(invalid(
                "--credential-lock and a keychain file must be absolute paths",
            ));
        }
        NativeConfig::Keychain { path }
    } else {
        NativeConfig::SecretService { address: named.ok_or(invalid("pass --credential-store D-BUS-ADDRESS: the bus of the keyring that holds the Sendspin identity. DBUS_SESSION_BUS_ADDRESS is unset"))? }
    };
    let lock_path = lock.map_or_else(|| runtime.join("sendspin-credentials.lock"), PathBuf::from);
    if !lock_path.is_absolute() {
        return Err(invalid(
            "--credential-lock and a keychain file must be absolute paths",
        ));
    }
    Ok(StoreConfiguration {
        helper,
        native,
        lock_path,
        operation_timeout: Duration::from_secs(10),
    })
}

/// Pins the private runtime directory for setup and subsequent catalog reads.
pub fn setup_runtime(path: &Path) -> Result<PathBuf, EngineError> {
    crate::runtime::directory(path, true).map_err(|_| invalid("Choose a private Engine runtime"))
}

/// Explicit desktop store read. Only current public identities leave this function.
pub fn paired_servers(
    runtime: &Path,
    keychain: Option<&str>,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<Vec<String>, String> {
    read_paired_servers(runtime, keychain, cancelled).map_err(|e| e.message)
}

#[derive(Debug)]
pub struct PairedReadError {
    pub message: String,
    pub can_authorize: bool,
}
impl PairedReadError {
    fn new(message: &str) -> Self {
        Self {
            message: message.to_owned(),
            can_authorize: false,
        }
    }
}

pub fn read_paired_servers(
    runtime: &Path,
    keychain: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Vec<String>, PairedReadError> {
    catalog(runtime, keychain, cancelled, false)
}

/// The desktop calls this only when the user requests Keychain access.
pub fn authorize_paired_servers(
    runtime: &Path,
    keychain: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Vec<String>, PairedReadError> {
    if !cfg!(target_os = "macos") {
        return Err(PairedReadError::new("Keychain access requires macOS."));
    }
    catalog(runtime, keychain, cancelled, true)
}

fn catalog(
    runtime: &Path,
    keychain: Option<&str>,
    cancelled: &AtomicBool,
    authorize: bool,
) -> Result<Vec<String>, PairedReadError> {
    if !cfg!(target_os = "macos") && keychain.is_some() {
        return Err(PairedReadError::new(
            "Use the current desktop Secret Service session",
        ));
    }
    let runtime = setup_runtime(runtime).map_err(|error| PairedReadError::new(error.message))?;
    let configuration =
        store(&runtime, None, keychain, None).map_err(|e| PairedReadError::new(e.message))?;
    catalog_in_store(configuration, cancelled, authorize)
}

/// Reads public server keys from the native store selected by the caller.
pub fn saved_server_keys(
    configuration: StoreConfiguration,
    cancelled: &AtomicBool,
) -> Result<Vec<String>, String> {
    catalog_in_store(configuration, cancelled, false).map_err(|error| error.message)
}

fn catalog_in_store(
    configuration: StoreConfiguration,
    cancelled: &AtomicBool,
    authorize: bool,
) -> Result<Vec<String>, PairedReadError> {
    use earph_credentials::CredentialStore;
    let mut store = CredentialStore::open(
        configuration.helper,
        configuration.native,
        &configuration.lock_path,
        configuration.operation_timeout,
    )
    .map_err(store_read_error)?;
    let result = if authorize {
        store.authorize_paired_servers(cancelled)
    } else {
        store.paired_servers(cancelled)
    };
    let keys = match result {
        Ok(keys) => keys,
        Err(earph_credentials::StoreError::Missing) => return Ok(Vec::new()),
        Err(error) => return Err(store_read_error(error)),
    };
    Ok(keys
        .into_iter()
        .map(|key| URL_SAFE_NO_PAD.encode(key))
        .collect())
}

fn store_read_error(error: earph_credentials::StoreError) -> PairedReadError {
    use earph_credentials::StoreError::*;
    let message = match error {
        Missing => "This store has no Earph identity. Choose the store used for pairing.",
        Locked => "Unlock the selected credential store and read paired servers again.",
        PermissionRequired => {
            "Earph needs permission to read its saved pairing. In the macOS prompt, choose Always Allow to use it for playback."
        }
        Unavailable => "The selected credential store is unavailable.",
        Ambiguous => "The store holds multiple Earph identities. Resolve them before continuing.",
        InvalidDocument => "The stored Earph identity cannot be read.",
        Uncertain => "An earlier credential change is unconfirmed. Reconcile it before setup.",
        Busy => "The credential store is busy. Wait for its current operation to finish.",
        Cancelled => "The paired server read was cancelled.",
    };
    PairedReadError {
        message: message.into(),
        can_authorize: error == PermissionRequired,
    }
}

/// Supplies the same public room name during pairing and playback.
pub fn client_hello() -> serde_json::Value {
    let configured = std::env::var("EARPH_SENDSPIN_NAME").ok();
    named_hello(configured.as_deref())
}

fn named_hello(name: Option<&str>) -> serde_json::Value {
    let name = name
        .map(str::trim)
        .filter(|value| {
            !value.is_empty() && value.len() <= 96 && !value.chars().any(char::is_control)
        })
        .unwrap_or("Earph");
    serde_json::json!({"name":name,"supported_roles":[]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_credentials::StoreError;

    #[test]
    fn room_name_is_bounded_and_shared_with_pairing() {
        assert_eq!(named_hello(Some(" Studio "))["name"], "Studio");
        for invalid in [None, Some(""), Some("line\nbreak"), Some(&"x".repeat(97))] {
            assert_eq!(named_hello(invalid)["name"], "Earph");
        }
    }

    #[test]
    fn offers_keychain_approval_only_for_an_item_access_failure() {
        assert!(store_read_error(StoreError::PermissionRequired).can_authorize);
        for other in [
            StoreError::Locked,
            StoreError::Ambiguous,
            StoreError::InvalidDocument,
            StoreError::Uncertain,
            StoreError::Unavailable,
        ] {
            assert!(!store_read_error(other).can_authorize);
        }
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn explicit_approval_refuses_before_runtime_creation() {
        let missing =
            std::env::temp_dir().join(format!("earph-no-keychain-{}", std::process::id()));
        let error =
            authorize_paired_servers(&missing, None, &std::sync::atomic::AtomicBool::new(false))
                .unwrap_err();
        assert!(!error.can_authorize);
        assert!(!missing.exists());
    }
}
