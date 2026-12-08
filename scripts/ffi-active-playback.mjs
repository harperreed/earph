// ABOUTME: Compares real playback controls through the Rust, CLI, Unix and generated Swift clients.
// ABOUTME: Runs an identical local fixture on a private Linux software output for each client.
import './qualification-workspace.mjs';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import { readOwnerAnnouncement } from './ffi-owner-readiness.mjs';

const names = ['engine', 'rust', 'swift', 'library', 'output'];
const { values } = parseArgs({ options: Object.fromEntries(names.map(name => [name, { type: 'string' }])) });
for (const name of names) assert(path.isAbsolute(values[name] ?? ''), 'supply an absolute --' + name + ' path');
assert.equal(process.platform, 'linux');
fs.mkdirSync(values.output, { mode: 0o700 });
const bench = fs.mkdtempSync(path.join(process.env.TMPDIR, 'ep-controls-'));
const filename = name => path.join(bench, name);
const env = { ...process.env, HOME: bench, XDG_CONFIG_HOME: bench, XDG_DATA_HOME: bench, ALSA_CONFIG_PATH: filename('alsa.conf'), LD_LIBRARY_PATH: path.dirname(values.library) };
delete env.EARPH_OUTPUT;
const save = (name, value) => fs.writeFileSync(path.join(values.output, name), JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const endpoint = path.basename(bench).replaceAll('-', '_');
const fifo = filename('samples');
const source = filename('track.wav');
function execute(program, args, input) {
  return new Promise((resolve, reject) => {
    const child = execFile(program, args, { env, timeout: 8000, maxBuffer: 2 * 1024 * 1024, encoding: 'buffer' },
      (error, stdout, stderr) => {
        if (error && error.code !== 1) reject(error);
        else resolve({ status: error?.code ?? 0, stdout, stderr });
      });
    child.stdin.on('error', reject);
    child.stdin.end(input);
  });
}

// The Engine's CLI accepts newline-delimited JSON. A raw Unix client uses big-endian frames.
async function protocol(runtime, bytes) {
  const endpoint = JSON.parse(fs.readFileSync(path.join(runtime, 'endpoint.json')));
  const client = net.connect(path.join(runtime, endpoint.socket));
  client.setTimeout(8000, () => client.destroy(new Error('control reply timed out')));
  try {
    await once(client, 'connect');
    const header = Buffer.alloc(4);
    header.writeUInt32BE(bytes.length);
    client.write(Buffer.concat([header, bytes]));
    const chunks = [];
    let length = 0;
    for await (const chunk of client) {
      chunks.push(chunk);
      length += chunk.length;
      assert(length <= 1048580, 'oversized control frame');
      if (length < 4) continue;
      const frame = Buffer.concat(chunks, length);
      const expected = 4 + frame.readUInt32BE(0);
      assert(expected <= 1048580 && length <= expected, 'invalid control frame');
      if (length === expected) return frame.subarray(4);
    }
    throw new Error('owner closed a partial frame');
  } finally {
    client.destroy();
  }
}

const mkfifo = await execute('mkfifo', ['-m', '600', fifo]);
assert.equal(mkfifo.status, 0, String(mkfifo.stderr));
fs.writeFileSync(env.ALSA_CONFIG_PATH, 'pcm.null { type null }\npcm.' + endpoint + ' { type file slave.pcm null file "' + fifo + '" format raw }\n');
const media = await execute('ffmpeg', ['-nostdin', '-loglevel', 'error', '-f', 'lavfi', '-i', 'sine=frequency=500:sample_rate=48000:duration=30', '-ac', '2', '-c:a', 'pcm_s16le', source]);
assert.equal(media.status, 0, String(media.stderr));
const stream = fs.openSync(fifo, fs.constants.O_RDWR | fs.constants.O_NONBLOCK);
const block = Buffer.alloc(1920);
let receivedBytes = 0;
const pacer = setInterval(() => {
  try { receivedBytes += fs.readSync(stream, block); }
  catch (error) { if (error.code !== 'EAGAIN') throw error; }
}, 10);

function graph(precision) {
  const format = { domain: 'pcm', sample_rate_hz: 48000, channels: 'stereo', precision, max_quantum_frames: 64 };
  return { schema_version: 1, output: 'out', nodes: ['in', 'out'].map((id, index) =>
    ({ id, kind: { kind: ['input', 'output'][index] }, format })), edges: [{ from: 'in', to: 'out', from_port: 0, to_port: 0 }] };
}

async function run(kind) {
  const runtime = path.join(process.env.EARPH_TEST_SOCKET_ROOT, path.basename(bench) + '-' + kind);
  fs.mkdirSync(runtime, { mode: 0o700 });
  const log = filename(kind + '-owner.log');
  const fd = fs.openSync(log, 'wx', 0o600);
  const owner = spawn(values.engine, ['owner', '--runtime', runtime], { env, stdio: ['ignore', fd, fd] });
  fs.closeSync(fd);
  const exited = once(owner, 'exit');
  let sequence = 0;
  const encode = (payload, state, session) => Buffer.from(JSON.stringify({ schema_version: 1, request_id: 'control-' + ++sequence,
    zone_id: 'main', owner_id: state?.owner_id ?? null, session_id: session ?? state?.session_id ?? null,
    expected_revision: state?.revision ?? null, payload }));
  const state = async () => JSON.parse(await protocol(runtime, encode({ method: 'state.get' }))).receipt.result.value;
  async function waitFor(description, read, matches) {
    const deadline = Date.now() + 10000;
    do {
      assert.equal(owner.exitCode, null, 'owner exited while waiting for ' + description);
      const value = await read();
      if (matches(value)) return value;
      await sleep(10);
    } while (Date.now() < deadline);
    throw new Error('timeout waiting for ' + description + '; inspect ' + log);
  }
  async function request(command) {
    if (kind === 'api') return JSON.parse(await protocol(runtime, command));
    if (kind === 'rust') return JSON.parse((await execute(values.rust, [runtime], command)).stdout);
    if (kind === 'cli') return JSON.parse((await execute(values.engine, ['request', '--runtime', runtime], Buffer.concat([command, Buffer.from('\n')]))).stdout);
    const file = filename('swift-requests');
    fs.writeFileSync(file, 'action\t' + command.toString('hex') + '\nreadback\t' + encode({ method: 'state.get' }).toString('hex') + '\n');
    const run = await execute(values.swift, [runtime, file]);
    assert.equal(run.status, 0, String(run.stderr));
    const rows = new Map(run.stdout.toString().trim().split('\n').map(line => line.split('\t')));
    assert.equal(rows.get('cancelled_wait'), '!OPERATION_CANCELLED');
    return JSON.parse(Buffer.from(rows.get('action'), 'hex'));
  }
  const receipts = [];
  async function check(command, expected, method) {
    const first = await request(command);
    let result = first;
    if (expected !== 'accepted' && first.receipt?.status === 'accepted') {
      result = await waitFor(method, () => request(command), doc => doc.receipt?.status !== 'accepted');
    }
    const error = result.receipt?.error?.code ?? result.error?.code ?? null;
    assert.equal(error ?? result.receipt?.status, expected, method + ': ' + JSON.stringify(result));
    receipts.push({ method, status: result.receipt?.status ?? null, error });
    return result.receipt?.result?.value;
  }
  async function apply(payload, options = {}) {
    const command = encode(payload, options.query ? null : await state(), options.session);
    return check(command, options.expected ?? 'applied', payload.method);
  }
  let ready = false;
  try {
    const id = await waitFor('owner startup', () => readOwnerAnnouncement(log), Boolean);
    const initial = await state();
    assert.equal(initial.owner_id, id);
    ready = true;
    assert(initial.revision === 0 && initial.muted && initial.output === null && initial.session_id === null);
    const diagnostics = JSON.parse(await protocol(runtime, encode({ method: 'diagnostics.preview' })));
    const build = JSON.parse(diagnostics.receipt.result.value.report.bytes).running_build.record;
    assert(build.commit.value && build.source_dirty.value === false, 'use a clean owner with recorded provenance');
    const device = { device_id: 'bench', profile_id: 'fixture' };
    await apply({ method: 'output.select', output: { ...device, backend: 'alsa', route: 'system', endpoint,
      period_frames: 64, buffer_frames: 256, volume_mode: 'software', fidelity: 'compatible_conversion' } });
    await apply({ method: 'output.consent', ...device });
    await apply({ method: 'queue.append', path: source });
    const queue = await apply({ method: 'queue.get', offset: 0, limit: 4 }, { query: true });
    assert.equal(queue.entries.length, 1);
    await apply({ method: 'queue.select', id: queue.entries[0].id });
    const start = encode({ method: 'sessions.start', source: 'local_file', device_id: device.device_id,
      takeover: false, seekable: true }, await state(), 'equivalence');
    await check(start, 'accepted', 'sessions.start');
    await waitFor('muted native open', state, s => s.transport === 'buffering' && s.playback?.backend);
    const prepared = await apply({ method: 'graph.prepare', graph: graph('float64'),
      processing: { kind: 'float64', quantization: 'round_ties_away_saturate_no_dither' } });
    const graphHash = prepared.preview.graph_hash;
    await apply({ method: 'graph.commit', token: prepared.token, graph_hash: graphHash });
    const inspected = await apply({ method: 'graph.inspect' }, { query: true });
    assert.equal(inspected.active.graph_hash, graphHash);
    const draft = { name: 'Desk', source_policy: 'local_file', fidelity: 'compatible_conversion',
      output: { backend: 'alsa', route: 'system', device_id: device.device_id, manual_setup: 'Desk' },
      volume: { mode: 'software', software_cap_millidecibels: -20000, hardware_cap_millidecibels: null },
      latency: { mode: 'balanced', max_resident_bytes: 268435456, max_preparation_bytes: 268435456, max_latency_frames: null }, corrections: [] };
    const saved = await apply({ method: 'profiles.create', id: 'desk', draft, graph: { graph: graph('signed16'), processing: { kind: 'integer_bypass' } } });
    assert.deepEqual(await apply({ method: 'profiles.get', id: 'desk' }, { query: true }), saved);
    const before = receivedBytes;
    await apply({ method: 'mute.set', muted: false });
    await waitFor('playing audio', state, s => s.transport === 'playing' && receivedBytes > before);
    await check(start, 'applied', 'sessions.start replay');
    await apply({ method: 'sessions.pause' }, { session: 'retired-session', expected: 'STALE_SESSION' });
    assert.equal((await state()).transport, 'playing');
    await apply({ method: 'sessions.pause' });
    await waitFor('pause', state, s => s.transport === 'paused');
    await apply({ method: 'sessions.seek', position_frames: 96000 });
    await waitFor('seek frame', state, s => s.transport === 'paused' && s.playback.source_position_frames === 96000);
    await apply({ method: 'sessions.resume' });
    await waitFor('resume', state, s => s.transport === 'playing');
    await apply({ method: 'future.unsupported' }, { expected: 'CAPABILITY_UNSUPPORTED' });
    await apply({ method: 'sessions.stop' });
    await waitFor('stop', state, s => s.session_id === null);
    const events = await apply({ method: 'events.get', cursor: null }, { query: true });
    assert.equal(events.binding.owner_id, initial.owner_id);
    assert.equal(events.binding.session_id, null);
    assert(events.report.snapshot.cut.event_sequence > initial.event_sequence);
    return { owner_build: build, graph_sha256: graphHash, profile_sha256: saved.profile_sha256, paused_seek_frame: 96000, receipts };
  } finally {
    try {
      if (ready && owner.exitCode === null) await protocol(runtime, encode({ method: 'owner.shutdown' }, await state()));
      if (owner.exitCode === null) {
        const timeout = setTimeout(() => owner.kill('SIGKILL'), 5000);
        try { const [code] = await exited; assert.equal(code, 0); }
        finally { clearTimeout(timeout); }
      }
    } finally { if (owner.exitCode === null && owner.signalCode === null) { owner.kill('SIGKILL'); await exited; } }
  }
}

try {
  let reference;
  const clients = {};
  for (const kind of ['api', 'cli', 'rust', 'swift']) {
    const result = await run(kind);
    save(kind + '.json', result);
    if (reference) assert.deepEqual(result, reference, kind + ' differs from the raw protocol');
    else reference = result;
    clients[kind] = sha(Buffer.from(JSON.stringify(result)));
  }
  const products = Object.fromEntries(['engine', 'rust', 'swift', 'library'].map(name => [name, sha(fs.readFileSync(values[name]))]));
  save('verification.json', { clients, products, fixture_sha256: sha(fs.readFileSync(source)), control_receipts: reference.receipts.length });
  console.log('All four clients matched. Results: ' + values.output);
} finally {
  clearInterval(pacer);
  fs.closeSync(stream);
}
