// ABOUTME: Exercises AC-08 through the real Linux engine and a private ALSA file-to-null route.
// ABOUTME: Prints source and capture hashes for generated WAV, FLAC and AIFF fixtures.
import './qualification-workspace.mjs';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  accessSync,
  constants,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  writeFileSync,
} from 'node:fs';
import { basename, join, resolve } from 'node:path';
import { setTimeout as pause } from 'node:timers/promises';

const [enginePath] = process.argv.slice(2);
if (!enginePath || process.argv.length !== 3 || process.platform !== 'linux') {
  throw new Error('Usage on Linux: node scripts/qualify-local-queue.mjs PATH_TO_EARPH_ENGINE');
}
const engine = resolve(enginePath);
accessSync(engine, constants.X_OK);
const hash = (bytes) => createHash('sha256').update(bytes).digest('hex');
const root = mkdtempSync(join(process.env.TMPDIR, 'earph-ac08-'));
const runtime = mkdtempSync(join(process.env.EARPH_TEST_SOCKET_ROOT, 'q-'));
const folder = join(root, 'album');
mkdirSync(folder);
const capture = join(root, 'capture.pcm');
const alsa = join(root, 'alsa.conf');
writeFileSync(
  alsa,
  `pcm.null { type null }\npcm.capture { type file slave.pcm null file "${capture}" format raw }\n`,
);
const inputs = [join(root, 'first.wav'), join(folder, 'a.flac'), join(folder, 'z.aiff')];
const expectedPcm = inputs.map((path, n) => {
  const samples = Buffer.alloc(4 * (2048 + n * 128));
  for (let i = 0; i < samples.length / 2; i++) samples.writeInt16LE((i * (n + 5)) % 30721, i * 2);
  const result = spawnSync(
    'ffmpeg',
    [
      '-hide_banner',
      '-loglevel',
      'error',
      '-f',
      's16le',
      '-ar',
      '48000',
      '-ac',
      '2',
      '-i',
      'pipe:0',
      '-bitexact',
      path,
    ],
    { input: samples, timeout: 8000, killSignal: 'SIGKILL' },
  );
  assert.equal(result.status, 0, String(result.stderr || result.error));
  return samples;
});
const hashes = () => inputs.map((path) => ({ name: basename(path), sha256: hash(readFileSync(path)) }));
const before = hashes();
const env = {
  ...process.env,
  ALSA_CONFIG_PATH: alsa,
  HOME: root,
  XDG_CONFIG_HOME: root,
  XDG_DATA_HOME: root,
};
const owner = spawn(engine, ['owner', '--runtime', runtime], { env, stdio: 'ignore' });
let launchError;
owner.once('error', error => { launchError = error; });
const closed = new Promise(resolve => owner.once('close', resolve));
let sequence = 0;
function request(payload, state) {
  const envelope = {
    schema_version: 1,
    request_id: `ac08-${++sequence}`,
    zone_id: 'main',
    owner_id: state?.owner_id,
    expected_revision: state?.revision,
    session_id: payload.method === 'sessions.start' ? `queue-run-${sequence}` : state?.session_id,
    payload,
  };
  const out = spawnSync(engine, ['request', '--runtime', runtime], {
    env,
    input: JSON.stringify(envelope) + '\n',
    encoding: 'utf8',
    timeout: 2500,
  });
  if (!out.stdout) throw new Error(out.stderr || String(out.error || 'No engine reply'));
  return JSON.parse(out.stdout).receipt;
}
const state = () => request({ method: 'state.get' }).result.value;
const queue = () => request({ method: 'queue.get', offset: 0, limit: 64 }).result.value.entries;
function change(payload, expected = 'applied') {
  const reply = request(payload, state());
  assert.equal(reply.status, expected, JSON.stringify(reply));
  return reply;
}
async function waitFor(read, label) {
  const deadline = Date.now() + 12000;
  do {
    const value = read();
    if (value) return value;
    if (launchError) throw new Error('Engine could not start: ' + launchError.message);
    if (owner.exitCode !== null || owner.signalCode !== null) throw new Error('Engine exited before ' + label);
    await pause(10);
  } while (Date.now() < deadline);
  throw new Error('Timed out waiting for ' + label);
}
try {
  await waitFor(() => existsSync(join(runtime, 'endpoint.json')), 'owner startup');
  const preview = request({ method: 'diagnostics.preview' }).result.value;
  const build = JSON.parse(preview.report.bytes).running_build.record;
  change({ method: 'queue.append', path: inputs[0] });
  change({ method: 'queue.append_directory', path: folder });
  assert.deepEqual(
    queue().map((item) => item.path),
    inputs,
  );
  change({ method: 'queue.reorder', id: queue()[2].id, new_index: 1 });
  const order = [inputs[0], inputs[2], inputs[1]];
  assert.deepEqual(
    queue().map((item) => item.path),
    order,
  );
  const large = join(root, 'oversize');
  mkdirSync(large);
  for (let i = 0; i < 257; i++) writeFileSync(join(large, i + '.wav'), '');
  const limit = change({ method: 'queue.append_directory', path: large }, 'rejected');
  assert.equal(limit.error.code, 'RESOURCE_BUDGET_EXCEEDED');
  assert.deepEqual(
    queue().map((item) => item.path),
    order,
  );
  const output = { device_id: 'capture', profile_id: 'generated' };
  change({
    method: 'output.select',
    output: {
      ...output,
      backend: 'alsa',
      route: 'system',
      endpoint: 'capture',
      period_frames: 64,
      buffer_frames: 256,
      volume_mode: 'fixed',
      fidelity: 'strict_preservation',
    },
  });
  change({ method: 'volume.set', millidecibels: 0, ramp_frames: 0 });
  change({ method: 'output.consent', ...output });
  change({ method: 'volume.arm_fixed', ...output });
  const start = (takeover = false) =>
    change(
      {
        method: 'sessions.start',
        source: 'local_file',
        device_id: output.device_id,
        takeover,
        seekable: true,
      },
      'accepted',
    );
  start();
  await waitFor(() => state().transport === 'buffering', 'muted preparation');
  change({ method: 'mute.set', muted: false });
  await waitFor(() => state().transport === 'idle', 'queue completion');
  const actual = readFileSync(capture);
  const reference = Buffer.concat([expectedPcm[0], expectedPcm[2], expectedPcm[1]]);
  assert.equal(
    hash(actual),
    hash(reference),
    'Captured PCM must match all three decoded files in the requested order',
  );
  async function inspectRefusedItem(path, code, takeover = false) {
    change({ method: 'queue.append', path });
    const entry = queue().find((item) => item.path === path);
    change({ method: 'queue.select', id: entry.id });
    start(takeover);
    await waitFor(() => state().transport === 'failed', 'refused queue item');
    const failure = queue().find((item) => item.id === entry.id).status;
    assert.deepEqual(failure, { state: 'failed', code });
    return failure;
  }
  const missing = await inspectRefusedItem(join(root, 'absent.wav'), 'ASSET_INVALID');
  const oversized = join(root, 'oversized.wav');
  const wave = readFileSync(inputs[0]);
  const chunk = Buffer.alloc(8 + 1024 * 1024);
  chunk.write('JUNK');
  chunk.writeUInt32LE(chunk.length - 8, 4);
  const tagged = Buffer.concat([wave.subarray(0, 12), chunk, wave.subarray(12)]);
  tagged.writeUInt32LE(tagged.length - 8, 4);
  writeFileSync(oversized, tagged);
  change({ method: 'output.consent', ...output });
  change({ method: 'volume.arm_fixed', ...output });
  const metadata = await inspectRefusedItem(oversized, 'RESOURCE_BUDGET_EXCEEDED', true);
  assert.deepEqual(hashes(), before);
  change({ method: 'owner.shutdown' });
  const shutdownTimer = setTimeout(() => owner.kill('SIGKILL'), 5000);
  try {
    assert.equal(await closed, 0, 'Owner must shut down cleanly');
  } finally {
    clearTimeout(shutdownTimer);
  }
  console.log(
    JSON.stringify(
      {
        engine_sha256: hash(readFileSync(engine)),
        build,
        source_before: before,
        source_after: hashes(),
        queue_order: order.map((path) => basename(path)),
        directory_limit: limit.error.code,
        missing_entry: missing,
        oversized_metadata_entry: metadata,
        expected_pcm_sha256: hash(reference),
        capture_sha256: hash(actual),
        captured_bytes: actual.length,
      },
      null,
      2,
    ),
  );
} finally {
  if (owner.exitCode === null && owner.signalCode === null) owner.kill('SIGKILL');
  await closed;
}
