// ABOUTME: Check Rust allocations in source-packet refills for the retained DSD owner fixture.
// ABOUTME: Include its existing frame geometry and native submission assertions.
import '../dsd-submit-progress-20261126/check-periods.mjs';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const output = readFileSync(process.argv[2], 'utf8');
const intervals = /DSD_OWNER_PERIOD \("(steady|short)", (\d+), (\d+), (\d+), (\d+), (\d+)\) (\d+)/g;
let refills = 0;
let allocations = 0;
let frees = 0;
for (const [, , , alloc, free, , , count] of output.matchAll(intervals)) {
  refills += Number(count);
  allocations += Number(alloc) * Number(count);
  frees += Number(free) * Number(count);
}
assert.equal(refills, 32);
console.log(JSON.stringify({ refills, allocations, frees }));
assert.deepEqual([allocations, frees], [0, 0], 'warmed decoded DSD refills');
