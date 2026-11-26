// ABOUTME: Installs, upgrades, rolls back, and removes verified package candidates for one user.
// ABOUTME: Locks the prefix, keeps every replaced version, and journals each phase for recovery.
use super::{
    MANIFEST, MAX_MANIFEST, Manifest, Source, Sources, expected, hex, layout, relative, target,
    verify, verify_entry,
};
use crate::sha256;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    io::{ErrorKind, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const STATE: &str = ".earph-install";
const LOCK: &str = "lock";
const CURRENT: &str = "current.json";
const DIRECTORIES: &str = "directories.json";
const JOURNAL: &str = "transaction.json";
const RETAINED: &str = "retained";
const STAGE: &str = "stage";
mod recovery;
const QUIT_WAIT: Duration = Duration::from_secs(5);

pub struct Options<'a> {
    pub dry_run: bool,
    /// Ask a running owner to quit. Only the helper spawned by this installer may be killed.
    pub stop_owner: bool,
    /// Passed to `earph quit` as `--runtime`; without it the player reads `EARPH_RUNTIME`.
    pub runtime: Option<&'a Path>,
}

pub enum Action<'a> {
    Install(&'a Path),
    Upgrade(&'a Path),
    Rollback,
    Uninstall,
    Recover,
}

/// Records one change. Each phase is synced before the first step that the phase allows.
///
/// A change runs `stage`, `retain`, `activate`, `commit`; an uninstall runs `remove`, `forget`.
/// Recovery walks `activate`, `retain`, `stage`, `discard` backward and finishes the other phases.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    action: String,
    phase: String,
    /// `stage` or `retained/NAME`, under the state directory.
    incoming: Option<String>,
    incoming_sha256: Option<String>,
    /// The retained directory name that receives the installed version.
    retained: Option<String>,
    prior_sha256: Option<String>,
    /// Prefix directories that this change creates.
    created: Vec<String>,
}

/// A state manifest with the exact bytes that its digest covers.
struct Stored {
    manifest: Manifest,
    bytes: Vec<u8>,
}

/// Holds the prefix lock. It unlocks before close, so a child that inherited the descriptor
/// before its exec cannot keep the lock after this command ends.
struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn io<T>(result: std::io::Result<T>, verb: &str, path: &Path) -> Result<T, String> {
    result.map_err(|error| format!("cannot {verb} {}: {error}", path.display()))
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn sync_directory(path: &Path) -> Result<(), String> {
    io(File::open(path).and_then(|d| d.sync_all()), "sync", path)
}

/// Replaces a state file through a synced sibling, then syncs the directory entry.
fn publish(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let partial = path.with_extension(format!("partial-{}-{id}", std::process::id()));
    let mut file = io(File::create_new(&partial), "create", &partial)?;
    let mut write = || -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
        fs::rename(&partial, path)
    };
    if let Err(error) = write() {
        let _ = fs::remove_file(&partial);
        return io(Err(error), "write", path);
    }
    sync_directory(path.parent().unwrap_or(path))
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => io(Err(error), "remove", path),
        _ => Ok(()),
    }
}

/// Refuses a symlink at any existing component of `relative_path` below `root`.
fn plain(root: &Path, relative_path: &str) -> Result<(), String> {
    relative(relative_path)?;
    let mut path = root.to_path_buf();
    for part in Path::new(relative_path).components() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "refusing a symlink in the installation tree: {}; nothing changed",
                    path.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(error) => return io(Err(error), "inspect", &path),
        }
    }
    Ok(())
}

/// Reads a retained directory's sequence number from `NNNN-<12 hex digits>`.
fn sequence(name: &str) -> Option<u32> {
    let (number, digest) = name.split_once('-')?;
    let digits = number.len() >= 4 && number.bytes().all(|b| b.is_ascii_digit());
    (digits && hex(digest, 12))
        .then(|| number.parse().ok())
        .flatten()
}

