// ABOUTME: Builds a versioned native consumer archive from one qualified Earph library.
// ABOUTME: Generates both languages from the retained library and carries verified source notices.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const argumentsNeeded = ['qualification', 'library', 'bindgen', 'harness', 'package', 'output'];
const { values } = parseArgs({
  options: {
    help: { type: 'boolean' },
    ...Object.fromEntries(argumentsNeeded.map((name) => [name, { type: 'string' }])),
  },
});
const usage =
  'node scripts/package-ffi-sdk.mjs --qualification SUMMARY.json --library NATIVE_LIBRARY --bindgen BINDGEN --harness HARNESS --package VERIFIED_PACKAGE --output DIRECTORY';
if (values.help) {
  console.log(usage);
  process.exit(0);
}
assert(
  argumentsNeeded.every((name) => values[name] && path.isAbsolute(values[name])),
  usage + ' (absolute paths)',
);
const repo = fileURLToPath(new URL('..', import.meta.url));
const hash = (file) => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const read = (file) => JSON.parse(fs.readFileSync(file));
const qualified = read(values.qualification);
assert(
  qualified.schema_version === 1 &&
    qualified.status === 'pass' &&
    qualified.owner_survives_handle_release === true,
  'expected a passing generated-client qualification',
);
assert.equal(hash(values.library), qualified.library_sha256, 'native library differs from qualified bytes');
execFileSync(values.harness, ['package-verify', '--package', values.package], { timeout: 120000 });
const metadata = read(path.join(values.package, 'package.json'));
assert.equal(
  metadata.workspace_version,
  qualified.binding_version,
  'native package version differs from qualified binding',
);
assert.equal(
  metadata.cargo_lock_sha256,
  hash(path.join(repo, 'Cargo.lock')),
  'native package dependency lock differs from SDK producer',
);
const version = qualified.binding_version;
assert(/^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.+-]+)?$/.test(version), 'invalid qualified version');
const target = metadata.target;
const supported = {
  'x86_64-unknown-linux-gnu': ['linux', 'x64', 'libearph_ffi.so', 62],
  'aarch64-unknown-linux-gnu': ['linux', 'arm64', 'libearph_ffi.so', 183],
  'aarch64-apple-darwin': ['darwin', 'arm64', 'libearph_ffi.dylib', 0x0100000c],
  'x86_64-apple-darwin': ['darwin', 'x64', 'libearph_ffi.dylib', 0x01000007],
};
assert(Object.hasOwn(supported, target), 'unsupported SDK target');
const [platform, arch, libraryName, machine] = supported[target];
assert(process.platform === platform && process.arch === arch, 'package the SDK on its native target');
assert.equal(path.basename(values.library), libraryName);
const bytes = fs.readFileSync(values.library);
if (platform === 'linux') {
  assert(
    bytes.subarray(0, 6).equals(Buffer.from([0x7f, 69, 76, 70, 2, 1])) &&
      bytes.readUInt16LE(16) === 3 &&
      bytes.readUInt16LE(18) === machine,
    'library is not a native ELF shared object for the package target',
  );
} else {
  assert(
    bytes.readUInt32LE(0) === 0xfeedfacf && bytes.readUInt32LE(4) === machine && bytes.readUInt32LE(12) === 6,
    'library is not a native Mach-O dylib for the package target',
  );
}
const name = 'earph-sdk-' + version + '-' + target;
const archive = path.join(values.output, name + '.tar.gz');
fs.mkdirSync(values.output, { recursive: true });
// Publish with a hard link. Keep the disposable stage on the destination filesystem.
const selectBase = fileURLToPath(new URL('./package_stage.py', import.meta.url));
const base = JSON.parse(execFileSync('python3', [selectBase, values.output], {
  encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'],
}));
const work = process.env.EARPH_TEST_WORK_ROOT;
if (!work || fs.statSync(work).dev !== fs.statSync(values.output).dev) {
  process.env.EARPH_TEST_TMP_BASE = base;
  delete process.env.EARPH_TEST_WORK_ROOT;
  await import('./qualification-workspace.mjs');
}
assert(!fs.existsSync(archive), 'SDK archive already exists');
const stage = fs.mkdtempSync(path.join(work, '.sdk-'));
const root = path.join(stage, name);
const files = {};
function copy(source, member, expected) {
  const destination = path.join(root, member);
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.copyFileSync(source, destination, fs.constants.COPYFILE_EXCL);
  fs.chmodSync(destination, 0o644);
  files[member] = hash(destination);
  if (expected) assert.equal(files[member], expected, 'SDK input changed: ' + member);
}
try {
  copy(values.library, 'lib/' + libraryName, qualified.library_sha256);
  for (const language of ['swift', 'kotlin']) {
    const generated = path.join(stage, language);
    execFileSync(
      values.bindgen,
      [
        'generate',
        path.join(root, 'lib', libraryName),
        '--language',
        language,
        '--no-format',
        '--out-dir',
        generated,
      ],
      { timeout: 120000 },
    );
    const members =
      language === 'swift'
        ? ['earph_ffi.swift', 'earph_ffiFFI.h', 'earph_ffiFFI.modulemap']
        : ['uniffi/earph_ffi/earph_ffi.kt'];
    for (const member of members) copy(path.join(generated, member), language + '/' + member);
  }
  copy(path.join(repo, 'docs/ffi-sdk-consumer.md'), 'README.md');
  for (const ext of ['kt', 'swift'])
    copy(path.join(repo, 'crates/earph-ffi/tests/foreign/Smoke.' + ext), 'examples/Smoke.' + ext);
  for (const [source, dest] of [
    ['check-ffi-sdk-consumers.mjs', 'check-consumers.mjs'],
    ['ffi-owner-readiness.mjs', 'ffi-owner-readiness.mjs'],
    ['prepare-jna.mjs', 'prepare-jna.mjs'],
  ]) {
    copy(path.join(repo, 'scripts', source), 'tools/' + dest);
  }
  for (const entry of metadata.files) {
    const basename = path.basename(entry.path);
    if (['source-index', 'mpl-source-archive'].includes(entry.kind)) {
      copy(path.join(values.package, entry.path), 'notices/mpl-sources/' + basename, entry.sha256);
    } else if (
      entry.kind === 'canonical-metadata' &&
      [
        'LICENSE',
        'THIRD_PARTY_NOTICES.txt',
        'SENDSPIN-SPEC-LICENSE.md',
        'dependency-lock.json',
        'Cargo.lock',
      ].includes(basename)
    ) {
      copy(path.join(values.package, entry.path), 'notices/' + basename, entry.sha256);
    }
  }
  const manifest = {
    schema_version: 1,
    version,
    target,
    qualified_library_sha256: qualified.library_sha256,
    qualification_sha256: hash(values.qualification),
    generator_sha256: hash(values.bindgen),
    cargo_lock_sha256: metadata.cargo_lock_sha256,
    files,
  };
  const manifestPath = path.join(root, 'sdk.json');
  fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + '\n', { mode: 0o644 });
  const checksumFiles = { ...files, 'sdk.json': hash(manifestPath) };
  fs.writeFileSync(
    path.join(root, 'SHA256SUMS'),
    Object.keys(checksumFiles)
      .sort()
      .map((member) => checksumFiles[member] + '  ' + member + '\n')
      .join(''),
    { mode: 0o644 },
  );
  const tmp = path.join(stage, 'archive.tar.gz');
  // List regular files explicitly so the archive omits local directory, account and timestamp metadata.
  const members = [...Object.keys(checksumFiles), 'SHA256SUMS'].sort();
  for (const member of members) {
    fs.chmodSync(path.join(root, member), 0o644);
    fs.utimesSync(path.join(root, member), 0, 0);
  }
  const ownership =
    process.platform === 'darwin'
      ? ['--uid', '0', '--gid', '0', '--uname', 'root', '--gname', 'root']
      : ['--owner=0', '--group=0', '--numeric-owner'];
  execFileSync(
    'tar',
    [
      '--format',
      'ustar',
      ...ownership,
      '-czf',
      tmp,
      '-C',
      stage,
      ...members.map((member) => name + '/' + member),
    ],
    { timeout: 120000, env: { ...process.env, COPYFILE_DISABLE: '1' } },
  );

  const archiveSha256 = hash(tmp);
  fs.linkSync(tmp, archive);
  console.log(
    JSON.stringify({
      schema_version: 1,
      archive,
      sha256: archiveSha256,
      version,
      target,
      library_sha256: qualified.library_sha256,
    }),
  );
} finally {
  fs.rmSync(stage, { recursive: true, force: true });
}
