// ABOUTME: Builds real package requests for package and installation tests.
// ABOUTME: Uses a minimal ELF header fixture and the locked MPL source archives.
use earph_harness::{
    package::{PackageRequest, Product},
    sha256,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
pub fn product(root: &Path, name: &str) -> Product {
    // This is only a minimal ELF parser fixture, never app execution evidence.
    let mut bytes = vec![0u8; 64];
    bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
    bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
    bytes[24..32].copy_from_slice(&0x400000u64.to_le_bytes());
    bytes[52..54].copy_from_slice(&64u16.to_le_bytes());
    bytes.extend_from_slice(name.as_bytes());
    let path = root.join(name);
    fs::write(&path, &bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    Product {
        path,
        byte_length: bytes.len() as u64,
        sha256: sha256(&bytes),
    }
}
pub fn request(root: &Path) -> PackageRequest {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sources = root.join("sources");
    fs::create_dir(&sources).unwrap();
    let inventory: serde_json::Value =
        serde_json::from_slice(&fs::read(workspace.join("docs/dependency-lock.json")).unwrap())
            .unwrap();
    let lock = fs::read(workspace.join("Cargo.lock")).unwrap();
    let packages: Vec<_> = inventory["packages"].as_array().unwrap().iter().filter(|p| p["license_expression"] == "MPL-2.0").map(|p| {
        let name=p["name"].as_str().unwrap(); let version=p["version"].as_str().unwrap();
        let archive=format!("{name}-{version}.crate");
        let cache=std::env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cargo")).join("registry/cache");
        let source=fs::read_dir(cache).unwrap().map(|e|e.unwrap().path().join(&archive)).find(|p|p.is_file()).expect("locked source archive must be cached; run cargo fetch --locked first");
        let bytes=fs::read(source).unwrap(); fs::write(sources.join(&archive),&bytes).unwrap();
        serde_json::json!({"name":name,"version":version,"archive":archive,"byte_length":bytes.len(),"sha256":sha256(&bytes),"public_archive_url":format!("https://static.crates.io/crates/{name}/{name}-{version}.crate")})
    }).collect();
    fs::write(sources.join("index.json"),serde_json::to_vec(&serde_json::json!({"schema_version":1,"scope":"All exact MPL-2.0 packages in the audited workspace feature union. This does not assert that every archive is linked into every product.","license":"MPL-2.0","source_form":"Unmodified crates.io source archives","cargo_lock_sha256":sha256(&lock),"dependency_inventory_sha256":sha256(&fs::read(workspace.join("docs/dependency-lock.json")).unwrap()),"packages":packages})).unwrap()).unwrap();
    let build_record = root.join("build.json");
    fs::write(&build_record, br#"{"workspace_version":"0.1.0","target":"x86_64-unknown-linux-gnu","source_commit":null,"source_archive_sha256":null,"profile":"debug","rustc_version":null}"#).unwrap();
    PackageRequest {
        target: "x86_64-unknown-linux-gnu".into(),
        desktop: product(root, "desktop"),
        engine: product(root, "engine"),
        player: product(root, "player"),
        credential_helper: product(root, "credential-helper"),
        workspace_manifest: workspace.join("Cargo.toml"),
        cargo_lock: workspace.join("Cargo.lock"),
        dependency_inventory: workspace.join("docs/dependency-lock.json"),
        license: workspace.join("LICENSE"),
        specification_license: workspace.join("SENDSPIN-SPEC-LICENSE.md"),
        notices: workspace.join("THIRD_PARTY_NOTICES.txt"),
        build_record,
        mpl_sources: sources,
        linux_final_prefix: Some("/opt/earph".into()),
    }
}
