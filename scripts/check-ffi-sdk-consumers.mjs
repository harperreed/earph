// ABOUTME: Compiles the unpacked SDK's Swift and Kotlin examples and checks their real owner replies.
// ABOUTME: Runs inside the delivered archive with external compilers, a private runtime and no checkout.
import assert from 'node:assert/strict';
import { execFileSync, fork, spawn } from 'node:child_process';
import { once } from 'node:events';
import { constants } from 'node:os';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { readOwnerAnnouncement } from './ffi-owner-readiness.mjs';

const keys = ['engine', 'output', 'kotlinc', 'jna', 'swiftc'];
const worker = process.channel && process.argv[2] === '--sdk-worker';
const { values } = parseArgs({ args: process.argv.slice(worker ? 3 : 2), options: Object.fromEntries(keys.map((key) => [key, { type: 'string' }])) });
assert(values.swiftc || values.kotlinc, 'select --swiftc PATH or --kotlinc PATH --jna PATH');
assert.equal(Boolean(values.kotlinc), Boolean(values.jna), 'Kotlin requires its compiler and JNA JAR');
assert(
  values.engine && values.output && Object.values(values).every((value) => path.isAbsolute(value)),
  'supply --engine PATH, --output NEW_DIRECTORY and absolute tool paths',
);
const root = fileURLToPath(new URL('..', import.meta.url));
const sdk = JSON.parse(fs.readFileSync(path.join(root, 'sdk.json')));
const library = path.join(
  root,
  'lib',
  process.platform === 'darwin' ? 'libearph_ffi.dylib' : 'libearph_ffi.so',
);
const swift = path.join(root, 'swift');
const work = values.output;
if (!worker) {
  fs.mkdirSync(work, { mode: 0o700 });
  let interrupted, child, runtime, tmp;
  function killGroup() {
    if (!child?.pid) return;
    try { process.kill(-child.pid, 'SIGKILL'); }
    catch (error) { if (error.code !== 'ESRCH') throw error; }
  }
  for (const signal of ['SIGHUP', 'SIGINT', 'SIGTERM']) {
    process.on(signal, () => { interrupted = signal; killGroup(); });
  }
  let status;
  try {
    tmp = fs.mkdtempSync(path.join(work, 'compiler-tmp-'));
    const short = process.env.EARPH_TEST_SOCKET_ROOT || fs.realpathSync('/var/tmp');
    runtime = fs.mkdtempSync(path.join(short, 'ep-sdk-'));
    // The supervisor can receive a signal even while the worker blocks inside a compiler.
    child = fork(fileURLToPath(import.meta.url), ['--sdk-worker', ...process.argv.slice(2)], {
      detached: true, stdio: ['inherit', 'inherit', 'inherit', 'ipc'],
    });
    let startError;
    child.once('error', error => { startError = error; });
    const closed = new Promise(resolve => child.once('close', (code, signal) => resolve([code, signal])));
    child.send({ tmp, runtime });
    const [code, signal] = await closed;
    if (startError && !interrupted) throw startError;
    const reason = interrupted || signal;
    status = reason ? 128 + constants.signals[reason] : code;
  } finally {
    killGroup();
    if (runtime) fs.rmSync(runtime, { recursive: true, force: true });
    if (tmp) fs.rmSync(tmp, { recursive: true, force: true });
  }
  process.exit(status);
}
const [{ tmp, runtime }] = await once(process, 'message');
process.disconnect();
const sha = (file) => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
for (const [relative, digest] of Object.entries(sdk.files)) {
  const file = path.resolve(root, relative);
  assert(file.startsWith(root), 'SDK member outside its directory');
  assert.equal(sha(file), digest, 'SDK member changed: ' + relative);
}
const env = { ...process.env, TMPDIR: tmp, TMP: tmp, TEMP: tmp, HOME: work, XDG_DATA_HOME: work, XDG_CONFIG_HOME: work };
delete env.EARPH_OUTPUT;
delete env.ALSA_CONFIG_PATH;
const run = (file, args, extra = {}) =>
  execFileSync(file, args, { cwd: work, env, encoding: 'utf8', timeout: 120000, killSignal: 'SIGKILL', ...extra });
