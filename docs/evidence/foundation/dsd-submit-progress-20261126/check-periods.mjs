// ABOUTME: Checks the warmed native DSD submission intervals from the real carrier owner fixture.
// ABOUTME: Keeps decoder buffer reclamation and the first native submission outside the assertion.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const [log] = process.argv.slice(2);
if (process.argv.length !== 3) {
  throw new Error('Usage: node check-periods.mjs OWNER_STDOUT_LOG');
}
const text = readFileSync(log, 'utf8');
const pattern = /DSD_OWNER_PERIOD \("(first|short|steady)", (\d+), (\d+), (\d+), (\d+), (\d+)\) (\d+)/g;
let first = 0;
let steady = 0;
let short = 0;
let allocations = 0;
let frees = 0;
for (const [, kind, frames, , , alloc, free, count] of text.matchAll(pattern)) {
  const periods = Number(count);
  assert.ok(periods > 0);
  if (kind === 'first') {
    assert.equal(Number(frames), 31);
    first += periods;
    continue;
  }
  if (kind === 'steady') {
    assert.equal(Number(frames), 31);
    steady += periods;
  } else {
    assert.equal(Number(frames), 7);
    short += periods;
  }
  allocations += Number(alloc) * periods;
  frees += Number(free) * periods;
}
assert.deepEqual({first, steady, short}, {first: 1, steady: 31, short: 1});
console.log(JSON.stringify({ warmed_periods: steady + short, allocations, frees }));
assert.deepEqual([allocations, frees], [0, 0], 'warmed native DSD submission and progress');
