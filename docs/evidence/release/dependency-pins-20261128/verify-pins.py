# ABOUTME: Compares one Earph commit's dependency inventory to its locked and cached source packages.
# ABOUTME: Reads candidate decisions and implemented wire protocol identifiers from the same commit.
import argparse
import datetime
import hashlib
import json
import re
import subprocess
import tomllib
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__ or "Verify the locked dependency and protocol inputs at one commit.")
parser.add_argument("commit")
parser.add_argument("crate_cache", type=Path)
args = parser.parse_args()
commit = subprocess.check_output(["git", "rev-parse", "--verify", args.commit + "^{commit}"], text=True).strip()
started = datetime.datetime.now(datetime.UTC).isoformat()

def blob(path):
    return subprocess.check_output(["git", "cat-file", "blob", commit + ":" + path])

def sha(data):
    return hashlib.sha256(data).hexdigest()

def require(condition, message):
    if not condition:
        raise SystemExit(message)

lockfile = blob("Cargo.lock")
inventory_file = blob("docs/dependency-lock.json")
inventory = json.loads(inventory_file)
packages = [p for p in tomllib.loads(lockfile.decode())["package"] if "source" in p]

def identity(package):
    return package["name"], package["version"], package["source"]

require(sorted(map(identity, packages)) == sorted(map(identity, inventory["packages"])), "Cargo.lock and the inventory disagree")
for p in packages:
    require(p["source"] == "registry+https://github.com/rust-lang/crates.io-index", "Unexpected source: " + p["source"])
    path = args.crate_cache / (p["name"] + "-" + p["version"] + ".crate")
    with path.open("rb") as f:
        require(hashlib.file_digest(f, "sha256").hexdigest() == p["checksum"], "Source archive differs: " + path.name)

versions = {(p["name"], p["version"]) for p in packages}
external_names = {p["name"] for p in packages}
decisions = {}
for candidate in inventory["candidates"]:
    name = candidate["name"]
    if candidate["status"] == "selected":
        if name == "operational store":
            require(candidate["revision"] == "versioned JSON checkpoints v1", "Unexpected first-party store format")
        else:
            package, version = candidate["revision"].split(";")[0].split()
            require((package, version) in versions, "Unpinned candidate: " + name)
    else:
        require(candidate["status"] == "not_adopted" and name not in external_names, "Undecided or linked candidate: " + name)
        require(name.encode() in blob(candidate["decision"]), "Missing decision for " + name)
    decisions[name] = candidate["status"]
require({"camilladsp", "sendspin-rs", "sendspin"}.isdisjoint(external_names), "Runtime links an excluded third-party API")

wire = {p["name"]: p for p in inventory["protocols"]}
sendspin = re.search(rb'pub const SPEC_REVISION: &str = "([0-9a-f]{40})"', blob("crates/earph-sendspin/src/lib.rs"))[1].decode()
require(wire["Sendspin"]["pins"] == ["Sendspin/spec@" + sendspin], "Sendspin implementation and inventory differ")
upnp = wire["UPnP"]
paths = subprocess.check_output(["git", "ls-tree", "-r", "--name-only", commit, "--", *upnp["sources"]], text=True).splitlines()
sources = b"\n".join(blob(path) for path in paths)
for pin in upnp["pins"]:
    require(pin.encode() in sources, "UPnP source does not contain " + pin)

comparison = blob("docs/superpowers/plans/2026-11-21-sendspin-player.md").decode()
sdk = re.search(r"Rust SDK comparison remains ([0-9a-f]{40})", comparison)[1]
peer = re.search(r"actual Python peer remains aiosendspin ([\d.]+) at ([0-9a-f]{40})", comparison)
camilla = re.search(rb"CamillaDSP configuration and coefficients use revision `([0-9a-f]{40})", blob("docs/superpowers/plans/2026-11-18-q-shelf-import.md"))[1].decode()
print(json.dumps({"started_at": started, "finished_at": datetime.datetime.now(datetime.UTC).isoformat(),
    "commit": commit, "lock_sha256": sha(lockfile), "inventory_sha256": sha(inventory_file),
    "matching_registry_archives": len(packages), "candidates": decisions, "sendspin_spec": sendspin,
    "sendspin_sdk_comparison": sdk, "sendspin_peer_version": peer[1], "sendspin_peer_revision": peer[2],
    "camilladsp_configuration_reference": camilla, "implemented_upnp_pins": upnp["pins"]}, indent=2))
