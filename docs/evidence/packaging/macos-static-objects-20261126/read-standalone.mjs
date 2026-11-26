// ABOUTME: Classifies standalone object owners in four previously recorded Apple linker maps.
// ABOUTME: Checks the frozen map digests and prints counts and source names without paths or raw symbols.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, readFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const [directory] = process.argv.slice(2);
assert(process.argv.length === 3, 'usage: node read-standalone.mjs PRIVATE_MAP_DIRECTORY');
const frozen = JSON.parse(readFileSync(new URL('verification.json', import.meta.url)));
const swiftDirectory = 'macos/Sources/Earph';
const swiftFiles = execFileSync('git', [
  '-C', fileURLToPath(new URL('.', import.meta.url)), 'ls-tree', '--full-tree', '--name-only',
  frozen.declared_build.source_commit + ':' + swiftDirectory,
], { encoding: 'utf8' }).trimEnd().split('\n').filter(name => name.endsWith('.swift'));
const generated = new Set(['earph_desktop.swift', 'earph_ffi.swift']);
const shims = ['alloc', 'dealloc', 'realloc', 'alloc_zeroed', 'no_alloc_shim_is_unstable_v2'];

async function classify(product, expected) {
  const map = createReadStream(join(directory, (product === 'earph-desktop' ? 'desktop' : product) + '.map'));
  const hash = createHash('sha256');
  map.on('data', bytes => hash.update(bytes));
  const owners = new Map(), live = new Set(), standalone = new Map();
  let section, textStart, textEnd;
  for await (const line of createInterface({ input: map, crlfDelay: Infinity })) {
    if (line.startsWith('# ') && line.endsWith(':')) {
      section = line;
    } else if (section === '# Object files:' && line.startsWith('[')) {
      const match = /^\[\s*(\d+)\]\s+(.+)$/.exec(line);
      assert(match && !owners.has(match[1]), 'unknown or repeated object index');
      owners.set(match[1], match[2]);
    } else if (section === '# Sections:' && line.endsWith('\t__TEXT\t__text')) {
      const [address, size] = line.split(/\s+/).map(Number);
      assert(textStart === undefined && size > 0 && Number.isSafeInteger(address + size));
      textStart = address;
      textEnd = address + size;
    } else if (section === '# Symbols:' && line.startsWith('0x')) {
      const match = /^(0x[\da-f]+)\s+(0x[\da-f]+)\s+\[\s*(\d+)\]\s+(.+)$/i.exec(line);
      assert(match && owners.has(match[3]) && textEnd !== undefined, 'unrecognized symbol or owner');
      const [, address, size, id, symbol] = match;
      if (!Number(size) || Number(address) < textStart || Number(address) >= textEnd) continue;
      assert(Number(address) + Number(size) <= textEnd);
      live.add(id);
      const owner = owners.get(id);
      if (/\.(?:a|rlib)\([^/()]+\)$/.test(owner)) continue;
      assert(!owner.endsWith(')'), 'unknown archive spelling');
      if (!standalone.has(id)) standalone.set(id, { name: basename(owner), symbols: [] });
      standalone.get(id).symbols.push(symbol);
    }
  }
  assert.equal(hash.digest('hex'), expected.link_map_sha256, 'map differs from the retained candidate');
  assert.equal(live.size, expected.live_object_count);
  assert.equal(standalone.size, expected.standalone_or_linker_objects);

  if (product === 'earph-desktop') {
    const authored = [], bindings = [];
    for (const { name, symbols } of standalone.values()) {
      assert(name.endsWith('-1.o') && symbols.some(s => s.startsWith('_$s')), 'unknown Swift object');
      const input = name.slice(0, -4) + '.swift';
      if (generated.has(input)) {
        assert(symbols.some(s => s.includes('RustBuffer')), 'missing binding runtime symbol');
        bindings.push(input);
      } else {
        assert(swiftFiles.includes(input), 'no matching app source');
        authored.push(input);
      }
    }
    assert.deepEqual(authored.sort(), swiftFiles.sort());
    assert.deepEqual(bindings.sort(), [...generated].sort());
    return { standalone: standalone.size, authored_swift_sources: authored, generated_swift_sources: bindings };
  }
  const codegen = [], allocatorShims = [], serdeMentions = new Set();
  const crate = product.replaceAll('-', '_');
  for (const { name, symbols } of standalone.values()) {
    assert(name.startsWith(crate + '-') && name.endsWith('.rcgu.o'), 'unexpected standalone Rust owner');
    const unit = /-cgu\.(\d+)\.rcgu\.o$/.exec(name);
    if (unit) {
      codegen.push(Number(unit[1]));
      for (const dependency of ['serde_core', 'serde_json']) {
        if (symbols.some(s => s.includes(dependency))) serdeMentions.add(dependency);
      }
    } else {
      assert.equal(symbols.length, shims.length);
      for (const shim of shims) assert(symbols.some(s => s.includes('___rustc') && s.endsWith('___rust_' + shim)));
      allocatorShims.push(name);
    }
  }
  assert.equal(allocatorShims.length, 1);
  return { standalone: standalone.size, product_codegen_units: codegen.sort((a, b) => a - b),
    compiler_allocator_shims: allocatorShims.length, serde_names_in_codegen_symbols: [...serdeMentions].sort() };
}

const products = {};
for (const [product, expected] of Object.entries(frozen.products)) products[product] = await classify(product, expected);
console.log(JSON.stringify(products, null, 2));