const consumers = {};
if (values.swiftc) {
  const program = path.join(work, 'swift-client');
  run(values.swiftc, [
    '-parse-as-library',
    '-warnings-as-errors',
    '-I',
    swift,
    '-L',
    path.dirname(library),
    '-learph_ffi',
    '-Xcc',
    '-fmodule-map-file=' + path.join(swift, 'earph_ffiFFI.modulemap'),
    path.join(swift, 'earph_ffi.swift'),
    path.join(root, 'examples/Smoke.swift'),
    '-o',
    program,
  ]);
  const loader = process.platform === 'darwin' ? 'DYLD_LIBRARY_PATH' : 'LD_LIBRARY_PATH';
  consumers.swift = (rt, commands) =>
    run(program, [rt, commands], { env: { ...env, [loader]: path.dirname(library) } });
}
if (values.kotlinc) {
  const jna = path.join(work, 'jna-native'),
    jvmTmp = path.join(tmp, 'jvm'),
    jar = path.join(work, 'client.jar');
  fs.mkdirSync(jvmTmp, { mode: 0o700 });
  const dispatcher = JSON.parse(
    run(process.execPath, [path.join(root, 'tools/prepare-jna.mjs'), values.jna, jna]),
  );
  const flags = [
    '-Djna.nounpack=true',
    '-Djna.noclasspath=true',
    '-Djna.nosys=true',
    '-Djna.boot.library.path=' + jna,
    '-Djna.tmpdir=' + jvmTmp,
    '-Djava.io.tmpdir=' + jvmTmp,
  ];
  run(values.kotlinc, [
    ...flags.map((flag) => '-J' + flag),
    '-Werror',
    '-classpath',
    values.jna,
    path.join(root, 'kotlin/uniffi/earph_ffi/earph_ffi.kt'),
    path.join(root, 'examples/Smoke.kt'),
    '-include-runtime',
    '-d',
    jar,
  ]);
  consumers.kotlin = (rt, commands) =>
    run('java', [
      ...flags,
      '-Duniffi.component.earph_ffi.libraryOverride=' + library,
      '-cp',
      [jar, values.jna].join(path.delimiter),
      'SmokeKt',
      rt,
      commands,
      path.join(jna, dispatcher.filename),
    ]);
}
const ownerLog = path.join(work, 'owner.log');
const fd = fs.openSync(ownerLog, 'wx', 0o600);
const owner = spawn(values.engine, ['owner', '--runtime', runtime], {
  cwd: work,
  env,
  stdio: ['ignore', fd, fd],
});
fs.closeSync(fd);
let launchError;
owner.once('error', error => { launchError = error; });
const exit = new Promise(resolve => owner.once('close', (code, signal) => resolve([code, signal])));
const request = (id, payload, target = {}) =>
  JSON.stringify({
    schema_version: 1,
    request_id: id,
    zone_id: 'main',
    owner_id: null,
    session_id: null,
    expected_revision: null,
    ...target,
    payload,
  });
const cli = (bytes) => run(values.engine, ['request', '--runtime', runtime], { input: bytes + '\n' }).trim();
const results = {};
let ownerId;
try {
  const deadline = Date.now() + 8000;
  while (!(ownerId = readOwnerAnnouncement(ownerLog))) {
    if (launchError) throw launchError;
    assert(owner.exitCode === null && owner.signalCode === null && Date.now() < deadline, 'owner startup failed');
    await sleep(20);
  }
  for (const [language, consume] of Object.entries(consumers)) {
    const query = request(language + '-sdk-state', { method: 'state.get' });
    const commands = path.join(work, language + '.tsv');
    fs.writeFileSync(
      commands,
      ['first', 'reconnected'].map((key) => key + '\t' + Buffer.from(query).toString('hex') + '\n').join(''),
    );
    const rows = new Map(
      consume(runtime, commands)
        .trim()
        .split('\n')
        .map((row) => row.split('\t')),
    );
    assert.equal(rows.get('binding_version'), sdk.version);
    assert.equal(rows.get('cancelled_wait'), '!OPERATION_CANCELLED');
    const expected = cli(query);
    for (const name of ['first', 'reconnected'])
      assert.equal(Buffer.from(rows.get(name), 'hex').toString(), expected);
    const state = JSON.parse(expected).receipt.result.value;
    assert.equal(state.owner_id, ownerId);
    assert(state.muted && state.session_id === null && state.output === null);
    results[language] = {
      version: sdk.version,
      matching_owner_replies: 2,
      owner_survives_handle_release: true,
      cancelled_wait: 'OPERATION_CANCELLED',
    };
  }
  const state = JSON.parse(cli(request('sdk-end-state', { method: 'state.get' }))).receipt.result.value;
  const shutdown = cli(
    request(
      'sdk-shutdown',
      { method: 'owner.shutdown' },
      { owner_id: ownerId, expected_revision: state.revision },
    ),
  );
  assert.equal(JSON.parse(shutdown).receipt.status, 'applied');
  const timer = setTimeout(() => owner.kill('SIGKILL'), 5000);
  try {
    assert.deepEqual(await exit, [0, null]);
  } finally {
    clearTimeout(timer);
  }
} finally {
  if (owner.exitCode === null && owner.signalCode === null) {
    owner.kill('SIGKILL');
    await exit;
  }
}
const summary = {
  schema_version: 1,
  status: 'pass',
  target: sdk.target,
  version: sdk.version,
  library_sha256: sha(library),
  engine_sha256: sha(values.engine),
  ...results,
  owner_exit_code: 0,
  native_output_opened: false,
};
fs.writeFileSync(path.join(work, 'summary.json'), JSON.stringify(summary, null, 2) + '\n');
console.log(JSON.stringify(summary));
