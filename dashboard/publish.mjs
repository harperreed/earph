// ABOUTME: Publishes the authorized private Earph dashboard and pushes its live snapshot.
// ABOUTME: Checks identity, ownership, visibility, and fresh remote state for every update.
import { readFile, mkdir, writeFile, rename, rm, stat } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { randomUUID } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { buildSnapshot, verifyMetadata, withBrowserVerification } from './publication.mjs';
import { snapshot } from './model.mjs';

const root = fileURLToPath(new URL('../',import.meta.url));
const host = 'https://artifacts.folk-fujita.ts.net';
const slug = 'earph-progress';
const base = `${host}/api/v1/artifacts/${slug}`;
function run(command,arguments_) {
  const result = spawnSync(command,arguments_,{cwd:root,encoding:'utf8'});
  if (result.status !== 0) throw new Error(`${command} failed: ${result.stderr || result.error || 'unknown error'}`);
}

export async function publishProgress({dataOnly = false, verification}) {
  if (verification) dataOnly = true;
  const operation = `${new Date().toISOString().replaceAll(':','-')}-${randomUUID().slice(0,8)}`;
  const receipts = `${root}/target/progress-dashboard/receipts/${operation}`;
  await mkdir(receipts,{recursive:true,mode:0o700});
  async function request(label,url,options = {}, allowMissing = false) {
    const response = await fetch(url,{...options,signal:AbortSignal.timeout(30_000)});
    const body = await response.text();
    await writeFile(`${receipts}/${label}.json`,JSON.stringify({status:response.status,body:JSON.parse(body)},null,2),{mode:0o600});
    if (allowMissing && response.status === 404) return null;
    if (!response.ok) throw new Error(`${label} failed (${response.status}). Inspect the retained operation receipt before retrying.`);
    return JSON.parse(body);
  }
  try {
    const identity = await request('identity',`${host}/api/v1/whoami`);
    if (typeof identity.login !== 'string' || !identity.login) throw new Error('Host did not identify the configured machine.');
    const previous = await request('before',base,{},true);
    if (previous) verifyMetadata(previous,identity,slug);
    else if (dataOnly) throw new Error('Artifact does not exist. Publish the page before updating its live data.');
    let metadata = previous;
    let progress;
    // Stage a full publication once so its archive and live row contain the same snapshot.
    const site = dataOnly ? `${root}/target/progress-dashboard/site` : `${receipts}/site`;
    if (!verification) {
      run(process.execPath, ['scripts/build-progress.mjs', site]);
      progress = snapshot(JSON.parse(await readFile(`${site}/progress.json`, 'utf8')));
    }
    if (!dataOnly) {
      const archive = `${receipts}/site.tar.gz`;
      run('tar',['-czf',archive,'-C',site,'.']);
      const publication = await request('publish',`${base}?title=Earph%20Progress&visibility=private&kind=page`,{
        method:'PUT',headers:{'Content-Type':'application/gzip'},body:await readFile(archive),
      });
      metadata = await request('after-publish',base);
      verifyMetadata(metadata,identity,slug);
      if (metadata.version !== publication.version) throw new Error('Fresh artifact version differs from the publication receipt.');
    }
    const inspected = await request('data-before',`${base}/data/progress/current?inspect=signed`);
    if (typeof inspected.present !== 'boolean' || ![inspected.revision, inspected.retry_window, inspected.store_id].every(v => typeof v === 'string' && v.length)) {
      throw new Error('The host did not supply a protected progress revision.');
    }
    const statusFile = `${root}/dashboard/status.json`;
    const readSources = () => Promise.all([
      readFile(`${root}/docs/SPEC.md`, 'utf8'),
      readFile(`${root}/docs/requirements.json`, 'utf8'),
      readFile(statusFile, 'utf8'),
    ]);
    let verifiedText;
    if (verification) {
      const [spec, requirements, statusText] = await readSources();
      if (!inspected.present || !isDeepStrictEqual(inspected.value, verification.baseline)
          || !isDeepStrictEqual(buildSnapshot(spec, requirements, statusText), verification.baseline)) {
        throw new Error('Shared progress differs from the local facts. Reconcile the edits before recording verification.');
      }
      verifiedText = JSON.stringify(withBrowserVerification(JSON.parse(statusText), verification.at), null, 2) + '\n';
      progress = buildSnapshot(spec, requirements, verifiedText);
      await writeFile(`${receipts}/verified-status.json`, verifiedText, {mode:0o600});
    }
    const query = new URLSearchParams({
      expected_revision:inspected.revision, observed_store_id:inspected.store_id,
      retry_window:inspected.retry_window, request_id:randomUUID(),
    });
    const target = `${base}/data-commits/progress/current?${query}`;
    const payload = JSON.stringify(progress);
    await writeFile(`${receipts}/data-request.json`, JSON.stringify({target, payload}), {mode:0o600});
    await request('data-write', target, {
      method:'PUT',headers:{'Content-Type':'application/json'},body:payload,
    });
    const rows = await request('data-read',`${base}/data/progress`);
    if (!isDeepStrictEqual(rows.items?.find(row => row.key === 'current')?.value,progress)) throw new Error('Fresh shared-store read does not match the published progress.');
    const after = await request('after',base);
    verifyMetadata(after,identity,slug);
    if (after.version !== metadata.version) throw new Error('Artifact changed during the data update. Inspect receipts before retrying.');
    if (verifiedText) {
      const staged = `${statusFile}.${operation}.tmp`;
      await writeFile(staged, verifiedText, {flag:'wx', mode:(await stat(statusFile)).mode & 0o777});
      try {
        if (!isDeepStrictEqual(buildSnapshot(...await readSources()), verification.baseline)) {
          throw new Error('Browser verification reached the host. Local facts changed during publication and need reconciliation.');
        }
        await rename(staged, statusFile);
      } finally {
        await rm(staged, {force:true});
      }
      run(process.execPath,['scripts/build-progress.mjs']);
      const rebuilt = snapshot(JSON.parse(await readFile(`${site}/progress.json`, 'utf8')));
      if (!isDeepStrictEqual(rebuilt, progress)) {
        throw new Error('Browser verification reached the host. Reconcile the changed local sources before another publication.');
      }
    }
    const summary = {operation,slug,version:after.version,url:`${host}/p/${slug}/`,data_verified:true,source_digest:progress.source_digest};
    await writeFile(`${receipts}/summary.json`,`${JSON.stringify(summary,null,2)}\n`,{mode:0o600});
    await writeFile(`${root}/target/progress-dashboard/latest-receipt.json`,`${JSON.stringify(summary,null,2)}\n`,{mode:0o600});
    return summary;
  } catch (error) {
    throw new Error(`Progress publication stopped: ${error.message}\nOperation: ${operation}. Receipts are retained under target/progress-dashboard/receipts.`, {cause:error});
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  if (args.some(arg => arg !== '--data-only') || args.length > 1) throw new Error('Usage: scripts/publish-progress [--data-only]');
  try {
    console.log(JSON.stringify(await publishProgress({dataOnly:args.includes('--data-only')})));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
