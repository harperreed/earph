// ABOUTME: Provides deterministic offline tools for engine qualification.
// ABOUTME: Keeps filesystem access and evidence work outside the audio core.
#![forbid(unsafe_code)]
pub mod catalog;
pub mod evidence;
pub mod fixture;
pub mod gate;
pub mod inventory;
pub mod package;
pub mod render;
pub mod sbom;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;
pub mod virtual_output;

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

/// Publishes a complete JSON file through a synced sibling temporary file.
pub fn atomic_json<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    let temporary = path.with_extension("json.partial");
    let mut file =
        File::create_new(&temporary).map_err(|_| "cannot create report temporary file")?;
    file.write_all(&serde_json::to_vec_pretty(value).map_err(|_| "cannot serialize report")?)
        .map_err(|_| "cannot write report")?;
    file.sync_all().map_err(|_| "cannot sync report")?;
    fs::rename(&temporary, path).map_err(|_| "cannot finalize report")?;
    Ok(())
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn build_provenance() -> serde_json::Value {
    serde_json::from_str(include_str!(concat!(
        env!("OUT_DIR"),
        "/build-provenance.json"
    )))
    .expect("Cargo-generated provenance is valid JSON")
}

pub fn read_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|_| "cannot open input".to_string())?;
    let metadata = file.metadata().map_err(|_| "cannot inspect input")?;
    let length = usize::try_from(metadata.len()).map_err(|_| "input exceeds addressable size")?;
    if !metadata.is_file() || length > max_bytes {
        return Err("input is not a bounded regular file".into());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "cannot reserve input buffer")?;
    bytes.resize(length, 0);
    file.read_exact(&mut bytes)
        .map_err(|_| "cannot read complete input")?;
    let mut extra = [0];
    if file
        .read(&mut extra)
        .map_err(|_| "cannot verify input length")?
        != 0
    {
        return Err("input changed while reading".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn hash_matches_published_sha256_vector() {
        assert_eq!(
            super::sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
