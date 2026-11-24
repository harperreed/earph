// ABOUTME: Checks the CycloneDX bill of materials against the real locked dependency graph.
// ABOUTME: Applies the published 1.6 structural rules that need no schema download.
use earph_harness::{inventory, sbom};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

fn hex(value: &Value, length: usize) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

#[test]
fn bill_of_materials_names_every_locked_package_with_checksum_and_license() {
    let bom = sbom::snapshot().unwrap();
    let (inventory, _) = inventory::snapshot().unwrap();
    let packages = inventory["packages"].as_array().unwrap();
    assert_eq!(
        keys(&bom),
        BTreeSet::from([
            "$schema",
            "bomFormat",
            "components",
            "metadata",
            "specVersion",
            "version"
        ])
    );
    assert_eq!(bom["bomFormat"], "CycloneDX");
    assert_eq!(bom["specVersion"], "1.6");
    assert_eq!(bom["version"], 1);
    assert_eq!(
        bom["$schema"],
        "http://cyclonedx.org/schema/bom-1.6.schema.json"
    );
    let root = &bom["metadata"]["component"];
    assert_eq!(root["type"], "application");
    assert_eq!(root["name"], "earph");
    assert_eq!(root["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(root["licenses"], json!([{"license": {"id": "MIT"}}]));
    let lock = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock")).unwrap();
    assert!(bom["metadata"]["properties"].as_array().unwrap().contains(
        &json!({"name": "earph:cargo_lock_sha256", "value": earph_harness::sha256(&lock)})
    ));

    let components = bom["components"].as_array().unwrap();
    assert_eq!(components.len(), packages.len());
    let mut references = BTreeSet::new();
    for (component, package) in components.iter().zip(packages) {
        assert_eq!(
            keys(component),
            BTreeSet::from([
                "bom-ref", "hashes", "licenses", "name", "purl", "type", "version"
            ])
        );
        assert_eq!(component["type"], "library");
        assert_eq!(component["name"], package["name"]);
        assert_eq!(component["version"], package["version"]);
        let purl = component["purl"].as_str().unwrap();
        assert!(purl.starts_with(&format!("pkg:cargo/{}@", package["name"].as_str().unwrap())));
        assert!(!purl.contains('+') && !purl.contains(' '));
        assert!(references.insert(component["bom-ref"].as_str().unwrap()));
        let hashes = component["hashes"].as_array().unwrap();
        assert_eq!(hashes.len(), 1);
        assert_eq!(hashes[0]["alg"], "SHA-256");
        assert!(hex(&hashes[0]["content"], 64));
        let licenses = component["licenses"].as_array().unwrap();
        assert_eq!(licenses.len(), 1);
        match licenses[0].get("expression") {
            Some(expression) => {
                let expression = expression.as_str().unwrap();
                assert!(!expression.contains('/') && !expression.is_empty());
            }
            None => assert_eq!(licenses[0]["license"]["acknowledgement"], "concluded"),
        }
    }

    let find = |name: &str| components.iter().find(|c| c["name"] == name).unwrap();
    let elected = find("self_cell");
    assert_eq!(
        elected["licenses"],
        json!([{"license": {"id": "Apache-2.0", "acknowledgement": "concluded"}}])
    );
    let lock = String::from_utf8(lock).unwrap();
    let checksum = elected["hashes"][0]["content"].as_str().unwrap();
    assert!(lock.contains(&format!(
        "name = \"self_cell\"\nversion = \"1.3.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{checksum}\""
    )));
    assert_eq!(
        find("ndk-sys")["purl"],
        "pkg:cargo/ndk-sys@0.6.0%2B11769913"
    );
    let legacy = packages
        .iter()
        .position(|p| p["license_expression"] == "MIT/Apache-2.0")
        .unwrap();
    assert_eq!(
        components[legacy]["licenses"],
        json!([{"expression": "MIT OR Apache-2.0"}])
    );
}

#[test]
fn stale_bill_of_materials_is_rejected() {
    let bom = sbom::snapshot().unwrap();
    sbom::validate(&bom).unwrap();
    let mut changed = bom.clone();
    changed["components"][0]["hashes"][0]["content"] = "0".repeat(64).into();
    assert!(sbom::validate(&changed).is_err());
    let mut changed = bom;
    changed["components"].as_array_mut().unwrap().pop();
    assert!(sbom::validate(&changed).is_err());
}
