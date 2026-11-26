// ABOUTME: Validate renderer heap traffic from a live reservation through the successor's first write.
// ABOUTME: Keep source preparation, first native open and terminal cleanup visible in their own phases.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

const [path] = process.argv.slice(2);
if (process.argv.length !== 3) throw new Error('Usage: node check-transition.mjs SUMMARY_JSON');
const summary = JSON.parse(readFileSync(path, 'utf8'));
assert.equal(summary.frames, 4102);
for (const phase of ['reserve','switch','first-b']) assert.equal(summary.classes[phase].steps, 1);
const measured = Object.entries(summary.classes).filter(([kind]) => !['first-a','terminal'].includes(kind));
const counts = measured.reduce((sum,[,row]) => [sum[0]+row.allocations,sum[1]+row.frees], [0,0]);
console.log(JSON.stringify({allocations:counts[0], frees:counts[1]}));
assert.deepEqual(counts, [0,0], 'renderer used the allocator between its first write and terminal cleanup');
