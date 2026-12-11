// ABOUTME: Verifies the real published dashboard on desktop and mobile Chromium.
// ABOUTME: Can publish a truthful verification result and prove the live socket delivers it.
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { publishProgress } from './publish.mjs';
import { buildSnapshot } from './publication.mjs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { checkLayout } from './layout-check.mjs';
import { homedir } from 'node:os';

const { chromium } = await import(pathToFileURL(resolve('target/progress-browser/node_modules/playwright/index.mjs')));
const browser = await chromium.launch({
  executablePath:process.env.PROGRESS_CHROMIUM ?? resolve(homedir(),'.cache/ms-playwright/chromium-1255/chrome-linux64/chrome'),
  headless:true,
  // Chromium puts its singleton socket in TMPDIR. Playwright creates the profile in the run workspace.
  env:process.env.EARPH_TEST_SOCKET_ROOT ? {...process.env,TMPDIR:process.env.EARPH_TEST_SOCKET_ROOT} : undefined,
});
const [spec, requirements, statusText] = await Promise.all([
  readFile('docs/SPEC.md', 'utf8'), readFile('docs/requirements.json', 'utf8'), readFile('dashboard/status.json', 'utf8'),
]);
const facts = JSON.parse(statusText);
const baseline = buildSnapshot(spec, requirements, statusText);
const expectedCounts = {all:18,active:0,done:0,planned:18-Object.keys(facts.task_states).length,blocked:0};
for (const state of Object.values(facts.task_states)) expectedCounts[state]++;
const viewer = 'https://artifacts.folk-fujita.ts.net/a/earph-progress/view';
const errors = [];
const log = [];
await mkdir('target/progress-dashboard/browser', {recursive:true});
try {
  const desktop = await browser.newPage({viewport:{width:1440,height:1100}});
  desktop.on('pageerror', error => errors.push(error.message));
  desktop.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  let socketCount = 0;
  desktop.on('websocket', () => socketCount++);
  const response = await desktop.goto(viewer);
  assert.equal(response.status(),200,'Published dashboard must exist');
  const project = desktop.frameLocator('#artifact-content');
  await checkLayout(desktop, project, facts);
  await project.locator('#connection').filter({hasText:'Live connection'}).waitFor();
  await project.locator('.package').nth(17).waitFor();
  assert.ok(socketCount > 0, 'The page must open its real live WebSocket');
  for (const filter of ['active','done','planned','blocked','all']) {
    await project.locator(`[data-filter="${filter}"]`).click();
    assert.equal(await project.locator('.package').count(),expectedCounts[filter],`Filter ${filter}`);
  }
  assert.equal(await project.locator('.gate.done').count(),Object.values(facts.milestone_states).filter(gate => gate.state === 'done').length,'Milestone claims match recorded evidence');
  await project.locator('.gate details summary').first().click();
  assert.match(await project.locator('.gate details[open]').innerText(),/Reproducible offline render/);
  await desktop.screenshot({path:'target/progress-dashboard/browser/desktop.png',fullPage:true});
  log.push('PASS 320px, 390px, 768px and 1440px layouts, 18 packages, all five filters, milestone evidence, live connection');

  const mobile = await browser.newPage({viewport:{width:390,height:844},isMobile:true,hasTouch:true});
  mobile.on('pageerror', error => errors.push(error.message));
  mobile.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  await mobile.goto(viewer);
  const phone = mobile.frameLocator('#artifact-content');
  await phone.locator('.package').nth(17).waitFor();
  assert.equal(await phone.locator('html').evaluate(root => root.scrollWidth <= root.clientWidth),true,'Mobile must not overflow');
  await phone.locator('[data-filter="active"]').click();
  assert.equal(await phone.locator('.package').count(),expectedCounts.active);
  await mobile.screenshot({path:'target/progress-dashboard/browser/mobile.png',fullPage:true});
  log.push('PASS mobile 390px layout, filter, and no horizontal overflow');

  if (process.argv.includes('--publish-verification')) {
    let navigations = 0;
    desktop.on('framenavigated', frame => { if (frame === desktop.mainFrame() || frame.name() === 'artifact-host-view') navigations++; });
    mobile.on('framenavigated', frame => { if (frame === mobile.mainFrame() || frame.name() === 'artifact-host-view') navigations++; });
    for (const view of [project, phone]) {
      assert.equal(await view.locator('#updated').getAttribute('data-timestamp'), baseline.updated_at, 'Visible verification timestamp changed');
      assert.ok((await view.locator('#provenance').textContent()).endsWith(baseline.source_digest.slice(0,12)), 'Visible snapshot source changed');
    }
    assert.deepEqual(errors, [], 'Browser errors prevent recording verification');
    const verificationAt = new Date().toISOString();
    const publication = await publishProgress({verification:{at:verificationAt, baseline}});
    for (const view of [project, phone]) {
      await view.locator(`#updated[data-timestamp="${verificationAt}"]`).waitFor();
      assert.deepEqual(await view.locator('#activity-list h3').allTextContents(), baseline.activity.map(entry => entry.title));
      assert.deepEqual(await view.locator('#activity-list p').allTextContents(), baseline.activity.map(entry => entry.detail));
    }
    assert.equal(navigations,0,'Live data updates must preserve the open page');
    log.push('PASS real shared-store update reached both open pages over WebSocket without reload');
    log.push(JSON.stringify(publication));
  }
  assert.deepEqual(errors,[],'No browser console or uncaught script errors');
  log.push('PASS no browser console errors');
} finally {
  await browser.close();
  await writeFile('target/progress-dashboard/browser/check.log',`${log.join('\n')}\n${errors.length ? errors.join('\n') : ''}`);
}
console.log(log.join('\n'));
