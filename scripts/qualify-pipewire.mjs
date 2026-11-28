// ABOUTME: Compares separate application tones on the private PipeWire sink before and after a rate change.
// ABOUTME: Exercises the Engine's real controls and verifies the peer survives a direct-output refusal.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
import { readOwnerAnnouncement } from './ffi-owner-readiness.mjs';

assert.equal(process.cwd(), '/bench', 'use the scripts/qualify-pipewire launcher');
assert.equal(process.env.XDG_RUNTIME_DIR, '/bench/runtime');
const usb = process.argv[2] === '--emulated-usb' ? await import('./emulated-usb.mjs') : null;
if (!usb) assert(!fs.existsSync('/dev/snd'));
const sampleRate = 48000;
const children = [];
const save = (file, data) => fs.writeFileSync(file, JSON.stringify(data, null, 2) + '\n');
const exec = (exe, args, extra = {}) => execFileSync(exe, args, { encoding: 'utf8', timeout: 6000, ...extra });

function start(name, executable, args, output) {
  const log = fs.openSync(name + '.log', 'wx');
  const stdout = output ? fs.openSync(output, 'wx') : log;
  try {
    const child = spawn(executable, args, { stdio: ['ignore', stdout, log] });
    children.push(child);
    return child;
  } finally {
    if (output) fs.closeSync(stdout);
    fs.closeSync(log);
  }
}

async function waitFor(name, read, accept) {
  const deadline = Date.now() + 10000;
  do {
    const value = read();
    if (accept(value)) return value;
    await sleep(50);
  } while (Date.now() < deadline);
  throw new Error('timed out waiting for ' + name);
}

function writeTone(name, channel, frequency) {
  const frames = 30 * sampleRate;
  const bytes = Buffer.alloc(44 + frames * 4);
  bytes.write('RIFF');
  bytes.writeUInt32LE(bytes.length - 8, 4);
  bytes.write('WAVEfmt ', 8);
  bytes.writeUInt32LE(16, 16);
  bytes.writeUInt16LE(1, 20);
  bytes.writeUInt16LE(2, 22);
  bytes.writeUInt32LE(sampleRate, 24);
  bytes.writeUInt32LE(sampleRate * 4, 28);
  bytes.writeUInt16LE(4, 32);
  bytes.writeUInt16LE(16, 34);
  bytes.write('data', 36);
  bytes.writeUInt32LE(frames * 4, 40);
  for (let i = 0; i < frames; i++) {
    const value = 12000 * Math.sin(2 * Math.PI * i * frequency / sampleRate);
    bytes.writeInt16LE(Math.round(value), 44 + 4 * i + 2 * channel);
  }
  fs.writeFileSync(name, bytes);
  return createHash('sha256').update(bytes).digest('hex');
}

// Read only the last 200 ms. Each window contains whole cycles of both tagged tones.
function readTones() {
  const frames = sampleRate / 5;
  const window = Buffer.alloc(frames * 4);
  const fd = fs.openSync('monitor.raw', 'r');
  try {
    const end = fs.fstatSync(fd).size;
    if (end < window.length) return {};
    assert.equal(fs.readSync(fd, window, 0, window.length, end - window.length), window.length);
  } finally {
    fs.closeSync(fd);
  }
  function amplitude(channel, frequency) {
    let sine = 0;
    let cosine = 0;
    for (let i = 0; i < frames; i++) {
      const value = window.readInt16LE(4 * i + 2 * channel);
      const phase = 2 * Math.PI * i * frequency / sampleRate;
      sine += value * Math.sin(phase);
      cosine += value * Math.cos(phase);
    }
    return Math.round(2 * Math.hypot(sine, cosine) / frames);
  }
  return { left440: amplitude(0, 440), right660: amplitude(1, 660), left660: amplitude(0, 660), right440: amplitude(1, 440) };
}
const peerPresent = tones => Math.abs(tones.right660 - 12000) <= 200 && tones.left660 < 3 && tones.right440 < 3;
const peerOnly = tones => peerPresent(tones) && tones.left440 < 3;
const mixed = tones => peerPresent(tones) && Math.abs(tones.left440 - 120) <= 10;

