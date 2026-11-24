// ABOUTME: Installs, upgrades, rolls back, and removes verified package candidates for one user.
// ABOUTME: Keeps every replaced version and journals each change so an interrupted run can recover.
use super::{MANIFEST, Manifest, no_symlinks, relative, target, verify, verify_entry};
use crate::sha256;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const STATE: &str = ".earph-install";
const CURRENT: &str = "current.json";
const JOURNAL: &str = "transaction.json";
const RETAINED: &str = "retained";
const STAGE: &str = "stage";
const QUIT_WAIT: Duration = Duration::from_secs(5);

pub struct Options<'a> {
    pub dry_run: bool,
    /// Ask a running owner to quit through the installed `earph quit`; never signal a process.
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

/// Names the change in progress. `incoming` and `retained` are directories under the state directory.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    action: String,
    phase: String,
    incoming: String,
    retained: Option<String>,
}

fn io<T>(result: std::io::Result<T>, verb: &str, path: &Path) -> Result<T, String> {
    result.map_err(|error| format!("cannot {verb} {}: {error}", path.display()))
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn write_journal(state: &Path, journal: &Journal) -> Result<(), String> {
    let partial = state.join("transaction.json.partial");
    let bytes = serde_json::to_vec(journal).map_err(|error| error.to_string())?;
    io(fs::write(&partial, bytes), "write", &partial)?;
    io(
        fs::rename(&partial, state.join(JOURNAL)),
        "publish",
        &partial,
    )
}

fn load(path: &Path) -> Result<Manifest, String> {
    let manifest: Manifest = super::json(path)?;
    for entry in &manifest.files {
        relative(&entry.path)?;
    }
    Ok(manifest)
}

fn check_files(root: &Path, manifest: &Manifest) -> Result<(), String> {
    for entry in &manifest.files {
        verify_entry(root, entry, &manifest.target)?;
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        io(fs::create_dir_all(parent), "create", parent)?;
        no_symlinks(parent)?;
    }
    io(fs::copy(from, to), "copy", from)?;
    io(File::open(to).and_then(|file| file.sync_all()), "sync", to)
}

fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if exists(to) {
        return Err(format!("refusing to overwrite {}", to.display()));
    }
    if let Some(parent) = to.parent() {
        io(fs::create_dir_all(parent), "create", parent)?;
        no_symlinks(parent)?;
    }
    io(fs::rename(from, to), "move", from)
}

/// Lists the directories that the manifest's files need, parents before children.
fn directories(manifest: &Manifest) -> BTreeSet<&Path> {
    manifest
        .files
        .iter()
        .flat_map(|entry| Path::new(&entry.path).ancestors().skip(1))
        .filter(|directory| !directory.as_os_str().is_empty())
        .collect()
}

/// Removes those directories when empty. A directory that holds anything else stays.
fn prune(root: &Path, manifest: &Manifest) {
    for directory in directories(manifest).into_iter().rev() {
        let _ = fs::remove_dir(root.join(directory));
    }
}

