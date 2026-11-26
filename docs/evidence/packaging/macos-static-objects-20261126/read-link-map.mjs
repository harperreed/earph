// ABOUTME: Identifies non-Rust archive members with live instructions in an Apple linker map.
// ABOUTME: Checks their bytes against named reference archives and compares the product with the file at the recorded link path.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { basename } from "node:path";
import { createInterface } from "node:readline";

const [mapPath, product, ...references] = process.argv.slice(2);
assert(mapPath && product && references.length, "usage: node read-link-map.mjs MAP MACH_O REFERENCE_ARCHIVE...");
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
async function fileHash(path) {
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest("hex");
}

// The object table includes archive members even when dead stripping discarded their code.
// Count an object only if a live symbol occupies bytes inside __TEXT,__text.
const objects = new Map();
const live = new Set();
let section, linkedPath, start, end;
for await (const line of createInterface({ input: createReadStream(mapPath, { encoding: "latin1" }), crlfDelay: Infinity })) {
  if (line === "# Object files:" || line === "# Sections:" || line === "# Symbols:") {
    section = line;
  } else if (line === "# Dead Stripped Symbols:") {
    break;
  } else if (!section && line.startsWith("# Path: ")) {
    linkedPath = Buffer.from(line.slice(8), "latin1").toString("utf8");
  } else if (section === "# Object files:" && line.startsWith("[")) {
    const match = /^\[\s*(\d+)\]\s+(.+)$/.exec(line);
    assert(match && !objects.has(match[1]), "invalid or repeated object index");
    objects.set(match[1], Buffer.from(match[2], "latin1").toString("utf8"));
  } else if (section === "# Sections:" && line.endsWith("\t__TEXT\t__text")) {
    const [address, size] = line.split(/\s+/).map(Number);
    assert(start === undefined && Number.isSafeInteger(address + size) && size > 0, "invalid text section");
    start = address;
    end = address + size;
  } else if (section === "# Symbols:" && line.startsWith("0x")) {
    const match = /^(0x[\da-f]+)\s+(0x[\da-f]+)\s+\[\s*(\d+)\]/i.exec(line);
    assert(match && objects.has(match[3]) && end !== undefined, "unknown symbol owner or text section");
    const address = Number(match[1]), size = Number(match[2]);
    if (size && address >= start && address < end) {
      assert(address + size <= end, "symbol crosses text section");
      live.add(match[3]);
    }
  }
}
assert(section === "# Symbols:" && linkedPath && live.size > 0, "incomplete Apple linker map");
const productHash = await fileHash(product);
assert.equal(await fileHash(linkedPath), productHash, "map names a different linked file");

const archiveTables = new Map();
function table(archive) {
  if (!archiveTables.has(archive)) {
    const names = execFileSync("xcrun", ["ar", "-t", archive], { encoding: "utf8" }).trimEnd().split("\n");
    const counts = new Map();
    for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
    archiveTables.set(archive, counts);
  }
  return archiveTables.get(archive);
}
function memberHash(archive, name) {
  assert.equal(table(archive).get(name), 1, "archive member missing or ambiguous: " + name);
  return digest(execFileSync("xcrun", ["ar", "-p", archive, name], { maxBuffer: 64 * 1024 * 1024 }));
}

const members = [];
let rustCodegen = 0, otherObjects = 0;
for (const id of live) {
  const match = /^(.*\.(?:a|rlib))\(([^/()]+)\)$/.exec(objects.get(id));
  if (!match) {
    assert(!objects.get(id).endsWith(")"), "unknown archive spelling: " + id);
    otherObjects++;
    continue;
  }
  const [, archive, name] = match;
  if (name.endsWith(".rcgu.o")) {
    rustCodegen++;
    continue;
  }
  const sha256 = memberHash(archive, name);
  const sources = references.filter(ref => table(ref).has(name) && memberHash(ref, name) === sha256);
  assert(sources.length > 0, "no matching reference for " + name);
  members.push({ archive: basename(archive), name, sha256, sources: sources.map(path => basename(path)) });
}
members.sort((a, b) => a.archive.localeCompare(b.archive) || a.name.localeCompare(b.name));
const referenceArchives = [];
for (const path of references) referenceArchives.push({ name: basename(path), sha256: await fileHash(path) });
console.log(JSON.stringify({
  product: basename(product), product_sha256: productHash, map_sha256: await fileHash(mapPath),
  text_section_bytes: end - start, live_object_count: live.size, rust_codegen_objects: rustCodegen,
  other_objects: otherObjects, reference_archives: referenceArchives, verified_native_members: members,
}, null, 2));
