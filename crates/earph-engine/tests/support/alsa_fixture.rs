// ABOUTME: Names private ALSA fixture devices independently of other owners.
// ABOUTME: The same fixture directory and role name the same device across processes.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};

pub(crate) fn endpoint(directory: &Path, role: &str) -> String {
    let mut hash = DefaultHasher::new();
    directory.hash(&mut hash);
    format!("{role}_{:016x}", hash.finish())
}
