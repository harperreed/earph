// ABOUTME: Emits a CycloneDX 1.6 bill of materials from the dependency inventory.
// ABOUTME: Binds each component to its Cargo.lock checksum and recorded license terms.
use crate::{inventory, read_bounded, sha256};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const SCOPE: &str = "Every locked registry package in the audited workspace feature union, including build, generator, and other-platform packages. This does not assert that a component is linked into a product.";

/// Reads each registry archive checksum from Cargo.lock by package name and version.
fn checksums(lock: &str) -> BTreeMap<(&str, &str), &str> {
    let mut found = BTreeMap::new();
    for block in lock.split("[[package]]").skip(1) {
        let field = |key: &str| {
            block.lines().find_map(|line| {
                line.strip_prefix(key)?
                    .strip_prefix(" = \"")?
                    .strip_suffix('"')
            })
        };
        if let (Some(name), Some(version), Some(checksum)) =
            (field("name"), field("version"), field("checksum"))
        {
            found.insert((name, version), checksum);
        }
    }
    found
}

/// Builds the document from an inventory and the exact Cargo.lock bytes; it reads no clock.
pub fn cyclonedx(inventory: &Value, lock: &[u8]) -> Result<Value, String> {
    let checksums = checksums(std::str::from_utf8(lock).map_err(|_| "non-UTF8 Cargo.lock")?);
    let mut components = Vec::new();
    for package in inventory["packages"]
        .as_array()
        .ok_or("missing inventory packages")?
    {
        let field = |key: &str| package[key].as_str().ok_or("incomplete inventory package");
        let (name, version) = (field("name")?, field("version")?);
        let checksum = checksums
            .get(&(name, version))
            .ok_or_else(|| format!("Cargo.lock has no checksum for {name} {version}"))?;
        let purl = format!("pkg:cargo/{name}@{}", version.replace('+', "%2B"));
        let license = match package["license_provenance"]["selected_license"].as_str() {
            Some(selected) => json!({"license":{"id":selected,"acknowledgement":"concluded"}}),
            None => {
                let declared: Vec<_> = field("license_expression")?
                    .split('/')
                    .map(str::trim)
                    .collect();
                json!({"expression":declared.join(" OR ")})
            }
        };
        components.push(json!({
            "type":"library", "bom-ref":purl, "name":name, "version":version, "purl":purl,
            "hashes":[{"alg":"SHA-256","content":checksum}], "licenses":[license],
        }));
    }
    Ok(json!({
        "$schema":"http://cyclonedx.org/schema/bom-1.6.schema.json",
        "bomFormat":"CycloneDX", "specVersion":"1.6", "version":1,
        "metadata":{
            "component":{
                "type":"application", "bom-ref":"earph", "name":"earph",
                "version":env!("CARGO_PKG_VERSION"), "licenses":[{"license":{"id":"MIT"}}],
            },
            "properties":[
                {"name":"earph:cargo_lock_sha256","value":sha256(lock)},
                {"name":"earph:scope","value":SCOPE},
            ],
        },
        "components":components,
    }))
}

pub fn snapshot() -> Result<Value, String> {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    cyclonedx(
        &inventory::snapshot()?.0,
        &read_bounded(&lock, 4 * 1024 * 1024)?,
    )
}

pub fn validate(bom: &Value) -> Result<(), String> {
    if *bom != snapshot()? {
        return Err("bill of materials differs from the locked dependency inventory".into());
    }
    Ok(())
}