fn retained_names(state: &Path) -> Result<Vec<String>, String> {
    let directory = state.join(RETAINED);
    if !exists(&directory) {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in io(fs::read_dir(&directory), "read", &directory)? {
        let name = io(entry, "read", &directory)?.file_name();
        names.push(name.to_str().ok_or("non-UTF8 retained name")?.to_owned());
    }
    names.sort();
    Ok(names)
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

/// Lists running processes whose executable is one of the installed products.
#[cfg(target_os = "linux")]
fn processes(products: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for entry in io(fs::read_dir("/proc"), "read", Path::new("/proc"))?.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        if let Ok(executable) = fs::read_link(entry.path().join("exe"))
            && products.contains(&executable)
        {
            found.push(format!("pid {pid} {}", executable.display()));
        }
    }
    Ok(found)
}

/// macOS has no `/proc`; `ps` prints each process's executable path. Unverified on a Mac.
#[cfg(not(target_os = "linux"))]
fn processes(products: &[PathBuf]) -> Result<Vec<String>, String> {
    let output = Command::new("/bin/ps")
        .args(["-axo", "pid=,comm="])
        .output()
        .map_err(|error| format!("cannot list processes with /bin/ps: {error}"))?;
    let listing = String::from_utf8_lossy(&output.stdout);
    Ok(listing
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .filter(|(_, command)| products.iter().any(|p| p == Path::new(command.trim())))
        .map(|(pid, command)| format!("pid {pid} {}", command.trim()))
        .collect())
}

/// Refuses while an installed product runs. With `stop_owner`, asks the owner to quit and waits.
fn quiesce(
    prefix: &Path,
    current: Option<&Manifest>,
    options: &Options,
    plan: &mut Vec<String>,
) -> Result<(), String> {
    let products = |kinds: &[&str]| -> Vec<PathBuf> {
        current
            .iter()
            .flat_map(|manifest| &manifest.files)
            .filter(|entry| kinds.contains(&entry.kind.as_str()))
            .map(|entry| prefix.join(&entry.path))
            .collect()
    };
    let all = products(&["desktop", "engine", "player"]);
    let mut running = processes(&all)?;
    if !running.is_empty()
        && options.stop_owner
        && let Some(player) = products(&["player"]).pop()
    {
        plan.insert(0, format!("run {} quit and wait", player.display()));
        if options.dry_run {
            return Ok(());
        }
        let mut quit = Command::new(&player);
        if let Some(runtime) = options.runtime {
            quit.arg("--runtime").arg(runtime);
        }
        quit.arg("quit")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        io(quit.status(), "run", &player)?;
        let deadline = Instant::now() + QUIT_WAIT;
        loop {
            running = processes(&all)?;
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
        "installed Earph processes are running: {}; quit Earph, or pass --stop-owner to request an owner shutdown. This tool never kills a process",
        running.join(", ")
    ))
}

/// Puts the incoming version in place of the installed one, which moves to a retained directory.
fn replace(
    action: &str,
    package: Option<&Path>,
    prefix: &Path,
    state: &Path,
    options: &Options,
    step: &mut dyn FnMut(&str),
) -> Result<Value, String> {
    let current = if exists(&state.join(CURRENT)) {
        Some(load(&state.join(CURRENT))?)
    } else {
        None
    };
    match (action, &current) {
        ("install", Some(_)) => {
            return Err("Earph is already installed at this prefix; use package-upgrade".into());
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
            let name = retained_names(state)?
                .pop()
                .ok_or("no retained version exists to restore")?;
            (
                state.join(RETAINED).join(&name),
                format!("{RETAINED}/{name}"),
            )
        }
    };
    let incoming = load(&source.join(MANIFEST))?;
    check_files(&source, &incoming)?;
    host_accepts(&incoming, prefix)?;
    let owned: BTreeSet<&str> = current
        .iter()
        .flat_map(|manifest| &manifest.files)
        .map(|entry| entry.path.as_str())
        .collect();
    for entry in &incoming.files {
        if !owned.contains(entry.path.as_str()) && exists(&prefix.join(&entry.path)) {
            return Err(format!(
                "destination file exists and no installed manifest lists it: {}",
                entry.path
            ));
        }
    }
    let staging = state.join(&incoming_name);
    let keep = match &current {
        Some(_) => {
            let bytes = io(fs::read(state.join(CURRENT)), "read", state)?;
            let last = retained_names(state)?.pop();
            let sequence = last
                .and_then(|name| name.split('-').next()?.parse::<u32>().ok())
                .unwrap_or(0);
            Some(format!("{:04}-{}", sequence + 1, &sha256(&bytes)[..12]))
        }
        None => None,
    };
    let keep_path = keep.as_ref().map(|name| state.join(RETAINED).join(name));
    let mut plan = vec![format!("verify every file of {}", source.display())];
    if package.is_some() {
        plan.push(format!("copy it to {} and verify", staging.display()));
    }
    if let Some(path) = &keep_path {
        plan.push(format!("move the installed version to {}", path.display()));
    }
    plan.push(format!(
        "move {} files into {} and verify them",
        incoming.files.len(),
        prefix.display()
    ));
    quiesce(prefix, current.as_ref(), options, &mut plan)?;
    if options.dry_run {
        return Ok(json!({"status":"planned","action":action,"plan":plan}));
    }

    io(fs::create_dir_all(state), "create", state)?;
    let mut journal = Journal {
        action: action.into(),
        phase: "stage".into(),
        incoming: incoming_name,
        retained: keep,
    };
    write_journal(state, &journal)?;
    if package.is_some() {
        io(fs::create_dir(&staging), "create", &staging)?;
        let names = incoming.files.iter().map(|entry| entry.path.as_str());
        for name in names.chain([MANIFEST]) {
            step(&format!("stage {name}"));
            copy_file(&source.join(name), &staging.join(name))?;
        }
        verify(&staging)?;
    }
    if let (Some(keep), Some(current)) = (&keep_path, &current) {
        journal.phase = "retain".into();
        write_journal(state, &journal)?;
        let partial = keep.join("package.json.partial");
        copy_file(&state.join(CURRENT), &partial)?;
        io(
            fs::rename(&partial, keep.join(MANIFEST)),
            "publish",
            &partial,
        )?;
        for entry in &current.files {
            step(&format!("retain {}", entry.path));
            if exists(&prefix.join(&entry.path)) {
                move_file(&prefix.join(&entry.path), &keep.join(&entry.path))?;
            }
        }
        prune(prefix, current);
    }
    journal.phase = "activate".into();
    write_journal(state, &journal)?;
    for entry in &incoming.files {
        step(&format!("activate {}", entry.path));
        move_file(&staging.join(&entry.path), &prefix.join(&entry.path))?;
    }
    io(
        fs::rename(staging.join(MANIFEST), state.join(CURRENT)),
        "publish",
        &staging,
    )?;
    step("verify");
    check_files(prefix, &incoming)?;
    io(fs::remove_file(state.join(JOURNAL)), "remove", state)?;
    prune(&staging, &incoming);
    let _ = fs::remove_dir(&staging);
    Ok(json!({"status":"pass","action":action,"prefix":prefix,"retained":keep_path,"steps":plan}))
}

/// Undoes an interrupted change: returns incoming files to their source, then restores the prior version.
fn recover(prefix: &Path, state: &Path, options: &Options) -> Result<Value, String> {
    let bytes = io(fs::read(state.join(JOURNAL)), "read", state)?;
    let journal: Journal =
        serde_json::from_slice(&bytes).map_err(|_| "invalid installation journal")?;
    if options.dry_run {
        let plan = format!(
            "undo the {} that stopped in its {} phase",
            journal.action, journal.phase
        );
        return Ok(json!({"status":"planned","action":"recover","plan":[plan]}));
    }
    let staging = state.join(&journal.incoming);
    if journal.phase == "activate" {
        if !exists(&staging.join(MANIFEST)) {
            move_file(&state.join(CURRENT), &staging.join(MANIFEST))?;
        }
        let incoming = load(&staging.join(MANIFEST))?;
        for entry in &incoming.files {
            if exists(&prefix.join(&entry.path)) {
                move_file(&prefix.join(&entry.path), &staging.join(&entry.path))?;
            }
        }
        prune(prefix, &incoming);
    }
    if let Some(name) = journal
        .retained
        .as_ref()
        .filter(|_| journal.phase != "stage")
    {
        let keep = state.join(RETAINED).join(name);
        let _ = fs::remove_file(keep.join("package.json.partial"));
        if exists(&keep.join(MANIFEST)) {
            let prior = load(&keep.join(MANIFEST))?;
            for entry in &prior.files {
                if exists(&keep.join(&entry.path)) {
                    move_file(&keep.join(&entry.path), &prefix.join(&entry.path))?;
                }
            }
            if exists(&state.join(CURRENT)) {
                io(fs::remove_file(keep.join(MANIFEST)), "remove", &keep)?;
            } else {
                move_file(&keep.join(MANIFEST), &state.join(CURRENT))?;
            }
            prune(&keep, &prior);
        }
        let _ = fs::remove_dir(&keep);
    }
    if journal.incoming == STAGE && exists(&staging) {
        io(fs::remove_dir_all(&staging), "remove", &staging)?;
    }
    let restored = exists(&state.join(CURRENT));
    if restored {
        check_files(prefix, &load(&state.join(CURRENT))?)?;
    }
    io(fs::remove_file(state.join(JOURNAL)), "remove", state)?;
    let _ = fs::remove_dir(state.join(RETAINED));
    let _ = fs::remove_dir(state);
    Ok(json!({"status":"pass","action":"recover","undone":journal.action,"installed":restored}))
}

/// Removes the files that the installed manifest lists, and nothing else.
fn uninstall(prefix: &Path, state: &Path, options: &Options) -> Result<Value, String> {
    if !exists(&state.join(CURRENT)) {
        return Err("no installation exists at this prefix".into());
    }
    let current = load(&state.join(CURRENT))?;
    let mut plan = vec![format!(
        "remove the {} files that {} lists",
        current.files.len(),
        state.join(CURRENT).display()
    )];
    quiesce(prefix, Some(&current), options, &mut plan)?;
    if options.dry_run {
        return Ok(json!({"status":"planned","action":"uninstall","plan":plan}));
    }
    for entry in &current.files {
        let path = prefix.join(&entry.path);
        if exists(&path) {
            no_symlinks(&path)?;
            io(fs::remove_file(&path), "remove", &path)?;
        }
    }
    prune(prefix, &current);
    io(fs::remove_file(state.join(CURRENT)), "remove", state)?;
    let mut left: Vec<PathBuf> = retained_names(state)?
        .iter()
        .map(|name| state.join(RETAINED).join(name))
        .collect();
    let _ = fs::remove_dir(state.join(RETAINED));
    let _ = fs::remove_dir(state);
    left.extend(
        directories(&current)
            .into_iter()
            .map(|directory| prefix.join(directory))
            .filter(|directory| exists(directory)),
    );
    Ok(json!({
        "status":"pass", "action":"uninstall", "steps":plan, "left":left,
        "untouched":"User data, credentials, runtime directories, and every file outside the manifest.",
    }))
}

/// Runs one action inside `prefix`. `step` hears each file-level step before it happens.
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
    no_symlinks(prefix)?;
    if !prefix.is_dir() {
        return Err("prefix must be an existing directory; create it first".into());
    }
    let state = prefix.join(STATE);
    let interrupted = exists(&state.join(JOURNAL));
    match action {
        Action::Recover if interrupted => recover(prefix, &state, options),
        Action::Recover => Err("no interrupted change exists at this prefix".into()),
        _ if interrupted => Err(format!(
            "an earlier change stopped midway; run package-recover --prefix {} first",
            prefix.display()
        )),
        Action::Install(package) => {
            replace("install", Some(package), prefix, &state, options, step)
        }
        Action::Upgrade(package) => {
            replace("upgrade", Some(package), prefix, &state, options, step)
        }
        Action::Rollback => replace("rollback", None, prefix, &state, options, step),
        Action::Uninstall => uninstall(prefix, &state, options),
    }
}
