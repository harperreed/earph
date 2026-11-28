// ABOUTME: Checks that the private PipeWire server owns the guest ALSA playback substream.
// ABOUTME: Verifies the direct Start refusal through the same retained request used by the player.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';

assert.deepEqual(fs.readdirSync('/sys/class/net'), ['lo']);
assert.equal(fs.readFileSync('/sys/bus/usb/devices/1-1/serial', 'utf8').trim(), 'EARPH-TEST-A');
assert.equal(fs.readFileSync('/sys/bus/usb/devices/1-1/idVendor', 'utf8').trim(), '46f4');
assert(fs.statSync('/dev/snd/pcmC0D0p').isCharacterDevice());

export const adapter = 'factory.name = api.alsa.pcm.sink api.alsa.path = "hw:0,0" api.alsa.period-size = 1024 api.alsa.period-num = 4';
export const endpoint = 'hw:0,0';

export function confirmOwner(serverPid) {
  const status = fs.readFileSync('/proc/asound/card0/pcm0p/sub0/status', 'utf8');
  assert.match(status, /state:\s*RUNNING/);
  const thread = Number(status.match(/owner_pid\s*:\s*(\d+)/)?.[1]);
  assert.ok(thread > 0);
  const owner = fs.readFileSync('/proc/' + thread + '/status','utf8').match(/^Tgid:\s*(\d+)/m);
  assert.equal(Number(owner?.[1]), serverPid);
}

export function refusal(wire) {
  const args = ['request', '--runtime', '/bench/owner'];
  const reply = spawnSync('earph-engine', args, { input: JSON.stringify(wire), encoding: 'utf8', timeout: 6000 });
  assert.equal(reply.status, 1);
  const receipt = JSON.parse(reply.stdout).receipt;
  assert.equal(receipt.request_id, wire.request_id);
  assert.equal(receipt.status, 'failed');
  const fault = fs.readFileSync('engine.log', 'utf8').split('\n').filter(line => line.startsWith('{"backend_fault":'))
    .map(line => JSON.parse(line).backend_fault).find(error => error.native_errno === 16);
  assert.equal(fault?.code, 'DEVICE_UNAVAILABLE');
  assert.equal(fault.message, receipt.error.message);
  assert.equal(receipt.error.message, 'This audio output is busy. Use the shared output or choose another device.');
  const status = execFileSync('earph', ['--runtime','/bench/owner','status'], { encoding: 'utf8', timeout: 6000 })
    .split('\n').filter(line => /^(output|state|error)\s/.test(line));
  assert(status.some(line => line.includes('DEVICE_UNAVAILABLE')));
  return { status, native_error: fault.native_errno, start_error: receipt.error };
}

export function playAgain() {
  const attempt = spawnSync('earph', ['--runtime', '/bench/owner', 'play', '/bench/earph.wav', '--replace-queue'],
    { encoding: 'utf8', timeout: 10000 });
  assert.equal(attempt.status, 1);
  const reason = attempt.stderr.split('\n').find(line => line.includes('This audio output is busy.'));
  assert(reason?.includes('Use the shared output or choose another device.'));
  return reason.trim();
}
