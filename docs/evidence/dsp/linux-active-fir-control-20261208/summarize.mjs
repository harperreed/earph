// ABOUTME: Check every captured FIR sample and derive percentiles from the 24 real UI edits.
// ABOUTME: Export public measurements, waveform identities and build facts without runtime paths.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const [work, desktop, engine] = process.argv.slice(2);
const bytes = name => fs.readFileSync(path.join(work, name));
const json = name => JSON.parse(bytes("trial/" + name + ".json"));
const sha = buffer => createHash("sha256").update(buffer).digest("hex");

const source = bytes("observer/source.wav");
const filter = bytes("observer/correction.wav");
assert.equal(source.length, 44 + 30 * 48000 * 4);
assert.equal(filter.length, 44 + 4096 * 16);
const taps = [];
for (let i = 0; i < 4096; i++) {
  const coefficients = [filter.readDoubleLE(44 + i * 16), filter.readDoubleLE(52 + i * 16)];
  if (coefficients.some(v => v !== 0)) taps.push([i, ...coefficients]);
}
assert.deepEqual(taps, [[0, 0.5, 0.5], [4095, 0.25, 0.25]]);

const {preview} = json("prepared");
assert.equal(preview.quantum_frames, 64);
assert.equal(preview.latency_frames, 256);
const samples = json("samples");
assert.equal(samples.length, 24);
assert.equal(new Set(samples.map(s => s.request_id)).size, 24);
const first = json("first-cut");
const last = json("last-cut");
for (const cut of [first, last]) {
  assert.equal(cut.state.transport, "playing");
  assert.equal(cut.state.playback.processing.graph_hash, preview.graph_hash);
  assert.equal(cut.state.graph_epoch, cut.metrics.cut.graph_epoch);
}
assert.equal(first.state.session_id,last.state.session_id);
assert.deepEqual(first.state.epochs,last.state.epochs);
assert.equal(first.state.graph_epoch,last.state.graph_epoch);
assert.equal(first.metrics.cut.device_epoch,last.metrics.cut.device_epoch);
const rows = samples.map((sample, i) => {
  assert.equal(sample.status, "applied");
  assert.equal(sample.revision, first.state.revision + i + 1);
  assert.ok(sample.fifo_bytes_after > sample.fifo_bytes_before);
  assert.ok(sample.submitted_after > sample.submitted_before);
  assert.ok(sample.state_pixels_last_negative_ns <= sample.state_pixels_ns);
  assert.ok(sample.queue_pixels_last_negative_ns <= sample.queue_pixels_ns);
  return [
    sample.revision, sample.command_ns, sample.state_ns, sample.queue_ns,
    sample.state_pixels_last_negative_ns, sample.state_pixels_ns,
    sample.queue_pixels_last_negative_ns, sample.queue_pixels_ns,
    sample.submitted_before, sample.submitted_after,
    sample.fifo_bytes_before / 4, sample.fifo_bytes_after / 4,
  ];
});
const raw = bytes("trial/capture.pcm");
const kept = json("captured-before-stop");
assert.ok(raw.length >= kept && kept >= samples.at(-1).fifo_bytes_after);
assert.equal(kept % 4, 0);
const capture = raw.subarray(0, kept);
for (let i = 0; i < kept / 4; i++) {
  for (let channel = 0; channel < 2; channel++) {
    let expected = 0;
    for (const tap of taps) {
      const at = i - preview.latency_frames - tap[0];
      if (at >= 0) expected += tap[channel+1] * source.readInt16LE(44 + at*4 + channel*2);
    }
    assert.equal(capture.readInt16LE(i*4 + channel*2), expected, `frame ${i} channel ${channel}`);
  }
}
const columns = [
  "revision","command_ns","accessible_state_ns","accessible_queue_ns",
  "last_old_state_pixels_ns","first_correct_state_pixels_ns",
  "last_old_queue_pixels_ns","first_correct_queue_pixels_ns",
  "submitted_before","submitted_after","captured_frames_before","captured_frames_after",
];
const stats = {};
for (let i = 1; i <= 7; i++) {
  const ordered = rows.map(row => row[i]).sort((a,b) => a-b);
  stats[columns[i]] = {
    p95_ns:ordered[Math.ceil(0.95*ordered.length)-1], maximum_ns:ordered.at(-1),
    at_or_over_target:ordered.filter(ns => ns >= (i === 1 ? 100000000 : 250000000)).length,
  };
}
const values = name => [first.metrics[name].value, last.metrics[name].value];
const build = json("running-build");
console.log(JSON.stringify({
  commit:build.commit.value, dirty:build.source_dirty.value, profile:build.cargo_profile_class.value,
  target:build.target.value, inputs_sha256:build.source_inputs_sha256, lock_sha256:build.dependency_lock_sha256,
  binaries_sha256:{desktop:sha(fs.readFileSync(desktop)),engine:sha(fs.readFileSync(engine))},
  source_sha256:sha(source), filter_sha256:sha(filter), capture_sha256:sha(capture),
  checked_stereo_frames:kept/4, differing_frames:0, graph_hash:preview.graph_hash,
  graph_latency_frames:preview.latency_frames, quantum_frames:preview.quantum_frames,
  epochs:first.state.epochs, graph_epoch:first.state.graph_epoch, device_epoch:first.metrics.cut.device_epoch,
  submitted_frames:[first.state.playback.submitted_frames,last.state.playback.submitted_frames],
  elapsed_between_metric_cuts_ns:last.metrics.cut.monotonic_ns-first.metrics.cut.monotonic_ns,
  counters:{underruns:values("underruns"),deadline_misses:values("deadline_misses")},
  stats, columns, samples:rows,
}, null, 2));
