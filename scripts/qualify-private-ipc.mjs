// ABOUTME: Verifies ordinary cross-user IPC refusal and redacted export with an offline Linux owner.
// ABOUTME: Runs two unprivileged users in a disposable container holding only the supplied engine and its libraries.
import './qualification-workspace.mjs';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';

const [binary] = process.argv.slice(2);
if (!binary || process.argv.length !== 3 || process.platform !== 'linux') {
  throw new Error('Usage on Linux: node scripts/qualify-private-ipc.mjs ENGINE_BINARY');
}
function run(exe, args, input) {
  const result = spawnSync(exe, args, {
    input,
    encoding: 'utf8',
    timeout: 30000,
    maxBuffer: 2 ** 21,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, result.stderr || result.stdout.slice(0, 1200));
  return result.stdout;
}
const engine = realpathSync(binary);
const scratch = mkdtempSync(join(tmpdir(), 'earph-private-ipc-'));
const root = join(scratch, 'root');
const name = 'earph-private-ipc-' + randomUUID();
const runtime = '/tmp/earph-owner';
const folder = '/tmp/exports/reviewed';
const marker = 'synthetic-private-library-7b1648';
const secret = 'synthetic-secret-939c4a';
const path = '/tmp/' + marker + '/' + secret + '.wav';
const hash = (data) => createHash('sha256').update(data).digest('hex');
let image, container;
let cancelled = false;
for (const signal of ['SIGHUP', 'SIGINT', 'SIGTERM']) {
  process.on(signal, () => { cancelled = true; });
}
const exec = (user, args, input) =>
  run('docker', ['exec', '-i', '--user', user, container, ...args], input);
const owner = '1000:1000';
const other = '1001:1001';
const request = ['/earph-engine', 'request', '--runtime', runtime];
const envelope = (payload, state) =>
  JSON.stringify({
    schema_version: 1,
    request_id: randomUUID(),
    zone_id: 'main',
    owner_id: state?.owner_id ?? null,
    session_id: state?.session_id ?? null,
    expected_revision: state?.revision ?? null,
    payload,
  });
function query(payload) {
  const r = JSON.parse(exec(owner, request, envelope(payload))).receipt;
  assert.equal(r.status, 'applied', JSON.stringify(r));
  return r.result.value;
}
try {
  mkdirSync(join(root, 'tmp'), { recursive: true });
  chmodSync(join(root, 'tmp'), 0o1777);
  copyFileSync(engine, join(root, 'earph-engine'));
  copyFileSync('/usr/bin/busybox', join(root, 'busybox'));
  for (const exe of [engine, '/usr/bin/busybox']) {
    if (run('file', ['-L', exe]).includes('statically linked')) continue;
    const libs = run('ldd', [exe]);
    assert(!libs.includes('not found'), libs);
    for (const match of libs.matchAll(/(?:=>\s+|^\s*)(\/[^\s]+)\s+\(/gm)) {
      const target = join(root, match[1]);
      mkdirSync(dirname(target), { recursive: true });
      copyFileSync(match[1], target);
    }
  }
  run('tar', ['-C', root, '--owner=0', '--group=0', '-cf', join(scratch, 'root.tar'), '.']);
  image = run('docker', ['import', join(scratch, 'root.tar'), name]).trim();
  container = run('docker', [
    'create',
    '--network',
    'none',
    '--cap-drop',
    'ALL',
    '--security-opt',
    'no-new-privileges',
    '--user',
    owner,
    '--pids-limit',
    '32',
    image,
    '/earph-engine',
    'owner',
    '--runtime',
    runtime,
  ]).trim();
  run('docker', ['start', container]);
  for (let i = 0; i < 80; i++) {
    if (
      spawnSync('docker', [
        'exec',
        '--user',
        owner,
        container,
        '/busybox',
        'test',
        '-f',
        runtime + '/endpoint.json',
      ]).status === 0
    )
      break;
    await wait(50);
    assert(!cancelled, 'qualification interrupted');
  }
  const state = () => query({ method: 'state.get' });
  exec(owner, ['/busybox', 'mkdir', '-m', '700', '/tmp/exports']);
  const before = state();
  const append = envelope({ method: 'queue.append', path }, before);
  assert.equal(JSON.parse(exec(owner, request, append)).receipt.status, 'applied');
  const entries = () => query({ method: 'queue.get', offset: 0, limit: 64 }).entries;
  assert.equal(entries()[0].path, path);
  const preview = query({ method: 'diagnostics.preview' }).report;
  const exportRequest = envelope(
    { method: 'diagnostics.export', directory: folder, expected_sha256: preview.sha256 },
    state(),
  );
  let receipt;
  for (let i = 0; i < 50; i++) {
    receipt = JSON.parse(exec(owner, request, exportRequest)).receipt;
    if (receipt.status !== 'accepted') break;
    await wait(50);
    assert(!cancelled, 'qualification interrupted');
  }
  assert.equal(receipt.status, 'applied', JSON.stringify(receipt));
  const report = exec(owner, ['/busybox', 'cat', folder + '/diagnostics.json']);
  const manifest = exec(owner, ['/busybox', 'cat', folder + '/manifest.json']);
  assert.equal(report, preview.bytes);
  assert.equal(hash(report), preview.sha256);
  assert.ok(![marker, secret, path].some((value) => (manifest + report).includes(value)));
  const socket = JSON.parse(exec(owner, ['/busybox', 'cat', runtime + '/endpoint.json'])).socket;
  const socketPath = runtime + '/' + socket;
  const mode = (file) => exec(owner, ['/busybox', 'stat', '-c', '%a:%u', file]).trim();
  assert.equal(mode(runtime), '700:1000');
  assert.equal(mode(socketPath), '600:1000');
  exec(owner, ['/busybox', 'test', '-w', socketPath]);
  const alternate = spawnSync('docker', [
    'exec',
    '--user',
    other,
    container,
    '/busybox',
    'test',
    '-w',
    socketPath,
  ]);
  if (alternate.error) throw alternate.error;
  assert.equal(alternate.status, 1, alternate.stderr.toString());
  const attempted = envelope({ method: 'queue.remove', id: entries()[0].id }, state());
  const denied = spawnSync('docker', ['exec', '-i', '--user', other, container, ...request], {
    input: attempted,
    encoding: 'utf8',
    timeout: 5000,
  });
  if (denied.error) throw denied.error;
  assert.equal(denied.status, 3, denied.stdout);
  assert.equal(JSON.parse(denied.stderr).error.code, 'AUTH_DENIED');
  assert.equal(denied.stdout.trim(), '');
  assert.equal(entries()[0].path, path);
  assert.equal(JSON.parse(exec(owner, request, attempted)).receipt.status, 'applied');
  assert.equal(entries().length, 0);
  console.log(
    JSON.stringify(
      {
        engine_sha256: hash(readFileSync(engine)),
        build: JSON.parse(report).running_build,
        network: 'none',
        owner_uid: 1000,
        other_uid: 1001,
        other_client_exit: denied.status,
        other_client_error: JSON.parse(denied.stderr).error.code,
        runtime_mode: mode(runtime),
        socket_mode: mode(socketPath),
        other_uid_has_socket_write_access: false,
        same_command_applied_as_owner: true,
        queue_preserved_after_refusal: true,
        export_matches_preview: true,
        fixture_markers_in_export: 0,
        report_sha256: hash(report),
        manifest_sha256: hash(manifest),
      },
      null,
      2,
    ),
  );
} finally {
  try {
    if (container) run('docker', ['rm', '-f', container]);
    if (image) run('docker', ['image', 'rm', name]);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}
