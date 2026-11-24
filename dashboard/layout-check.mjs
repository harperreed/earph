// ABOUTME: Checks the project overview against real progress data in Chromium.
// ABOUTME: Exercises roadmap navigation and evidence disclosure at common viewport sizes.
import assert from 'node:assert/strict';

export async function checkLayout(page, view, facts) {
  await view.locator('#headline').filter({hasText:facts.headline}).waitFor();
  assert.equal(await view.getByRole('heading', {level:1, name:'Project overview'}).count(),1,
    'The page must open with a project overview');
  for (const width of [320, 390, 768, 1440]) {
    await page.setViewportSize({width, height:900});
    const connection = await view.locator('#connection').boundingBox();
    assert.ok(connection && connection.x + connection.width <= width - 48,
      'Connection label leaves room for the host menu at ' + width);
    const roadmap = view.getByRole('navigation').getByRole('link', {name:'Roadmap'});
    assert.ok(await roadmap.isVisible(), 'Roadmap navigation must stay available at ' + width);
    await roadmap.click();
    const bounds = await view.locator('#milestone-title').boundingBox();
    assert.ok(bounds && bounds.y >= 0 && bounds.y < 180, 'Roadmap link reaches its heading');
    assert.ok(await view.locator('html').evaluate(root => root.scrollWidth <= root.clientWidth),
      'Page fits the viewport at ' + width);
    assert.equal(await view.locator('#gates').getByRole('heading', {level:3}).count(), 5);
    const archive = view.locator('#evidence-archive');
    assert.ok(!(await view.locator('#verified h3').first().isVisible()));
    await archive.locator('summary').click();
    assert.ok(await view.locator('#verified h3').first().isVisible());
    await archive.locator('summary').click();
  }
}
