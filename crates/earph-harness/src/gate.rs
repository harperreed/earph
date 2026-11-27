// ABOUTME: Decides release readiness from the requirement catalog and the evidence index.
// ABOUTME: Counts only a complete, self-declared passing record as a pass.
use crate::{catalog::validate_catalog, read_bounded};
use serde::{Deserialize, Serialize};
use serde_json::Value;
mod qualification;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

const MAX_BYTES: usize = 2 * 1024 * 1024;

/// What still stands between an entry and passing evidence.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum GateKind {
    SoftwareRecord,
    PhysicalSetup,
    Signing,
    Legal,
}

/// The index's claim about how much of an entry one record covers.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Complete,
    Scoped,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    schema_version: u32,
    links: BTreeMap<String, Vec<Link>>,
    gates: BTreeMap<String, Vec<GateKind>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    record: String,
    scope: Scope,
}
#[derive(Deserialize)]
struct Catalog {
    requirements: Vec<Entry>,
    acceptance_scenarios: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    id: String,
    milestone: String,
    evidence: Vec<String>,
    #[serde(alias = "verification_status")]
    status: String,
    #[serde(default)]
    requirement_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Evidence {
    pub record: String,
    pub kind: &'static str,
    pub declared_scope: Scope,
    pub record_status: Option<String>,
    pub names_id: bool,
    pub counts_as_pass: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_error: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct Row {
    pub id: String,
    pub milestone: String,
    pub status: &'static str,
    pub verified: bool,
    pub blocked_by: Vec<GateKind>,
    pub evidence: Vec<Evidence>,
}
#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub first_release: usize,
    pub pass: usize,
    pub partial: usize,
    pub not_run: usize,
}
#[derive(Debug, Serialize)]
pub struct Summary {
    pub requirements: Counts,
    pub scenarios: Counts,
    pub verified_requirements: usize,
    pub verified_scenarios: usize,
    /// First-release requirements blocked by each gate kind.
    pub blocked_by: BTreeMap<GateKind, usize>,
}
#[derive(Debug, Serialize)]
pub struct Report {
    pub schema_version: u32,
    pub release_ready: bool,
    pub summary: Summary,
    pub requirements: Vec<Row>,
    pub scenarios: Vec<Row>,
    pub deferred: Vec<String>,
    /// Complete records whose execution details or artifact bytes could not be verified.
    pub evidence_validation: BTreeMap<String, String>,
}

impl Report {
    /// Counts the records and links that the consistency checks covered.
    pub fn coverage(&self) -> (usize, usize) {
        let links = self.requirements.iter().chain(&self.scenarios);
        let records: BTreeSet<_> = links
            .clone()
            .flat_map(|row| row.evidence.iter().map(|e| e.record.as_str()))
            .collect();
        (records.len(), links.map(|row| row.evidence.len()).sum())
    }

    pub fn summary_text(&self) -> String {
        let line = |name: &str, c: &Counts| {
            format!(
                "{name}: {} of {} pass, {} partial, {} not run\n",
                c.pass, c.first_release, c.partial, c.not_run
            )
        };
        let blocked: Vec<_> = self
            .summary
            .blocked_by
            .iter()
            .map(|(kind, count)| format!("{} {count}", gate_name(*kind)))
            .collect();
        format!(
            "release gate: {}\n{}{}verified requirements: {} of {}\nverified scenarios: {} of {}\nrequirements blocked by: {}\ncomplete records awaiting verification: {}\ndeferred: {}\n",
            if self.release_ready {
                "READY"
            } else {
                "NOT READY"
            },
            line("catalog requirements", &self.summary.requirements),
            line("catalog scenarios", &self.summary.scenarios),
            self.summary.verified_requirements,
            self.summary.requirements.first_release,
            self.summary.verified_scenarios,
            self.summary.scenarios.first_release,
            if blocked.is_empty() {
                "nothing".into()
            } else {
                blocked.join(", ")
            },
            self.evidence_validation.len(),
            self.deferred.len()
        )
    }
}

fn gate_name(kind: GateKind) -> &'static str {
    match kind {
        GateKind::SoftwareRecord => "software_record",
        GateKind::PhysicalSetup => "physical_setup",
        GateKind::Signing => "signing",
        GateKind::Legal => "legal",
    }
}

/// Maps the catalog's three path conventions onto one repository-relative form.
/// `docs/…` and `crates/…` already start at the repository; `evidence/…` and bare names start at `docs/`.
fn repository_path(catalog_path: &str) -> String {
    if catalog_path.starts_with("docs/") || catalog_path.starts_with("crates/") {
        catalog_path.to_owned()
    } else {
        format!("docs/{catalog_path}")
    }
}

fn names(record: &Value, id: &str) -> bool {
    ["requirement_ids", "acceptance_ids"].iter().any(|key| {
        record[key]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == id))
    }) || ["requirements", "acceptance"]
        .iter()
        .any(|key| record[key].get(id).is_some())
}

