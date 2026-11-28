#!/usr/bin/env python3
# ABOUTME: Compare a macOS listener ZIP's dependency inventory and all MPL source archives with its frozen Git commit.
# ABOUTME: Run from an Earph checkout with Python 3.11 or later. The report includes only package identifiers and digests.
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tomllib
from zipfile import ZipFile


def digest(data):
    return hashlib.sha256(data).hexdigest()


def verify(archive, revision):
    root = "Earph Native.app/Contents/Resources/"
    revision = subprocess.check_output(["git", "rev-parse", "--verify", revision + "^{commit}"], text=True).strip()

    def source(name):
        return subprocess.check_output(["git", "show", revision + ":" + name])

    with ZipFile(archive) as bundle:
        inventory = bundle.read(root + "dependency-lock.json")
        lock = bundle.read(root + "Cargo.lock")
        if inventory != source("docs/dependency-lock.json") or lock != source("Cargo.lock"):
            raise ValueError("The ZIP dependency inventory or Cargo.lock differs from the frozen commit.")
        locked = {(p["name"], p["version"]): p.get("checksum") for p in tomllib.loads(lock.decode())["package"]}
        packages = json.loads(inventory)["packages"]
        expected = {f"{p['name']}-{p['version']}.crate": locked[p["name"], p["version"]]
                    for p in packages if p["license_expression"] == "MPL-2.0"}
        prefix = root + "mpl-sources/"
        raw_index = bundle.read(prefix + "index.json")
        index = json.loads(raw_index)
        indexed = {entry["file"]: entry["sha256"] for entry in index}
        actual = sorted(name.removeprefix(prefix) for name in bundle.namelist()
                        if name.startswith(prefix) and name != prefix and name != prefix + "index.json")
        if len(index) != len(indexed) or indexed != expected or actual != sorted(expected):
            raise ValueError("The bundled MPL index and archive set must match the locked MPL packages.")
        for name, checksum in expected.items():
            if digest(bundle.read(prefix + name)) != checksum:
                raise ValueError(f"The full archive {name} does not match its MPL index and Cargo.lock.")
    return {"commit": revision, "inventory_sha256": digest(inventory), "cargo_lock_sha256": digest(lock),
            "mpl_index_sha256": digest(raw_index), "verified_source_archives": indexed}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__ or "Verify the inventory and MPL source archives in a native Mac ZIP.")
    parser.add_argument("archive", type=Path)
    parser.add_argument("revision")
    args = parser.parse_args()
    print(json.dumps(verify(args.archive, args.revision), indent=2))
