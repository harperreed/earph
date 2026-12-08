// ABOUTME: Runs generated correction presets through the real offline import and export commands.
// ABOUTME: Checks source identity, filter parameters, bypass state and graph equality across round trips.
import './qualification-workspace.mjs';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

if (process.argv.length !== 3) {
  throw new Error('Usage: node scripts/qualify-correction-roundtrips.mjs PATH_TO_EARPH_CORRECTION_IMPORT');
}
const importer = resolve(process.argv[2]);
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const run = args => execFileSync(importer, args, { encoding: 'utf8', timeout: 5000 });
const seed = 82357;
let state = seed;
function pick(count) {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return Math.floor(state / 4294967296 * count);
}

function preset(format, filters, channelCount, caseNumber) {
  if (format === 'camilladsp') {
    const definitions = filters.map((f, i) =>
      `  f${i}: {type: Biquad, parameters: {type: Peaking, freq: ${f.frequency_hz}, gain: ${f.gain_db}, q: ${f.q}}}`);
    const stages = filters.map((f, i) =>
      `  - {type: Filter, channels: [${i % channelCount}], names: [f${i}], bypassed: ${f.bypassed}}`);
    return ['filters:', ...definitions, 'pipeline:', ...stages, ''].join('\n');
  }
  const header = format === 'rew' ? ['Filter Settings file', 'Equaliser: Generic'] : ['Preamp: -12 dB'];
  const lines = filters.map((f, i) =>
    `Filter ${i + 1}: ${f.bypassed ? 'OFF' : 'ON'} PK Fc ${f.frequency_hz} Hz Gain ${f.gain_db} dB Q ${f.q}`);
  return [...header, ...lines, ''].join(caseNumber % 2 ? '\r\n' : '\n');
}

const work = mkdtempSync(join(tmpdir(), 'earph-correction-roundtrips-'));
const source = join(work, 'preset'), report = join(work, 'report.json');
const corpus = createHash('sha256');
const results = {};
try {
  for (const format of ['rew', 'autoeq', 'camilladsp']) {
    const counts = { presets: 0, missing_q_refused: 0, filters: 0, bypassed: 0, mono: 0, stereo: 0 };
    for (let n = 0; n < 64; n++) {
      const channelCount = n % 2 + 1;
      const channels = channelCount === 1 ? 'mono' : 'stereo';
      const rate = [44100, 48000, 96000][n % 3];
      const filters = Array.from({ length: 1 + pick(6) }, (_, i) => ({
        frequency_hz: (200000 + pick(10000000)) / 1000,
        gain_db: -(5 + pick(115)) / 10,
        q: (50 + pick(250)) / 100,
        bypassed: i > 0 && pick(2) === 1,
      }));
      const bytes = preset(format, filters, channelCount, n);
      const args = ['--format', format, '--rate', String(rate), '--channels', channels, '--quantum', '64', source];
      corpus.update(JSON.stringify([format, rate, channels, bytes]) + '\n');
      writeFileSync(source, bytes);
      writeFileSync(report, run(args));
      const parsed = JSON.parse(run(['--validate-report', report]));
      assert.equal(parsed.source.sha256, digest(bytes));
      assert.equal(parsed.source.bytes, Buffer.byteLength(bytes));
      assert.equal(parsed.definitions.length, filters.length);
      assert.equal(parsed.pipeline.length, filters.length);
      for (const [i, f] of filters.entries()) {
        const stage = parsed.pipeline[i];
        const name = format === 'camilladsp' ? `f${i}` : String(i + 1);
        const definition = parsed.definitions.find(d => d.name === name);
        assert.deepEqual(stage.names, [name]);
        assert.deepEqual(stage.channels, format === 'camilladsp' ? [i % channelCount] : Array.from({ length: channelCount }, (_, j) => j));
        assert.equal(stage.bypassed, f.bypassed);
        assert.deepEqual(definition.filter, { kind: 'peaking', frequency_hz: f.frequency_hz, gain_db: f.gain_db, q: f.q });
      }
      writeFileSync(source, run(['--export', report]));
      const reimport = JSON.parse(run(args));
      assert.equal(parsed.semantic_sha256, reimport.semantic_sha256);
      assert.deepEqual(parsed.graph, reimport.graph);
      const firstQ = filters[0].q;
      const field = format === 'camilladsp' ? `, q: ${firstQ}}` : ` Q ${firstQ}`;
      const incomplete = bytes.replace(field, format === 'camilladsp' ? '}' : '');
      assert.notEqual(incomplete, bytes);
      corpus.update(JSON.stringify([format, rate, channels, incomplete]) + '\n');
      writeFileSync(source, incomplete);
      const refused = spawnSync(importer, args, { encoding: 'utf8', timeout: 5000 });
      assert.ifError(refused.error);
      assert.equal(refused.status, 2);
      assert.equal(refused.stdout, '');
      assert.equal(JSON.parse(refused.stderr).error.code, 'MALFORMED_FORMAT');

      counts.missing_q_refused++;
      counts.presets++;
      counts.filters += filters.length;
      counts.bypassed += filters.filter(f => f.bypassed).length;
      counts[channels]++;
    }
    results[format] = counts;
  }
  console.log(JSON.stringify({ seed, importer_sha256: digest(readFileSync(importer)), corpus_sha256: corpus.digest('hex'), results }, null, 2));
} finally {
  rmSync(work, { recursive: true, force: true });
}
