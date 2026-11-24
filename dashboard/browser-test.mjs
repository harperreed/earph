// ABOUTME: Verifies the real published dashboard on desktop and mobile Chromium.
// ABOUTME: Can publish a truthful verification result and prove the live socket delivers it.
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { checkLayout } from './layout-check.mjs';
import { homedir } from 'node:os';

const { chromium } = await import(pathToFileURL(resolve('target/progress-browser/node_modules/playwright/index.mjs')));
const browser = await chromium.launch({executablePath:process.env.PROGRESS_CHROMIUM ?? resolve(homedir(),'.cache/ms-playwright/chromium-1255/chrome-linux64/chrome'),headless:true});
const facts = JSON.parse(await readFile('dashboard/status.json','utf8'));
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
    const file = 'dashboard/status.json';
    const current = JSON.parse(await readFile(file,'utf8'));
    current.updated_at = new Date().toISOString();
    const title = 'Live dashboard checks passed';
    current.activity = [{title,detail:'Published desktop and mobile views, filters, and milestone evidence pass real Chromium checks. The live connection is open.'},...current.activity.filter(item => item.title !== title)].slice(0,5);
    await writeFile(file,`${JSON.stringify(current,null,2)}\n`);
    const publication = spawnSync('scripts/publish-progress',['--data-only'],{encoding:'utf8'});
    assert.equal(publication.status,0,publication.stderr);
    await project.locator(`#updated[data-timestamp="${current.updated_at}"]`).waitFor();
    await phone.locator(`#updated[data-timestamp="${current.updated_at}"]`).waitFor();
    assert.equal(await project.locator('#activity-list h3').first().textContent(),title);
    assert.equal(navigations,0,'Live data updates must preserve the open page');
    log.push('PASS real shared-store update reached both open pages over WebSocket without reload');
    log.push(publication.stdout.trim());
  }
  assert.deepEqual(errors,[],'No browser console or uncaught script errors');
  log.push('PASS no browser console errors');
} finally {
  await browser.close();
  await writeFile('target/progress-dashboard/browser/check.log',`${log.join('\n')}\n${errors.length ? errors.join('\n') : ''}`);
}
console.log(log.join('\n'));