let sequence = 0;
let lastStart;
function request(payload, state, session) {
  const command = { schema_version: 1, request_id: 'pipewire-' + ++sequence, zone_id: 'main',
    owner_id: state?.owner_id ?? null, session_id: session ?? state?.session_id ?? null,
    expected_revision: state?.revision ?? null, payload };
  if (payload.method === 'sessions.start') lastStart = command;
  const reply = JSON.parse(exec('earph-engine', ['request', '--runtime', '/bench/owner'], { input: JSON.stringify(command) + '\n' }));
  assert(['accepted', 'applied'].includes(reply.receipt?.status), JSON.stringify(reply));
  return reply.receipt.result?.value;
}
const state = () => request({ method: 'state.get' });
const apply = (payload, session) => request(payload, state(), session);
function select(route, endpoint, device) {
  apply({ method: 'output.select', output: { backend: 'alsa', route, endpoint, device_id: device,
    profile_id: 'fixture', period_frames: 512, buffer_frames: 4096, volume_mode: 'software', fidelity: 'compatible_conversion' } });
  apply({ method: 'output.consent', device_id: device, profile_id: 'fixture' });
}
const begin = (device, session) => apply({ method: 'sessions.start', source: 'local_file', device_id: device, takeover: false, seekable: true }, session);

function observeGraph(name, rate) {
  const top = exec('pw-top', ['-b', '-n', '2']);
  fs.writeFileSync(name + '-top.txt', top);
  // pw-top's driver row gives the active graph rate. Client rows can retain their input rates.
  const driver = top.split('\n').filter(line => /^R\s/.test(line) && line.endsWith('bench-sink')).at(-1);
  assert.equal(Number(driver?.trim().split(/\s+/)[3]), rate);
  const graph = JSON.parse(exec('pw-dump', []));
  save(name + '-graph.json', graph);
  const nodes = graph.filter(o => o.type === 'PipeWire:Interface:Node');
  for (const nodeName of ['bench-sink', 'pw-play', 'pw-record', 'alsa_playback.earph-engine']) {
    assert(nodes.some(node => node.info.state === 'running' && node.info.props['node.name'] === nodeName), nodeName);
  }
}

