import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {chromium} from '@playwright/test';

test('Chromium: keyboard identity, SSE repaint, reload persistence, icons and chat', async () => {
  const server = createServer(async (req, res) => {
    const name = new URL(req.url, 'http://localhost').pathname.slice(1) || 'example.html';
    if (!['example.html', 'index.mjs', 'model.mjs', 'styles.css'].includes(name)) { res.writeHead(404).end(); return; }
    res.setHeader('Content-Type', name.endsWith('.mjs') ? 'text/javascript' : name.endsWith('.css') ? 'text/css' : 'text/html');
    res.end(await readFile(new URL(`../${name}`, import.meta.url)));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const browser = await chromium.launch({headless: true});
  try {
    const page = await browser.newPage({viewport: {width: 1100, height: 900}}), errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    await page.waitForFunction(() => !!window.example);
    await page.getByRole('tab', {name: 'Skills', exact: true}).click();
    const skill = page.locator('.fd-skill summary'); await skill.focus();
    await page.evaluate(() => {
      example.fixture.memory.skills.unshift({id:'aaa', description:'Inserted before focused skill'});
      example.deck.update(example.fixture);
    });
    assert.match(await page.evaluate(() => document.activeElement.textContent), /inspect/);
    await page.keyboard.press('Enter'); assert.equal(await page.locator('.fd-skill').last().evaluate(node => node.open), true);
    await page.getByRole('button', {name: 'Search memory', exact: true}).click();
    await page.getByRole('searchbox', {name: 'Search memory'}).fill('inspect');
    await page.evaluate(() => example.deck.update(example.fixture));
    assert.equal(await page.getByRole('searchbox').inputValue(), 'inspect');
    assert.equal(await page.locator('.fd-skill').last().evaluate(node => node.open), true);
    const toggle = page.locator('[data-panel=slow] .fd-disclosure'); await toggle.click();
    await page.evaluate(() => example.deck.update(example.fixture)); assert.equal(await toggle.getAttribute('aria-expanded'), 'false');
    await page.reload(); await page.waitForFunction(() => !!window.example);
    assert.equal(await toggle.getAttribute('aria-expanded'), 'false');
    assert.equal(await page.getByRole('tab', {name: 'Skills', exact: true}).getAttribute('aria-selected'), 'true');
    await page.getByRole('button', {name: 'fast: healthy', exact: true}).click();
    assert.equal(await page.locator('.fd-coglet-line svg.fd-spark').count(), 2);
    assert.equal(await page.locator('.fd-coglet-line').evaluate(node => getComputedStyle(node).flexWrap), 'nowrap');
    assert.equal(await page.locator('.fd-node[data-health=healthy] circle').first().evaluate(node => getComputedStyle(node).fill), 'rgb(110, 231, 183)');
    assert.equal(await page.locator('.fd-node[data-health=error] circle').evaluate(node => getComputedStyle(node).fill), 'rgb(255, 101, 119)');
    await page.evaluate(() => {
      for(let i=0;i<105;i++) example.deck.update({messages:[{id:`chat-${i}`,role:'assistant',text:`Complete message ${i}`} ]});
    });
    assert.equal(await page.locator('.fd-message').count(), 100);
    assert.match(await page.locator('.fd-message').first().textContent(), /Complete message 5/);
    assert.equal(await page.locator('button.fd-copy').count(), await page.locator('button.fd-copy svg').count());
    assert.equal(await page.locator('.fd-latency').evaluate(node => getComputedStyle(node).position), 'static');
    assert.deepEqual(errors, []);
    if (process.env.FLIGHTDECK_SCREENSHOT) await page.screenshot({path:process.env.FLIGHTDECK_SCREENSHOT,fullPage:true});
  } finally { await browser.close(); await new Promise(resolve => server.close(resolve)); }
});