/// A record passes for an entry only by its own words: status `pass`, the entry named, no narrower verdict.
fn says_pass(record: &Value, id: &str) -> bool {
    record["status"] == "pass"
        && names(record, id)
        && ["requirement_status", "acceptance_status"]
            .iter()
            .all(|key| record.get(key).is_none_or(|v| v == "pass"))
        && ["requirements", "acceptance"]
            .iter()
            .all(|key| record[key].get(id).is_none_or(|v| v == "pass"))
}

// Several requirements can cite the same complete record. Bind verification to the exact bytes.
type CheckedRecords = BTreeMap<String, (String, Result<(), String>)>;

fn inspect(
    root: &Path,
    id: &str,
    link: &Link,
    checked: Option<&mut CheckedRecords>,
) -> Result<Evidence, String> {
    let path = Path::new(&link.record);
    if !(link.record.starts_with("docs/") || link.record.starts_with("crates/"))
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!(
            "{id}: not a repository-relative path: {}",
            link.record
        ));
    }
    let file = root
        .join(path)
        .canonicalize()
        .map_err(|_| format!("{id}: missing record: {}", link.record))?;
    if !file.starts_with(root) || !file.is_file() {
        return Err(format!(
            "{id}: record is not a repository file: {}",
            link.record
        ));
    }
    let kind = match path.extension().and_then(|e| e.to_str()) {
        Some("json") => "record",
        Some("rs") => "test_source",
        _ => "document",
    };
    let (record, bytes) = if kind == "record" {
        let bytes = read_bounded(&file, MAX_BYTES)?;
        let record: Value = serde_json::from_slice(&bytes)
            .map_err(|_| format!("{id}: invalid record JSON: {}", link.record))?;
        (record, bytes)
    } else {
        (Value::Null, Vec::new())
    };
    let counts_as_pass = says_pass(&record, id) && link.scope == Scope::Complete;
    if link.scope == Scope::Complete && !counts_as_pass {
        return Err(format!(
            "{id}: index declares complete scope, but {} does not itself say pass for {id}",
            link.record
        ));
    }
    let mut verification_error = None;
    if counts_as_pass && let Some(checked) = checked {
        let digest = crate::sha256(&bytes);
        match checked.entry(link.record.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert((digest, qualification::verify(root, &file, &record)));
            }
            std::collections::btree_map::Entry::Occupied(entry) if entry.get().0 != digest => {
                return Err(format!(
                    "{id}: evidence record changed during verification: {}",
                    link.record
                ));
            }
            _ => {}
        }
        verification_error = checked[&link.record].1.as_ref().err().cloned();
    }
    Ok(Evidence {
        record: link.record.clone(),
        kind,
        declared_scope: link.scope,
        record_status: record["status"].as_str().map(str::to_owned),
        names_id: names(&record, id),
        counts_as_pass,
        verification_error,
    })
}

fn row(
    root: &Path,
    entry: &Entry,
    index: &Index,
    problems: &mut Vec<String>,
    mut checked: Option<&mut CheckedRecords>,
) -> Row {
    let id = &entry.id;
    let links = index.links.get(id).map(Vec::as_slice).unwrap_or_default();
    let indexed: BTreeSet<_> = links.iter().map(|link| link.record.clone()).collect();
    if indexed.len() != links.len() {
        problems.push(format!("{id}: duplicate record in index"));
    }
    let cataloged: BTreeSet<_> = entry.evidence.iter().map(|p| repository_path(p)).collect();
    if cataloged != indexed {
        let differing: Vec<_> = cataloged.symmetric_difference(&indexed).cloned().collect();
        problems.push(format!(
            "{id}: catalog evidence and index differ: {}",
            differing.join(", ")
        ));
    }
    let mut evidence = Vec::new();
    for link in links {
        match inspect(root, id, link, checked.as_deref_mut()) {
            Ok(item) => evidence.push(item),
            Err(problem) => problems.push(problem),
        }
    }
    // A test source or a document shows intent. Only a recorded run moves an entry off `not_run`.
    let status = if evidence.iter().any(|e| e.counts_as_pass) {
        "pass"
    } else if evidence.iter().any(|e| e.kind == "record") {
        "partial"
    } else {
        "not_run"
    };
    let tolerated = status != "pass" && ["fail", "blocked"].contains(&entry.status.as_str());
    if entry.status != status && !tolerated {
        problems.push(format!(
            "{id}: catalog status {}, evidence supports {status}",
            entry.status
        ));
    }
    Row {
        id: id.clone(),
        milestone: entry.milestone.clone(),
        status,
        verified: checked.is_some()
            && evidence
                .iter()
                .any(|e| e.counts_as_pass && e.verification_error.is_none()),
        blocked_by: index.gates.get(id).cloned().unwrap_or_default(),
        evidence,
    }
}