impl Journal {
    fn check(&self) -> Result<(), String> {
        let stage = self.incoming.as_deref() == Some(STAGE);
        let incoming = self.incoming_sha256.as_deref().filter(|hash| hex(hash, 64));
        let prior = self.prior_sha256.as_deref().filter(|hash| hex(hash, 64));
        let named =
            |name: &str, hash: &str| sequence(name).is_some() && name.ends_with(&hash[..12]);
        let retained = self
            .retained
            .as_deref()
            .zip(prior)
            .is_some_and(|(name, hash)| named(name, hash));
        let replace = matches!(
            self.phase.as_str(),
            "stage" | "retain" | "activate" | "commit" | "discard"
        );
        let valid = match self.action.as_str() {
            "install" => {
                replace
                    && stage
                    && incoming.is_some()
                    && self.retained.is_none()
                    && self.prior_sha256.is_none()
            }
            "upgrade" => replace && stage && incoming.is_some() && retained,
            "rollback" => {
                replace
                    && retained
                    && self
                        .incoming
                        .as_deref()
                        .and_then(|name| name.strip_prefix("retained/"))
                        .zip(incoming)
                        .is_some_and(|(name, hash)| {
                            named(name, hash) && Some(name) != self.retained.as_deref()
                        })
            }
            "uninstall" => {
                matches!(self.phase.as_str(), "remove" | "forget")
                    && prior.is_some()
                    && self.incoming.is_none()
                    && self.incoming_sha256.is_none()
                    && self.retained.is_none()
                    && self.created.is_empty()
            }
            _ => false,
        };
        if valid && self.created.iter().all(|name| relative(name).is_ok()) {
            Ok(())
        } else {
            Err("inconsistent action, phase or ownership fields".into())
        }
    }
}

/// Holds a state manifest to the canonical layout that `verify` requires of a candidate.
fn canonical_layout(manifest: &Manifest) -> Result<(), String> {
    let archives = format!("{}/mpl-sources/", layout(&manifest.target)?.1);
    let mut packages = Vec::new();
    for entry in manifest
        .files
        .iter()
        .filter(|e| e.kind == "mpl-source-archive")
    {
        let archive = entry
            .path
            .strip_prefix(&archives)
            .filter(|name| !name.contains('/') && name.ends_with(".crate"))
            .ok_or_else(|| format!("invalid package archive path: {}", entry.path))?;
        packages.push(Source {
            name: String::new(),
            version: String::new(),
            archive: archive.into(),
            sha256: entry.sha256.clone(),
            public_archive_url: String::new(),
            byte_length: entry.byte_length,
        });
    }
    let index = Sources {
        schema_version: 1,
        scope: String::new(),
        license: String::new(),
        source_form: String::new(),
        cargo_lock_sha256: String::new(),
        dependency_inventory_sha256: String::new(),
        packages,
    };
    let expected = expected(manifest, &index)?;
    let mut listed = BTreeSet::new();
    for entry in &manifest.files {
        relative(&entry.path)?;
        if !listed.insert(&entry.path) || expected.get(&entry.path) != Some(&entry.kind) {
            return Err(format!(
                "manifest lists a path outside the canonical package layout: {}",
                entry.path
            ));
        }
    }
    if listed.len() != expected.len() || manifest.files.len() > 40 {
        return Err("manifest omits required package files".into());
    }
    Ok(())
}

fn stored(path: &Path) -> Result<Stored, String> {
    let bytes =
        super::read(path, MAX_MANIFEST).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid manifest {}: {error}", path.display()))?;
    canonical_layout(&manifest).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Stored { manifest, bytes })
}

/// Lists the listed files that are missing or differ from the manifest.
fn changed(root: &Path, manifest: &Manifest) -> Vec<String> {
    let differs = |entry: &&super::Entry| verify_entry(root, entry, &manifest.target).is_err();
    let entries = manifest.files.iter().filter(differs);
    entries.map(|entry| entry.path.clone()).collect()
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        io(fs::create_dir_all(parent), "create", parent)?;
    }
    io(fs::copy(from, to), "copy", from)?;
    io(File::open(to).and_then(|file| file.sync_all()), "sync", to)
}

fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if exists(to) {
        return Err(format!(
            "refusing to overwrite {}; move it away and run the command again",
            to.display()
        ));
    }
    if let Some(parent) = to.parent() {
        io(fs::create_dir_all(parent), "create", parent)?;
    }
    io(fs::rename(from, to), "move", from)
}

