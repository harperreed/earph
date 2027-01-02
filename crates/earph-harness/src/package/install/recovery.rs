// ABOUTME: Validates recovery inputs and reports affected paths before any repair runs.
// ABOUTME: Checks file ownership against both manifests at each supported interruption point.
use super::*;

impl Session<'_> {
    pub(super) fn check_recovery(
        &self,
        journal: &Journal,
        current: Option<&Stored>,
        incoming: Option<&Stored>,
        committed: bool,
    ) -> Result<(), String> {
        let stage = journal.incoming.as_ref().map(|name| self.state.join(name));
        let keep = journal
            .retained
            .as_ref()
            .map(|name| self.state.join(RETAINED).join(name));
        let mut problems = BTreeSet::new();
        let phase = journal.phase.as_str();
        let kept = match &keep {
            Some(root) if exists(&root.join(MANIFEST)) => {
                let path = root.join(MANIFEST);
                let prior = stored(&path)?;
                if Some(sha256(&prior.bytes)) != journal.prior_sha256 {
                    problems.insert(root.join(MANIFEST));
                }
                Some(prior)
            }
            _ => None,
        };
        if let Some(root) = &keep
            && matches!(phase, "activate" | "commit")
            && kept.is_none()
        {
            problems.insert(root.join(MANIFEST));
        }
        if current.is_some() && phase != "forget" && !exists(&self.state.join(DIRECTORIES)) {
            problems.insert(self.state.join(DIRECTORIES));
        }
        let prior = if phase == "commit" && committed {
            kept.as_ref()
        } else {
            current
        };
        let next = incoming.or(current.filter(|_| phase == "commit" && committed));
        let package_dirs = package_directory_names();
        let incoming_dirs = next.map(|stored| directories(&stored.manifest));
        let allowed = incoming_dirs.as_ref().unwrap_or(&package_dirs);
        for name in &journal.created {
            if !allowed.contains(name) {
                problems.insert(self.state.join(JOURNAL));
                problems.insert(self.prefix.join(name));
            }
        }
        let allowed = [prior, next]
            .into_iter()
            .flatten()
            .flat_map(|stored| directories(&stored.manifest))
            .collect();
        for name in self.unowned_directories(&allowed)? {
            problems.insert(self.state.join(DIRECTORIES));
            problems.insert(self.prefix.join(name));
        }
        let retained_source = journal.action == "rollback";
        // Recovery only deletes these copies, and an interrupted copy leaves one incomplete.
        let disposable_stage = !retained_source && matches!(phase, "stage" | "discard");
        if (matches!(phase, "activate" | "commit" | "retain") || retained_source) && next.is_none()
        {
            problems.insert(stage.as_ref().unwrap().join(MANIFEST));
        }
        if let Some(next) = next {
            for entry in &next.manifest.files {
                // Only replacement actions have an incoming manifest.
                let stage = stage.as_ref().expect("validated incoming location");
                let staged = stage.join(&entry.path);
                let staged_exists = exists(&staged);
                let live = self.prefix.join(&entry.path);
                if staged_exists
                    && !disposable_stage
                    && verify_entry(stage, entry, &next.manifest.target).is_err()
                {
                    problems.insert(staged.clone());
                }
                match phase {
                    "activate" if staged_exists == exists(&live) => {
                        problems.insert(live);
                    }
                    "commit" | "activate" if !staged_exists => {
                        if verify_entry(self.prefix, entry, &next.manifest.target).is_err() {
                            problems.insert(live);
                        }
                    }
                    "commit" if staged_exists => {
                        problems.insert(staged);
                    }
                    "stage" | "discard" if retained_source && !staged_exists => {
                        problems.insert(staged);
                    }
                    "retain" if !staged_exists => {
                        problems.insert(staged);
                    }
                    _ => {}
                }
            }
        }
        if let Some(prior) = prior {
            let incoming_paths: BTreeSet<_> = next
                .into_iter()
                .flat_map(|stored| &stored.manifest.files)
                .map(|entry| entry.path.as_str())
                .collect();
            for entry in &prior.manifest.files {
                let live = self.prefix.join(&entry.path);
                if phase == "activate"
                    && !incoming_paths.contains(entry.path.as_str())
                    && exists(&live)
                {
                    problems.insert(live.clone());
                }
                let retained = keep.as_ref().map(|root| root.join(&entry.path));
                let saved = retained.as_ref().is_some_and(|path| exists(path));
                let root = match phase {
                    "retain" if saved == exists(&live) => {
                        problems.insert(live);
                        continue;
                    }
                    "activate" | "commit" => keep.as_deref(),
                    "retain" if saved => keep.as_deref(),
                    "remove" if !exists(&live) => None,
                    "forget" => {
                        if exists(&live) {
                            problems.insert(live);
                        }
                        None
                    }
                    _ => Some(self.prefix),
                };
                if let Some(root) = root
                    && verify_entry(root, entry, &prior.manifest.target).is_err()
                {
                    problems.insert(root.join(&entry.path));
                }
                if saved && kept.is_none() {
                    problems.insert(keep.as_ref().unwrap().join(MANIFEST));
                }
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            let paths = problems
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>();
            Err(format!(
                "recovery found changed files or inconsistent ownership: {}; nothing changed",
                paths.join(", ")
            ))
        }
    }
}
