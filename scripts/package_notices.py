# ABOUTME: Collects the redistribution notices and original covered source archives for Earph.
# ABOUTME: Validates each archived crate against the pinned workspace checksum.
import hashlib
import json
import os
from pathlib import Path
import shutil
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def checksum(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def copy_notices(resources):
    for relative in ("LICENSE", "SENDSPIN-SPEC-LICENSE.md", "THIRD_PARTY_NOTICES.txt", "Cargo.lock", "docs/dependency-lock.json"):
        shutil.copyfile(ROOT / relative, resources / Path(relative).name)
    locked = {(p["name"], p["version"]): p.get("checksum") for p in
              tomllib.loads((resources / "Cargo.lock").read_text())["package"]}
    packages = json.loads((resources / "dependency-lock.json").read_text())["packages"]
    cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
    sources = resources / "mpl-sources"
    sources.mkdir()
    index = []
    for package in packages:
        if package["license_expression"] != "MPL-2.0":
            continue
        name, version = package["name"], package["version"]
        archive = f"{name}-{version}.crate"
        digest = locked[name, version]
        original = next((p for p in cache.glob("*/" + archive) if checksum(p) == digest), None)
        if original is None:
            raise ValueError(f"The Cargo cache needs the locked source archive {archive}")
        shutil.copyfile(original, sources / archive)
        index.append({"file": archive, "sha256": digest})
    (sources / "index.json").write_text(json.dumps(index, indent=2) + "\n")
    (resources / "SOURCE-INSTRUCTIONS.txt").write_text(
        "The mpl-sources folder contains the original MPL-2.0 crates for the audited workspace. "
        "To read a crate, unpack it with tar -xzf. Compare its SHA-256 with index.json and Cargo.lock. "
        "THIRD_PARTY_NOTICES.txt includes the dependency and typeface licenses.\n"
    )