/// Lists the directories that the manifest's files need, parents before children.
fn directories(manifest: &Manifest) -> BTreeSet<String> {
    let parents = |entry: &super::Entry| {
        let ancestors = Path::new(&entry.path).ancestors().skip(1);
        let named = ancestors.filter(|directory| !directory.as_os_str().is_empty());
        named
            .map(|directory| directory.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    manifest.files.iter().flat_map(parents).collect()
}

/// All possible prefix directories on this platform, including optional desktop integration.
fn package_directory_names() -> BTreeSet<String> {
    let (bin, resources) = if cfg!(target_os = "macos") {
        super::MACOS_LAYOUT
    } else {
        super::LINUX_LAYOUT
    };
    let mut roots = vec![PathBuf::from(bin), Path::new(resources).join("mpl-sources")];
    if cfg!(target_os = "linux") {
        roots.push(
            Path::new(super::LINUX_DESKTOP_ENTRY)
                .parent()
                .unwrap()
                .to_owned(),
        );
    }
    roots
        .iter()
        .flat_map(|root| root.ancestors())
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}
/// Removes the named directories when empty, children first. Any other directory stays.
fn remove_empty<'a>(root: &Path, names: impl DoubleEndedIterator<Item = &'a String>) {
    for name in names.rev() {
        let _ = fs::remove_dir(root.join(name));
    }
}

/// Rejects a package for another platform or another final prefix.
fn host_accepts(manifest: &Manifest, prefix: &Path) -> Result<(), String> {
    let format = if cfg!(target_os = "macos") {
        "macho"
    } else {
        "elf"
    };
    if target(&manifest.target)?.0 != format || !manifest.target.starts_with(std::env::consts::ARCH)
    {
        return Err(format!(
            "package target {} differs from this host",
            manifest.target
        ));
    }
    if let Some(built) = &manifest.linux_final_prefix
        && Path::new(built) != prefix
    {
        return Err(format!(
            "package was built for prefix {built}; pass that prefix or build a package for this one"
        ));
    }
    Ok(())
}

/// Bound the installed quit helper separately from the subsequent owner-exit check.
fn run_quit_helper(command: &mut Command, player: &Path) -> Result<(), String> {
    let mut child = io(command.spawn(), "run", player)?;
    let deadline = Instant::now() + QUIT_WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(format!(
                    "cannot check quit helper {}: {error}",
                    player.display()
                ));
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
    let timeout = format!(
        "quit helper timed out after five seconds: {}",
        player.display()
    );
    // The child may exit between the last successful poll and the kill.
    if let Err(error) = child.kill() {
        match child.try_wait() {
            Ok(Some(_)) => {}
            Ok(None) => return Err(format!("{timeout}; cannot stop the quit helper: {error}")),
            Err(check) => {
                return Err(format!(
                    "{timeout}; cannot stop the quit helper: {error}; cannot check it: {check}"
                ));
            }
        }
    }
    child
        .wait()
        .map_err(|error| format!("{timeout}; cannot reap the quit helper: {error}"))?;
    Err(format!("{timeout}; installation unchanged"))
}

fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
    fs::metadata(path).map(|metadata| (metadata.dev(), metadata.ino()))
}

/// Lists running processes whose executable file is an installed product.
/// Also counts the processes that this user may not inspect.
#[cfg(target_os = "linux")]
fn processes(products: &[PathBuf]) -> Result<(Vec<String>, usize), String> {
    let files: Vec<_> = products.iter().filter_map(|p| identity(p).ok()).collect();
    let (mut found, mut hidden) = (Vec::new(), 0);
    for entry in io(fs::read_dir("/proc"), "read", Path::new("/proc"))? {
        let entry = io(entry, "read", Path::new("/proc"))?;
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        match identity(&entry.path().join("exe")) {
            Ok(file) if files.contains(&file) => found.push(format!("pid {pid}")),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => hidden += 1,
            _ => {}
        }
    }
    Ok((found, hidden))
}

/// macOS has no `/proc`; `ps` prints each process's executable path as launched.
/// An absolute path matches by file identity. Any other path matches by file name alone,
/// so a doubtful process counts as running. Unverified on a Mac.
#[cfg(not(target_os = "linux"))]
fn processes(products: &[PathBuf]) -> Result<(Vec<String>, usize), String> {
    let files: Vec<_> = products.iter().filter_map(|p| identity(p).ok()).collect();
    let ps = Path::new("/bin/ps");
    let output = io(
        Command::new(ps).args(["-axo", "pid=,comm="]).output(),
        "run",
        ps,
    )?;
    if !output.status.success() {
        return Err("cannot list processes: /bin/ps failed; nothing changed".into());
    }
    let listing = String::from_utf8_lossy(&output.stdout);
    let mut found = Vec::new();
    for (pid, command) in listing
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
    {
        let command = Path::new(command.trim());
        let same_name = || {
            products
                .iter()
                .any(|p| p.file_name() == command.file_name())
        };
        let running = match identity(command) {
            Ok(file) if command.is_absolute() => files.contains(&file),
            _ => same_name(),
        };
        if running {
            found.push(format!("pid {pid}"));
        }
    }
    Ok((found, 0))
}