fn counts(rows: &[Row]) -> Counts {
    let count = |status| rows.iter().filter(|row| row.status == status).count();
    Counts {
        first_release: rows.len(),
        pass: count("pass"),
        partial: count("partial"),
        not_run: count("not_run"),
    }
}

/// Checks that the catalog and the index agree, then reports the release verdict.
/// An `Err` lists every inconsistency; a not-ready release is an `Ok` report.
pub fn evaluate(root: &Path, catalog: &[u8], index: &[u8]) -> Result<Report, String> {
    inspect_catalog(root, catalog, index, Some(&mut CheckedRecords::new()))
}

/// Check only the catalog's links and claims, independent of historical checkouts and artifacts.
pub fn index_coverage(root: &Path, catalog: &[u8], index: &[u8]) -> Result<(usize, usize), String> {
    Ok(inspect_catalog(root, catalog, index, None)?.coverage())
}

fn inspect_catalog(
    root: &Path,
    catalog: &[u8],
    index: &[u8],
    mut checked: Option<&mut CheckedRecords>,
) -> Result<Report, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "cannot resolve repository root")?;
    validate_catalog(catalog)?;
    let catalog: Catalog = serde_json::from_slice(catalog).map_err(|e| e.to_string())?;
    if index.len() > MAX_BYTES {
        return Err("evidence index exceeds 2 MiB".into());
    }
    let index: Index =
        serde_json::from_slice(index).map_err(|e| format!("invalid evidence index: {e}"))?;
    if index.schema_version != 1 {
        return Err("unsupported evidence index schema".into());
    }
    let mut problems = Vec::new();
    let known: BTreeSet<_> = catalog
        .requirements
        .iter()
        .chain(&catalog.acceptance_scenarios)
        .map(|entry| entry.id.as_str())
        .collect();
    for id in index.links.keys().chain(index.gates.keys()) {
        if !known.contains(id.as_str()) {
            problems.push(format!("unknown catalog ID: {id}"));
        }
    }
    let first_release = |entry: &&Entry| entry.milestone != "LATER";
    let mut requirements: Vec<Row> = catalog
        .requirements
        .iter()
        .map(|entry| row(&root, entry, &index, &mut problems, checked.as_deref_mut()))
        .collect();
    let mut scenarios: Vec<Row> = catalog
        .acceptance_scenarios
        .iter()
        .map(|entry| row(&root, entry, &index, &mut problems, checked.as_deref_mut()))
        .collect();
    for row in &requirements {
        let gated = !row.blocked_by.is_empty();
        match (row.milestone != "LATER", row.status == "pass", gated) {
            (true, false, false) => problems.push(format!(
                "{} has no passing evidence and declares no gate",
                row.id
            )),
            (true, true, true) => {
                problems.push(format!("{} passes and still declares a gate", row.id))
            }
            (false, _, true) => {
                problems.push(format!("{} is deferred and declares a gate", row.id))
            }
            _ => {}
        }
    }
    // A scenario inherits the gates of its open requirements; with none open, only its own record is missing.
    for (row, entry) in scenarios.iter_mut().zip(&catalog.acceptance_scenarios) {
        if !row.blocked_by.is_empty() {
            problems.push(format!("{}: declare gates on requirements only", row.id));
        }
        if row.status != "pass" {
            let inherited: BTreeSet<_> = requirements
                .iter()
                .filter(|r| entry.requirement_ids.contains(&r.id))
                .flat_map(|r| r.blocked_by.iter().copied())
                .collect();
            row.blocked_by = if inherited.is_empty() {
                vec![GateKind::SoftwareRecord]
            } else {
                inherited.into_iter().collect()
            };
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let deferred = catalog
        .requirements
        .iter()
        .chain(&catalog.acceptance_scenarios)
        .filter(|entry| !first_release(entry))
        .map(|entry| entry.id.clone())
        .collect();
    requirements.retain(|row| row.milestone != "LATER");
    scenarios.retain(|row| row.milestone != "LATER");
    let mut blocked_by = BTreeMap::new();
    for kind in requirements.iter().flat_map(|row| &row.blocked_by) {
        *blocked_by.entry(*kind).or_insert(0) += 1;
    }
    let evidence_validation: BTreeMap<_, _> = checked
        .into_iter()
        .flat_map(std::mem::take)
        .filter_map(|(path, (_, result))| result.err().map(|error| (path, error)))
        .collect();
    let verified = |rows: &[Row]| rows.iter().filter(|row| row.verified).count();
    let summary = Summary {
        requirements: counts(&requirements),
        scenarios: counts(&scenarios),
        verified_requirements: verified(&requirements),
        verified_scenarios: verified(&scenarios),
        blocked_by,
    };
    Ok(Report {
        schema_version: 1,
        release_ready: summary.verified_requirements == summary.requirements.first_release
            && summary.verified_scenarios == summary.scenarios.first_release,
        summary,
        requirements,
        scenarios,
        deferred,
        evidence_validation,
    })
}
