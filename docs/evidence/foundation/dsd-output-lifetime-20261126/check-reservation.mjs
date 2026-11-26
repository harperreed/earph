// ABOUTME: Compare live DSD steps before and after formatting the output reservation digest.
// ABOUTME: Require equal payloads, no renderer heap traffic in writes, and fewer allocations during reservation.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

const paths = process.argv.slice(2);
assert.equal(paths.length, 2, 'usage: node check-reservation.mjs BASELINE_SUMMARY CANDIDATE_SUMMARY');
const [before, after] = paths.map(path => JSON.parse(readFileSync(path)));
assert.equal(after.capture_sha256, before.capture_sha256);
assert.deepEqual(after.source_sha256, before.source_sha256);
for (const sample of [before, after]) {
  assert.equal(sample.frames, 4102);
  assert.equal(sample.warmed_renderer_reads, 0);
  assert.equal(sample.sections.reserveOutput.calls, 1);
  assert.ok(sample.sections.nativeWrite.calls > 1);
  assert.equal(sample.sections.nativeWrite.allocations, 0);
  assert.equal(sample.sections.nativeWrite.frees, 0);
}
assert.ok(after.sections.reserveOutput.allocations < before.sections.reserveOutput.allocations,
  'output reservation did not reduce allocations');
assert.ok(after.sections.reserveOutput.frees < before.sections.reserveOutput.frees,
  'output reservation did not reduce frees');
console.log(JSON.stringify({reserved_before:before.sections.reserveOutput, reserved_after:after.sections.reserveOutput,
  carrier_frames:after.frames, sha256:after.capture_sha256}));
