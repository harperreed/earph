// ABOUTME: Builds the private live progress page from checked-in facts and canonical documents.
// ABOUTME: Keeps generated artifacts and source provenance under ignored target storage.
import { readFile, mkdir, copyFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { buildSnapshot } from '../dashboard/publication.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const destination = resolve(process.argv[2] ?? `${root}/target/progress-dashboard/site`);
const [spec, requirementsText, statusText] = await Promise.all([
  readFile(`${root}/docs/SPEC.md`, 'utf8'),
  readFile(`${root}/docs/requirements.json`, 'utf8'),
  readFile(`${root}/dashboard/status.json`, 'utf8'),
]);
const progress = buildSnapshot(spec, requirementsText, statusText);
await mkdir(destination, {recursive:true});
await Promise.all(['index.html','app.mjs','style.css','model.mjs'].map(file => copyFile(`${root}/dashboard/${file}`, `${destination}/${file}`)));
await writeFile(`${destination}/progress.json`, `${JSON.stringify(progress,null,2)}\n`);
console.log(`Built progress dashboard: ${progress.tasks.length} work packages; source ${progress.source_digest.slice(0,12)}`);
