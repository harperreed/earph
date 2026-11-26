// ABOUTME: Validate and summarize the captured renderer steps and disjoint allocator sections.
// ABOUTME: Check the final native bytes against the previously verified two-entry DFF capture.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const [root] = process.argv.slice(2);
if (process.argv.length !== 3) throw new Error('Usage: node summarize.mjs DSD_WORKER_OUTPUT_ROOT');
const children = readdirSync(root, {withFileTypes:true}).filter(d => d.isDirectory());
assert.equal(children.length, 1, 'expected a single private run');
const dir = join(root, children[0].name);
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const stdout = readFileSync(join(dir, 'stdout.log'));
const carrier = readFileSync(join(dir, 'capture.dop'));
const prior = JSON.parse(readFileSync(new URL('../dsd-packet-return-20261126/verification.json', import.meta.url)));
const baseline = prior.compatible_two_entry_joins.find(row => row.source === 'dff' && row.rate_hz === 2822400);
assert.equal(carrier.length, baseline.frames * 6);
// B inverts every source bit. Reverse that transformation on the transmitted payload
// only, then compare all frames and both continuous marker channels to the previous run.
const oldContent = Buffer.from(carrier);
for (let frame = baseline.frames / 2; frame < baseline.frames; frame++) {
  for (const payload of [0, 1, 3, 4]) oldContent[frame * 6 + payload] ^= 0xff;
}
assert.equal(hash(oldContent), baseline.sha256);
const inputHashes = ['a.dff','b.dff'].map(name => hash(readFileSync(join(dir, name))));
assert.notEqual(inputHashes[0], inputHashes[1]);
const storage = stdout.toString().match(/DSD_JOIN_STORAGE capacity=(\d+) warmed_renderer_reads=(\d+)/);
assert.ok(storage);
assert.equal(Number(storage[1]), 256);
assert.equal(Number(storage[2]), 0);
// Earlier switch fixtures recorded the same seven counters before they named the mode.
const modes = [...stdout.toString().matchAll(/\bDSD_PROBE_MODE (\S+)$/gm)];
assert.ok(modes.length <= 1, 'multiple allocation probe modes');
const mode = modes[0]?.[1] ?? 'switch';
assert.ok(['switch', '--output-lifetime'].includes(mode));
const lifetime = mode === '--output-lifetime';
const fields = lifetime ? ['reserveOutput', 'prepareFaultReporter', 'openAlsaDop', 'initialObservation', 'memoryAdmission', 'nativeWrite', 'nativeStop', 'dropOutput', 'dropPacker'] : ['lookup', 'createOpening', 'pollOpening', 'dropOpening', 'appendSpan', 'replaceTrack', 'acceptEntry'];
const rows = [...stdout.toString().matchAll(/DSD_JOIN (\d+) ([a-z-]+) (\d+) (\d+) (\d+) (\d+) (\d+\/\d+\/\d+(?: \d+\/\d+\/\d+)*)$/gm)];
const classes = {};
const sections = Object.fromEntries(fields.map(f => [f, {calls:0, allocations:0, frees:0}]));
const transitions = [];
let last = 0;
let allocations = 0;
let frees = 0;
for (const [index, match] of rows.entries()) {
  const [, step, kind, start, end, alloc, free, encoded] = match;
  assert.equal(Number(step), index);
  assert.equal(Number(start), last);
  assert.ok(Number(end) >= last);
  last = Number(end);
  const stats = classes[kind] ??= {steps:0, frames:0, allocations:0, frees:0};
  stats.steps++;
  stats.frames += last - Number(start);
  stats.allocations += Number(alloc);
  stats.frees += Number(free);
  allocations += Number(alloc);
  frees += Number(free);
  let subtotalAlloc = 0, subtotalFree = 0;
  const operations = {};
  const columns = encoded.split(' ');
  assert.equal(columns.length, fields.length, 'wrong probe section count');
  for (const [i, column] of columns.entries()) {
    const [calls, a, f] = column.split('/').map(Number);
    const section = sections[fields[i]];
    section.calls += calls; section.allocations += a; section.frees += f;
    subtotalAlloc += a; subtotalFree += f;
    if (a || f || (calls && (lifetime || i >= 4))) operations[fields[i]] = {calls,allocations:a,frees:f};
  }
  assert.ok(subtotalAlloc <= Number(alloc) && subtotalFree <= Number(free), 'section totals exceed step');
  if ((lifetime ? ['first-a','terminal'] : ['reserve','ready','switch','first-b']).includes(kind)) {
    transitions.push({kind, step:index, before:Number(start), after:last, allocations:Number(alloc), frees:Number(free), operations});
  }
}
assert.equal(last, 4102);
for (const kind of ['reserve','switch','first-a','first-b','terminal']) assert.equal(classes[kind].steps,1);
assert.equal(classes.switch.frames,0);
if (lifetime) {
  for (const name of ['reserveOutput','prepareFaultReporter','openAlsaDop','initialObservation','memoryAdmission','nativeStop','dropOutput','dropPacker']) {
    assert.equal(sections[name].calls, 1, name);
  }
  assert.ok(sections.nativeWrite.calls > 1);
} else {
  assert.equal(sections.appendSpan.calls,1);
  assert.equal(sections.replaceTrack.calls,1);
  assert.equal(sections.acceptEntry.calls,1);
}
console.log(JSON.stringify({steps:rows.length,frames:last,span_capacity:Number(storage[1]),warmed_renderer_reads:Number(storage[2]),allocations,frees,classes,sections,transitions,
  source_sha256:inputHashes, original_content_sha256:hash(oldContent), stdout_sha256: hash(stdout),capture_sha256:hash(carrier)},null,2));