struct Session<'a> {
    prefix: &'a Path,
    state: PathBuf,
    options: &'a Options<'a>,
    step: &'a mut dyn FnMut(&str),
    notes: Vec<String>,
}

impl Session<'_> {
    fn current(&self) -> Result<Option<Stored>, String> {
        let path = self.state.join(CURRENT);
        if exists(&path) {
            stored(&path).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Reads the prefix directories that earlier changes created.
    fn created(&self) -> Result<BTreeSet<String>, String> {
        let path = self.state.join(DIRECTORIES);
        if !exists(&path) {
            return Ok(BTreeSet::new());
        }
        let bytes = super::read(&path, MAX_MANIFEST)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let names: BTreeSet<String> = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid {}: {error}", path.display()))?;
        for name in &names {
            plain(self.prefix, name).map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Ok(names)
    }

    /// A version can omit an optional directory that an earlier installed version created.
    fn unowned_directories(&self, allowed: &BTreeSet<String>) -> Result<BTreeSet<String>, String> {
        let mut unknown: BTreeSet<_> = self.created()?.difference(allowed).cloned().collect();
        if !unknown.is_empty() {
            for name in self.retained()? {
                let path = self.state.join(RETAINED).join(&name).join(MANIFEST);
                if exists(&path) {
                    let record = stored(&path)?;
                    if name.ends_with(&sha256(&record.bytes)[..12]) {
                        let historical = directories(&record.manifest);
                        unknown.retain(|dir| !historical.contains(dir));
                    } else {
                        return Err(format!(
                            "{} disagrees with its retained version name; nothing changed",
                            path.display()
                        ));
                    }
                }
                if unknown.is_empty() {
                    break;
                }
            }
        }
        Ok(unknown)
    }

    fn check_directory_owners(&self, current: Option<&Manifest>) -> Result<(), String> {
        let path = self.state.join(DIRECTORIES);
        if current.is_some() != exists(&path) {
            return Err(format!(
                "{} disagrees with {}; nothing changed",
                path.display(),
                self.state.join(CURRENT).display()
            ));
        }
        let allowed = current.map(directories).unwrap_or_default();
        let unowned: Vec<_> = self.unowned_directories(&allowed)?.into_iter().collect();
        if !unowned.is_empty() {
            return Err(format!(
                "{} lists directories outside the package: {}; nothing changed",
                path.display(),
                unowned.join(", ")
            ));
        }
        Ok(())
    }

    fn record(&mut self, journal: &Journal) -> Result<(), String> {
        (self.step)(&format!("journal {}", journal.phase));
        let bytes = serde_json::to_vec(journal).map_err(|error| error.to_string())?;
        publish(&self.state.join(JOURNAL), &bytes)
    }

    fn advance(&mut self, journal: &mut Journal, phase: &str) -> Result<(), String> {
        journal.phase = phase.into();
        self.record(journal)
    }

    fn close(&mut self) -> Result<(), String> {
        (self.step)("close journal");
        remove_if_present(&self.state.join(JOURNAL))?;
        sync_directory(&self.state)
    }

    /// Lists retained version names by rising sequence number. Other entries are ignored.
    fn retained(&self) -> Result<Vec<String>, String> {
        let directory = self.state.join(RETAINED);
        if !exists(&directory) {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for entry in io(fs::read_dir(&directory), "read", &directory)? {
            let name = io(entry, "read", &directory)?.file_name();
            if let Some(name) = name.to_str()
                && let Some(number) = sequence(name)
            {
                names.push((number, name.to_owned()));
            }
        }
        names.sort();
        Ok(names.into_iter().map(|(_, name)| name).collect())
    }

    /// Checks every path that a change may move or delete, before the first step.
    fn plain_plan(&self, roots: &[&Path], manifests: &[&Manifest]) -> Result<(), String> {
        for manifest in manifests {
            for entry in &manifest.files {
                for root in roots {
                    plain(root, &entry.path)?;
                }
            }
        }
        Ok(())
    }

    /// Refuses while an installed product runs. With `stop_owner`, asks the owner to quit and waits.
    fn quiesce(&mut self, manifests: &[&Manifest], plan: &mut Vec<String>) -> Result<(), String> {
        let products = |include: fn(&str) -> bool| -> Vec<PathBuf> {
            let entries = manifests.iter().flat_map(|manifest| &manifest.files);
            let chosen = entries.filter(|entry| include(&entry.kind));
            chosen
                .map(|entry| self.prefix.join(&entry.path))
                .filter(|path| exists(path))
                .collect()
        };
        let all = products(super::is_executable);
        let (mut running, hidden) = processes(&all)?;
        if hidden > 0 {
            self.notes.push(format!(
                "{hidden} processes of other users were not inspected"
            ));
        }
        if !running.is_empty()
            && self.options.stop_owner
            && let Some(player) = products(|kind| kind == "player").pop()
        {
            plan.insert(0, format!("run {} quit and wait", player.display()));
            if self.options.dry_run {
                return Ok(());
            }
            let mut quit = Command::new(&player);
            if let Some(runtime) = self.options.runtime {
                quit.arg("--runtime").arg(runtime);
            }
            quit.arg("quit")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            run_quit_helper(&mut quit, &player)?;
            let deadline = Instant::now() + QUIT_WAIT;
            loop {
                running = processes(&all)?.0;
                if running.is_empty() || Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        if running.is_empty() {
            return Ok(());
        }
        Err(format!(
            "installed Earph processes are running: {}; quit Earph, or pass --stop-owner to request an owner shutdown. The installer leaves running products alone. Nothing changed",
            running.join(", ")
        ))
    }

    fn planned(&self, action: &str, plan: Vec<String>) -> Value {
        json!({"status":"planned","action":action,"plan":plan,"notes":self.notes})
    }

    /// Puts the incoming version in place of the installed one, which moves to a retained directory.
    fn replace(&mut self, action: &str, package: Option<&Path>) -> Result<Value, String> {
        let (prefix, state) = (self.prefix, self.state.clone());
        let prior = self.current()?;
        match (action, &prior) {
            ("install", Some(_)) => {
                return Err(
                    "Earph is already installed at this prefix; use package-upgrade".into(),
                );
            }
            ("upgrade" | "rollback", None) => {
                return Err("no installation exists at this prefix; use package-install".into());
            }
            _ => {}
        }
        let (source, incoming_name) = match package {
            Some(package) => {
                verify(package)?;
                (package.to_path_buf(), STAGE.to_owned())
            }
            None => {
                let name = self.retained()?.pop();
                let name = name.ok_or("no retained version exists to restore")?;
                plain(&state, &format!("{RETAINED}/{name}"))?;
                (
                    state.join(RETAINED).join(&name),
                    format!("{RETAINED}/{name}"),
                )
            }
        };
        let incoming = stored(&source.join(MANIFEST))?;
        self.check_directory_owners(prior.as_ref().map(|record| &record.manifest))?;
        let staging = state.join(&incoming_name);
        let keep = match &prior {
            Some(prior) => {
                let last = self.retained()?.pop();
                let number = last.and_then(|name| sequence(&name)).unwrap_or(0) + 1;
                Some(format!("{number:04}-{}", &sha256(&prior.bytes)[..12]))
            }
            None => None,
        };
        let keep_path = keep.as_ref().map(|name| state.join(RETAINED).join(name));
        self.plain_plan(&[prefix, &source], &[&incoming.manifest])?;
        if let (Some(prior), Some(keep)) = (&prior, &keep_path) {
            self.plain_plan(&[prefix, keep], &[&prior.manifest])?;
        }
        let differing = changed(&source, &incoming.manifest);
        if !differing.is_empty() {
            return Err(format!(
                "files differ from their manifest in {}: {}",
                source.display(),
                differing.join(", ")
            ));
        }
        host_accepts(&incoming.manifest, prefix)?;
        let owned: BTreeSet<&str> = prior
            .iter()
            .flat_map(|prior| &prior.manifest.files)
            .map(|entry| entry.path.as_str())
            .collect();
        for entry in &incoming.manifest.files {
            if !owned.contains(entry.path.as_str()) && exists(&prefix.join(&entry.path)) {
                return Err(format!(
                    "destination file exists and no installed manifest lists it: {}",
                    entry.path
                ));
            }
        }
        if package.is_some() && exists(&staging) {
            return Err(format!(
                "a stage directory exists without a journal: {}; move it away",
                staging.display()
            ));
        }
        let created: Vec<String> = directories(&incoming.manifest)
            .into_iter()
            .filter(|name| !prefix.join(name).is_dir())
            .collect();
        let mut plan = vec![format!("verify every file of {}", source.display())];
        if package.is_some() {
            plan.push(format!("copy it to {} and verify", staging.display()));
        }
        if let Some(path) = &keep_path {
            plan.push(format!("move the installed version to {}", path.display()));
        }
        plan.push(format!(
            "move {} files into {} and verify them",
            incoming.manifest.files.len(),
            prefix.display()
        ));
        let installed: Vec<&Manifest> = prior.iter().map(|prior| &prior.manifest).collect();
        self.quiesce(&installed, &mut plan)?;
        if self.options.dry_run {
            return Ok(self.planned(action, plan));
        }

        let mut journal = Journal {
            action: action.into(),
            phase: "stage".into(),
            incoming: Some(incoming_name),
            incoming_sha256: Some(sha256(&incoming.bytes)),
            retained: keep,
            prior_sha256: prior.as_ref().map(|prior| sha256(&prior.bytes)),
            created,
        };
        self.record(&journal)?;
        if package.is_some() {
            (self.step)("stage package.json");
            io(fs::create_dir(&staging), "create", &staging)?;
            publish(&staging.join(MANIFEST), &incoming.bytes)?;
            for entry in &incoming.manifest.files {
                (self.step)(&format!("stage {}", entry.path));
                copy_file(&source.join(&entry.path), &staging.join(&entry.path))?;
            }
            verify(&staging)?;
        }
        if let (Some(keep), Some(prior)) = (&keep_path, &prior) {
            self.advance(&mut journal, "retain")?;
            (self.step)("retain package.json");
            io(fs::create_dir_all(keep), "create", keep)?;
            publish(&keep.join(MANIFEST), &prior.bytes)?;
            for entry in &prior.manifest.files {
                (self.step)(&format!("retain {}", entry.path));
                if exists(&prefix.join(&entry.path)) {
                    move_file(&prefix.join(&entry.path), &keep.join(&entry.path))?;
                }
            }
        }
        self.advance(&mut journal, "activate")?;
        for entry in &incoming.manifest.files {
            (self.step)(&format!("activate {}", entry.path));
            move_file(&staging.join(&entry.path), &prefix.join(&entry.path))?;
        }
        (self.step)("verify");
        let differing = changed(prefix, &incoming.manifest);
        if !differing.is_empty() {
            return Err(format!(
                "installed files differ from the manifest: {}; run package-recover",
                differing.join(", ")
            ));
        }
        self.advance(&mut journal, "commit")?;
        self.commit(&journal, &incoming)?;
        Ok(json!({
            "status":"pass", "action":action, "prefix":prefix, "retained":keep_path,
            "steps":plan, "notes":self.notes,
        }))
    }

    /// Makes the activated version the installed one. Every step may run again.
    fn commit(&mut self, journal: &Journal, incoming: &Stored) -> Result<(), String> {
        (self.step)("record directories");
        let mut created = self.created()?;
        created.extend(journal.created.iter().cloned());
        let record = serde_json::to_vec(&created).map_err(|error| error.to_string())?;
        publish(&self.state.join(DIRECTORIES), &record)?;
        (self.step)("record current.json");
        publish(&self.state.join(CURRENT), &incoming.bytes)?;
        (self.step)("clear incoming directory");
        if let Some(name) = &journal.incoming {
            let staging = self.state.join(name);
            remove_if_present(&staging.join(MANIFEST))?;
            remove_empty(&staging, directories(&incoming.manifest).iter());
            let _ = fs::remove_dir(&staging);
        }
        self.close()
    }

    /// Reads the journal's incoming manifest and holds it to the recorded digest.
    fn incoming(&self, journal: &Journal) -> Result<Option<Stored>, String> {
        let Some(name) = &journal.incoming else {
            return Ok(None);
        };
        plain(&self.state, name)?;
        let path = self.state.join(name).join(MANIFEST);
        if !exists(&path) {
            return Ok(None);
        }
        let incoming = stored(&path)?;
        if Some(sha256(&incoming.bytes)) != journal.incoming_sha256 {
            return Err(format!(
                "{} differs from the journal digest; nothing changed",
                path.display()
            ));
        }
        Ok(Some(incoming))
    }

    /// Undoes an interrupted change, or finishes one that passed its last reversible step.
    fn recover(&mut self) -> Result<Value, String> {
        let (prefix, state) = (self.prefix, self.state.clone());
        let path = state.join(JOURNAL);
        let bytes = super::read(&path, MAX_MANIFEST)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut journal: Journal = serde_json::from_slice(&bytes)
            .map_err(|error| format!("unreadable {}: {error}; nothing changed", path.display()))?;
        journal
            .check()
            .map_err(|error| format!("{}: {error}; nothing changed", path.display()))?;
        let current = self.current()?;
        let incoming = self.incoming(&journal)?;
        let staging = journal.incoming.as_ref().map(|name| state.join(name));
        let keep = journal
            .retained
            .as_ref()
            .map(|n| state.join(RETAINED).join(n));
        let current_sha256 = current.as_ref().map(|current| sha256(&current.bytes));
        let committed = current_sha256 == journal.incoming_sha256 && current.is_some();
        let forward = ["commit", "remove", "forget"].contains(&journal.phase.as_str());
        if current_sha256 != journal.prior_sha256
            && !(journal.phase == "commit" && committed)
            && !(journal.phase == "forget" && current.is_none())
        {
            return Err(format!(
                "{} differs from the journal digest; nothing changed; inspect {}",
                state.join(CURRENT).display(),
                state.display()
            ));
        }
        let mut roots = vec![prefix];
        roots.extend(staging.as_deref());
        roots.extend(keep.as_deref());
        let manifests: Vec<&Manifest> = [&current, &incoming]
            .into_iter()
            .flatten()
            .map(|stored| &stored.manifest)
            .collect();
        self.plain_plan(&roots, &manifests)?;
        if let Some(name) = &journal.retained {
            plain(&state, &format!("{RETAINED}/{name}"))?;
        }
        for name in &journal.created {
            plain(prefix, name)?;
        }
        self.check_recovery(&journal, current.as_ref(), incoming.as_ref(), committed)?;
        let verb = if forward { "finish" } else { "undo" };
        let mut plan = vec![format!(
            "{verb} the {} that stopped in its {} phase",
            journal.action, journal.phase
        )];
        self.quiesce(&manifests, &mut plan)?;
        if self.options.dry_run {
            return Ok(self.planned("recover", plan));
        }

        if journal.phase == "commit" {
            let source = if committed { current } else { incoming };
            let source = source.ok_or("the staged manifest is missing; nothing changed")?;
            self.commit(&journal, &source)?;
            return Ok(
                json!({"status":"pass","action":"recover","completed":journal.action,"notes":self.notes}),
            );
        }
        if forward {
            let left = self.remove(&mut journal, current.as_ref())?;
            return Ok(
                json!({"status":"pass","action":"recover","completed":"uninstall","left":left,"notes":self.notes}),
            );
        }
        if journal.phase == "activate" {
            let (incoming, staging) = incoming.as_ref().zip(staging.as_ref()).ok_or(
                "the incoming manifest is missing while files are active; nothing changed",
            )?;
            for entry in &incoming.manifest.files {
                let (staged, live) = (staging.join(&entry.path), prefix.join(&entry.path));
                if !exists(&staged) && exists(&live) {
                    (self.step)(&format!("deactivate {}", entry.path));
                    move_file(&live, &staged)?;
                }
            }
            remove_empty(prefix, journal.created.iter());
            self.advance(&mut journal, "retain")?;
        }
        if journal.phase == "retain" {
            if let (Some(keep), Some(prior)) = (&keep, &current) {
                for entry in &prior.manifest.files {
                    if exists(&keep.join(&entry.path)) {
                        (self.step)(&format!("restore {}", entry.path));
                        move_file(&keep.join(&entry.path), &prefix.join(&entry.path))?;
                    }
                }
                (self.step)("clear retained directory");
                remove_if_present(&keep.join(MANIFEST))?;
                remove_empty(keep, directories(&prior.manifest).iter());
                let _ = fs::remove_dir(keep);
            }
            self.advance(&mut journal, "stage")?;
        }
        if journal.phase == "stage" {
            self.advance(&mut journal, "discard")?;
        }
        let mut left = Vec::new();
        if journal.incoming.as_deref() == Some(STAGE) {
            let staging = state.join(STAGE);
            if let Some(incoming) = &incoming {
                for entry in &incoming.manifest.files {
                    if exists(&staging.join(&entry.path)) {
                        (self.step)(&format!("discard {}", entry.path));
                        remove_if_present(&staging.join(&entry.path))?;
                    }
                }
                remove_empty(&staging, directories(&incoming.manifest).iter());
            }
            (self.step)("discard package.json");
            remove_if_present(&staging.join(MANIFEST))?;
            let _ = fs::remove_dir(&staging);
            left.extend(exists(&staging).then_some(staging));
        }
        self.close()?;
        let _ = fs::remove_dir(state.join(RETAINED));
        let modified = current.map(|prior| changed(prefix, &prior.manifest));
        Ok(json!({
            "status":"pass", "action":"recover", "undone":journal.action,
            "modified":modified, "left":left, "notes":self.notes,
        }))
    }

    /// Removes the files that the installed manifest lists, and nothing else.
    fn uninstall(&mut self) -> Result<Value, String> {
        let current = self
            .current()?
            .ok_or("no installation exists at this prefix")?;
        self.plain_plan(&[self.prefix], &[&current.manifest])?;
        self.check_directory_owners(Some(&current.manifest))?;
        let mut plan = vec![format!(
            "remove the {} files that {} lists",
            current.manifest.files.len(),
            self.state.join(CURRENT).display()
        )];
        self.quiesce(&[&current.manifest], &mut plan)?;
        if self.options.dry_run {
            return Ok(self.planned("uninstall", plan));
        }
        let mut journal = Journal {
            action: "uninstall".into(),
            phase: "remove".into(),
            incoming: None,
            incoming_sha256: None,
            retained: None,
            prior_sha256: Some(sha256(&current.bytes)),
            created: Vec::new(),
        };
        self.record(&journal)?;
        let left = self.remove(&mut journal, Some(&current))?;
        Ok(json!({
            "status":"pass", "action":"uninstall", "steps":plan, "left":left, "notes":self.notes,
            "untouched":"User data, credentials, runtime directories, and every file outside the manifest.",
        }))
    }

    /// Runs or resumes the uninstall phases. Returns what stays under the prefix.
    fn remove(
        &mut self,
        journal: &mut Journal,
        current: Option<&Stored>,
    ) -> Result<Vec<PathBuf>, String> {
        let mut left: Vec<PathBuf> = Vec::new();
        if journal.phase == "remove" {
            let current = current.ok_or("the installed manifest is missing; nothing changed")?;
            for entry in &current.manifest.files {
                (self.step)(&format!("remove {}", entry.path));
                remove_if_present(&self.prefix.join(&entry.path))?;
            }
            (self.step)("remove created directories");
            let created = self.created()?;
            remove_empty(self.prefix, created.iter());
            self.advance(journal, "forget")?;
        }
        for name in self.created()? {
            left.extend(Some(self.prefix.join(name)).filter(|path| exists(path)));
        }
        (self.step)("forget the installation");
        remove_if_present(&self.state.join(DIRECTORIES))?;
        remove_if_present(&self.state.join(CURRENT))?;
        self.close()?;
        let retained = self.retained()?;
        left.extend(
            retained
                .iter()
                .map(|name| self.state.join(RETAINED).join(name)),
        );
        Ok(left)
    }
}

/// Runs one action inside `prefix` under its lock. `step` hears each step before it happens.
pub fn run(
    action: Action,
    prefix: &Path,
    options: &Options,
    step: &mut dyn FnMut(&str),
) -> Result<Value, String> {
    if !prefix
        .components()
        .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
        || !prefix.is_absolute()
    {
        return Err("prefix must be an absolute path without . or .. components".into());
    }
    super::no_symlinks(prefix)?;
    if !prefix.is_dir() {
        return Err("prefix must be an existing directory; create it first".into());
    }
    let state = prefix.join(STATE);
    for name in [STATE, ".earph-install/lock", ".earph-install/retained"] {
        plain(prefix, name)?;
    }
    io(fs::create_dir_all(&state), "create", &state)?;
    let lock_path = state.join(LOCK);
    let lock = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock_path);
    let lock = Lock(io(lock, "open", &lock_path)?);
    match lock.0.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(format!(
                "another package command is running at {}; wait for it to finish. Nothing changed",
                prefix.display()
            ));
        }
        Err(TryLockError::Error(error)) => return io(Err(error), "lock", &lock_path),
    }
    let mut session = Session {
        prefix,
        state,
        options,
        step,
        notes: Vec::new(),
    };
    let interrupted = exists(&session.state.join(JOURNAL));
    match action {
        Action::Recover if interrupted => session.recover(),
        Action::Recover => Err("no interrupted change exists at this prefix".into()),
        _ if interrupted => Err(format!(
            "an earlier change stopped midway and no command is running; run package-recover --prefix {} first",
            prefix.display()
        )),
        Action::Install(package) => session.replace("install", Some(package)),
        Action::Upgrade(package) => session.replace("upgrade", Some(package)),
        Action::Rollback => session.replace("rollback", None),
        Action::Uninstall => session.uninstall(),
    }
}
