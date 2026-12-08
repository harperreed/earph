// ABOUTME: Compare the published preview packages' attribution files and corresponding source archives.
// ABOUTME: Inspect the four Linux ELF products and their embedded font and icon payloads without running them.
import '../../../../scripts/qualification-workspace.mjs';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const [linux, mac, registry] = process.argv.slice(2).map(value => path.resolve(value));
if (!linux || !mac || !registry || process.argv.length !== 5) {
  throw new Error('Usage from repo root: node verify.mjs LINUX_TAR_GZ MAC_ZIP LOCKED_CRATE_CACHE');
}
const json = file => JSON.parse(fs.readFileSync(file));
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const linuxRecord = json('docs/evidence/desktop/receipt-recovery-preview-linux-20261128.json');
const macRecord = json('docs/evidence/desktop/macos-receipt-replay-preview-20261128/package.json');
assert.equal(digest(fs.readFileSync(linux)), linuxRecord.package.sha256);
assert.equal(digest(fs.readFileSync(mac)), macRecord.package.sha256);
assert.equal(linuxRecord.source_commit, macRecord.product_commit);

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'earph-published-package-'));
const read = name => fs.readFileSync(path.join(work, name));
const report = {
  schema_version: 1, date_utc: '2026-11-28', status: 'partial', scoped_result: 'pass',
  requirement_ids: ['REL-01'], acceptance_ids: ['AC-49'], source_commit: linuxRecord.source_commit,
  linux_sha256: linuxRecord.package.sha256, macos_sha256: macRecord.package.sha256,
  distribution_files_identical_across_platforms: {}, linux_products: {},
};
function archivePayloads(lock, crate, paths) {
  const name = crate.name + '-' + crate.version;
  const archive = path.join(registry, name + '.crate');
  const expected = read('share/earph/Cargo.lock').toString().split('[[package]]').filter(section =>
    section.split('\n').includes('name = "' + crate.name + '"') &&
    section.split('\n').includes('version = "' + crate.version + '"'));
  assert.equal(expected.length, 1, name);
  assert.ok(expected[0].split('\n').includes('checksum = "' + lock + '"'), name);
  assert.equal(digest(fs.readFileSync(archive)), lock);
  return Object.fromEntries(paths.map(file => [file,
    execFileSync('tar', ['-xOzf', archive, name + '/' + file])]));
}
try {
  execFileSync('tar', ['-xzf', linux, '-C', work]);
  assert.equal(digest(read('package.json')), linuxRecord.package.manifest_sha256);
  const manifest = json(path.join(work, 'package.json'));
  for (const file of manifest.files) {
    const bytes = read(file.path);
    assert.equal(bytes.length, file.byte_length);
    assert.equal(digest(bytes), file.sha256);
  }
  report.verified_linux_manifest_entries = manifest.files.length;
  const mpl = JSON.parse(read('share/earph/mpl-sources/index.json'));
  const macIndex = JSON.parse(execFileSync('unzip', ['-p', mac, 'Earph Native.app/Contents/Resources/mpl-sources/index.json']));
  const linuxArchives = Object.fromEntries(mpl.packages.map(entry => [entry.archive, entry.sha256]));
  assert.deepEqual(linuxArchives, Object.fromEntries(macIndex.map(entry => [entry.file, entry.sha256])));
  report.mpl_index = { matching_archive_entries: mpl.packages.length, byte_format: 'The Linux package uses a provenance index. The Mac app uses a list of file names and digests.' };
  const sharedFiles = ['Cargo.lock', 'LICENSE', 'SENDSPIN-SPEC-LICENSE.md', 'THIRD_PARTY_NOTICES.txt',
    'dependency-lock.json', ...Object.keys(linuxArchives).sort()
      .map(name => 'mpl-sources/' + name)];
  for (const name of sharedFiles) {
    const apple = execFileSync('unzip', ['-p', mac, 'Earph Native.app/Contents/Resources/' + name],
      { maxBuffer: 32 * 1024 * 1024 });
    const hash = digest(read('share/earph/' + name));
    assert.equal(hash, digest(apple), name);
    if (name.startsWith('mpl-sources/')) assert.equal(hash, linuxArchives[path.basename(name)]);
    report.distribution_files_identical_across_platforms[name] = hash;
  }
  const inventory = JSON.parse(read('share/earph/dependency-lock.json'));
  const fonts = json('docs/evidence/packaging/embedded-font-assets-20261126.json');
  const icon = json('docs/evidence/packaging/native-package-linkage-20261126.json').native_packages.linux.eframe_icon;
  const locked = pkg => {
    const found = inventory.packages.filter(entry => entry.name === pkg);
    assert.equal(found.length, 1, pkg);
    return found[0];
  };
  const payloads = {
    ...archivePayloads(fonts.registry_archive_sha256, locked('epaint_default_fonts'), Object.keys(fonts.fonts)),
    ...archivePayloads(icon.archive_sha256, locked('eframe'), [icon.asset_path]),
  };
  for (const [file, bytes] of Object.entries(payloads)) {
    assert.equal(digest(bytes), file === icon.asset_path ? icon.sha256 : fonts.fonts[file].sha256);
  }
  for (const file of manifest.files.filter(file => file.path.startsWith('bin/'))) {
    const bytes = read(file.path);
    const output = execFileSync('readelf', ['-W', '-d', path.join(work, file.path)], { encoding: 'utf8' });
    const needed = [...output.matchAll(/\(NEEDED\).*?\[(.*?)\]/g)].map(match => match[1]);
    assert.ok(needed.length > 0, file.path);
    const linkedAssets = Object.fromEntries(Object.entries(payloads).map(([name, asset]) => {
      const offset = bytes.indexOf(asset);
      return [name, offset < 0 ? null : offset];
    }));
    report.linux_products[file.path] = { sha256: file.sha256, needed, complete_asset_offsets: linkedAssets };
  }
  assert.equal(Object.keys(report.linux_products).length, 4);
  report.scope = 'Unmodified published Linux desktop, CLI, engine and credential helper. NEEDED entries name direct dependencies. File comparisons cover complete payloads only. Final release selection, transitive runtime loading and legal review remain separate.';
  process.stdout.write(JSON.stringify(report, null, 2) + '\n');
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