let owner;
try {
  fs.mkdirSync('config/pipewire/pipewire.conf.d', { recursive: true });
  fs.writeFileSync('config/pipewire/pipewire.conf.d/fixture.conf', `
context.properties = { default.clock.rate = 48000 default.clock.allowed-rates = [ 44100 48000 ] }
context.objects = [ { factory = adapter args = {
  ${usb?.adapter ?? 'factory.name = support.null-audio-sink'} node.name = bench-sink node.description = bench-sink
  media.class = Audio/Sink audio.position = [ FL FR ]
} } ]
`);
  const fixtures = { engine: writeTone('earph.wav', 0, 440), peer: writeTone('peer.wav', 1, 660) };
  const server = start('pipewire', 'pipewire', []);
  await waitFor('private server socket', () => fs.existsSync('runtime/pipewire-0'), Boolean);
  const policy = start('wireplumber', 'wireplumber', ['--profile', 'policy']);
  await waitFor('default virtual sink', () => exec('wpctl', ['status']), s => s.includes('bench-sink') && s.includes('WirePlumber'));
  owner = start('engine', 'earph-engine', ['owner', '--runtime', '/bench/owner']);
  const ownerId = await waitFor('owner announcement', () => readOwnerAnnouncement('engine.log'), Boolean);
  assert.equal(state().owner_id, ownerId);
  const build = JSON.parse(request({ method: 'diagnostics.preview' }).report.bytes).running_build.record;
  assert(build.commit.value && build.source_dirty.value === false, 'supply an engine built from a clean checkout');
  const peer = start('peer', 'pw-play', ['--target', 'bench-sink', '/bench/peer.wav']);
  start('monitor', 'pw-record', ['--target', 'bench-sink', '--rate', '48000', '--channels', '2', '--format', 's16', '--raw', '-'], 'monitor.raw');
  const initial = await waitFor('peer tone', readTones, peerOnly);
  select('system', 'pipewire', 'bench');
  apply({ method: 'queue.append', path: '/bench/earph.wav' });
  const queue = request({ method: 'queue.get', offset: 0, limit: 2 });
  assert.equal(queue.entries.length, 1);
  apply({ method: 'queue.select', id: queue.entries[0].id });
  begin('bench', 'shared');
  await waitFor('muted shared playback', state, s => s.transport === 'buffering' && s.muted && s.playback?.backend);
  apply({ method: 'volume.set', millidecibels: -40000, ramp_frames: 0 });
  apply({ method: 'mute.set', muted: false });
  const at48000 = await waitFor('two sources at 48 kHz', readTones, mixed);
  observeGraph('48000', 48000);
  const first = state();
  save('before.json', first);
  exec('pw-metadata', ['-n', 'settings', '0', 'clock.force-rate', '44100']);
  observeGraph('44100', 44100);
  const second = await waitFor('progress after rate change', state, s => s.session_id === first.session_id &&
    s.transport === 'playing' && s.playback?.submitted_frames > first.playback.submitted_frames + sampleRate);
  const at44100 = await waitFor('two sources at 44.1 kHz', readTones, mixed);
  save('after.json', second);
  for (const observation of [first, second]) {
    assert.equal(observation.playback.backend.client_format.sample_rate_hz, sampleRate);
    assert.equal(observation.playback.backend.device_format, null);
    assert.equal(observation.playback.backend.preservation, 'unverified');
  }
  const signalPath = request({ method: 'signal_path.get' });
  assert.equal(signalPath.report.observed.backend.preservation, 'unverified');
  assert(signalPath.report.unknown_segments.includes('output_route_internals'));
  save('signal-path.json', signalPath);
  apply({ method: 'sessions.stop' });
  await waitFor('stopped output', state, s => s.transport === 'idle');
  usb?.confirmOwner(server.pid);
  select('direct_hardware', usb?.endpoint ?? 'hw:127,0', 'unavailable');
  begin('unavailable', 'direct');
  const refused = await waitFor('direct refusal', state, s => s.transport === 'failed');
  assert.equal(refused.error, 'DEVICE_UNAVAILABLE');
  assert(refused.muted);
  save('direct-refusal.json', refused);
  // Sample a complete new peer window after the owner has reported the failure.
  const afterFailureBytes = fs.statSync('monitor.raw').size;
  await waitFor('new peer samples after direct refusal', () => fs.statSync('monitor.raw').size,
    size => size >= afterFailureBytes + (sampleRate / 5) * 4);
  const afterRefusal = await waitFor('peer after refusal', readTones, peerOnly);
  assert([server, policy, peer, owner].every(p => p.exitCode === null && p.signalCode === null));
  usb?.confirmOwner(server.pid);
  const direct = usb?.refusal(lastStart);
  if (usb) {
    apply({ method: 'sessions.stop' });
    await waitFor('stopped failed session', state, s => s.transport === 'idle');
    apply({ method: 'output.consent', device_id: 'unavailable', profile_id: 'fixture' });
    direct.listener_error = usb.playAgain();
    usb.confirmOwner(server.pid);
  }
  apply({ method: 'owner.shutdown' });
  await waitFor('orderly owner exit', () => owner.exitCode, code => code === 0);
  const result = { status: 'pass', fixtures, build, initial, at48000, at44100, afterRefusal, direct, owner_exit: owner.exitCode };
  save('result.json', result);
  if (usb) console.log('BUSY_RESULT ' + JSON.stringify({ ...result,
    server_dropin: fs.readFileSync('config/pipewire/pipewire.conf.d/fixture.conf', 'utf8'),
    client_format: second.playback.backend.client_format, device_format: second.playback.backend.device_format,
    preservation: second.playback.backend.preservation, unknowns: signalPath.report.unknown_segments,
    submitted_before: first.playback.submitted_frames, submitted_after: second.playback.submitted_frames }));
  console.log('Shared playback, server rate change and direct refusal passed.');
} catch (error) {
  if (owner && owner.exitCode === null && fs.existsSync('owner/endpoint.json')) {
    try { save('failure-state.json', state()); } catch { /* The owner may already be shutting down. */ }
  }
  throw error;
} finally {
  for (const child of children.reverse()) {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
  }
}
