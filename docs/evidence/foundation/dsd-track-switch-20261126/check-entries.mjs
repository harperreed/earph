// ABOUTME: Check the DSD owner's measured heap traffic while retaining two queue entry identities.
// ABOUTME: Keep reader mailbox construction and destruction visible in the full trace.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const [summary] = process.argv.slice(2);
if (process.argv.length !== 3) throw new Error('Usage: node check-entries.mjs SUMMARY_JSON');
const {sections, classes} = JSON.parse(readFileSync(summary, 'utf8'));
assert.ok(sections.lookup.calls > 0 && sections.pollOpening.calls > 0);
assert.equal(sections.appendSpan.calls, 1);
assert.equal(sections.acceptEntry.calls, 1);
const costs = Object.fromEntries(['lookup', 'pollOpening', 'dropOpening', 'appendSpan', 'acceptEntry']
  .map(name => [name, [sections[name].allocations, sections[name].frees]]));
console.log(JSON.stringify(costs));
assert.deepEqual(Object.values(costs), Array.from({length:5}, () => [0,0]),
  'the owner should share immutable entry storage through the live switch');
assert.deepEqual([classes['first-b'].allocations, classes['first-b'].frees], [0,0]);
