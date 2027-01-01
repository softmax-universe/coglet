// Real markup, World, corner bear and preview; only session API/Worker are fixtures.
// NODE_PATH=/tmp/customize/node_modules node surfaces/browser-runtime/dev/customize.test.mjs [SCREENSHOTS]
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const root = new URL("../", import.meta.url), models = mkdtempSync(`${tmpdir()}/bears-`);
execFileSync(process.execPath, [fileURLToPath(new URL("bear-models.mjs", import.meta.url)), models]);
let solid = false; // Without the models the page shows the compact bears, the fallback.
let saved = { avatar: "classic", colors: "original", outfit: null, explicit: false, revision: 0 }, refuse = false;
const ALLOWED_PUT_KEYS = new Set(["if_revision", "avatar", "colors", "outfit"]);
const server = createServer(async (req, res) => {
  if (req.url === "/v1/connect/appearance") {
    if (req.method === "PUT") {
      if (refuse) return res.writeHead(503).end();
      let body = ""; for await (const part of req) body += part;
      const change = JSON.parse(body);
      for (const key of Object.keys(change)) {
        if (!ALLOWED_PUT_KEYS.has(key)) return res.writeHead(422, { "content-type": "application/json" }).end(JSON.stringify({ error: `unknown field ${key}` }));
      }
      if (change.if_revision !== undefined && change.if_revision !== saved.revision) {
        return res.writeHead(409, { "content-type": "application/json" }).end(JSON.stringify(saved));
      }
      saved = {
        avatar: change.avatar ?? saved.avatar,
        colors: change.colors ?? saved.colors,
        outfit: change.outfit !== undefined ? change.outfit : saved.outfit,
        explicit: true,
        revision: saved.revision + 1,
      };
    }
    return res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(saved));
  }
  let text, type = "text/javascript";
  const model = /\/babybear\/models\/([\w-]+\.js)$/.exec(req.url);
  if (model) {
    text = solid ? await readFile(`${models}/${model[1]}`) : undefined;
    return res.writeHead(text ? 200 : 404, { "content-type": type }).end(text);
  }
  // Cogora serves the page at each tab's address.
  if (["/", "/avatar", "/customize", "/settings", "/diary", "/activity", "/log"].includes(req.url.split("?")[0])) {
    type = "text/html";
    text = (await readFile(new URL("pages/playground.html", root), "utf8")).replace('src="LOGO"', 'src="data:,"');
  } else if (req.url === "/runtime/js/playground.js") {
    text = `import './babybear.js';
      import { customize } from './customize.js';
      import { follow, wear } from './babybear/looks.js';
      import { watch, watchAppearance } from './coglet-runtime.js';
      import { World } from './playground/world.js';
      const bear = document.querySelector('coglet-babybear');
      globalThis.bear = bear;
      bear.setAttribute('always', ''); bear.hidden = false;
      globalThis.world = new World({ head: () => ({ left:0, right:0, top:0, bottom:0 }), feel() {} });
      world.home = true; world.load({ place: 'den' }); world.guest(true, true);
      globalThis.initialWear = wear(bear);
      // The owner tabs, which playground.js gets from their own modules before this.
      if (sessionStorage.owner) for (const name of ['settings', 'diary', 'log']) {
        document.getElementById('cogent-tabs').append(Object.assign(document.createElement('button'),
          { id: 'tab-' + name, type: 'button', role: 'tab', textContent: name }));
      }
      const looks = customize({ bear, meet: async () => true });
      follow(bear, { watch, watchAppearance }, choice => looks.syncRemote(choice));
      looks.route();`;
  } else if (req.url === "/runtime/js/softmax-app.js") text = 'export const watchSoftmaxApp=()=>{};';
  else if (req.url === "/runtime/js/babybear/expressions.js") {
    text = `export default ${await readFile(new URL("../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", root), "utf8")};`;
  } else if (req.url.startsWith("/runtime/js/") && !req.url.includes("..")) {
    text = await readFile(new URL(`web/${req.url.slice("/runtime/".length)}`, root)).catch(() => undefined);
  }
  if (!text) return res.writeHead(404).end();
  res.writeHead(200, { "content-type": type }).end(text);
});
server.listen(0, "127.0.0.1"); await once(server, "listening");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
const url = `http://127.0.0.1:${server.address().port}`;
const avatars = ['biscuit','mochi','purl','pebble','pop','nimbus','bramble','cocoa','fig','luna'];
const schemes = ['original','tuxedo','panda','cocoa','blossom','mint','midnight','sunshine'];
try {
  for (const width of [1280, 390]) {
    saved = { avatar: "classic", colors: "original", outfit: null, explicit: false, revision: 0 };
    const page = await browser.newPage({ viewport: { width, height: 900 }, reducedMotion: "reduce" });
    const errors = []; page.on("pageerror", e => errors.push(e.message));
    await page.addInitScript(() => {
      localStorage.setItem('babybear-appearance-v1', JSON.stringify({ bear: 10, scheme: 'midnight' }));
      window.Worker = class { postMessage() {} terminate() {} };
    });
    await page.goto(url);
    await page.waitForFunction(() => globalThis.world); await page.evaluate(() => initialWear);
    assert.deepEqual(await page.evaluate(() => world.act(['place star on player'])), []);
    const placement = await page.evaluate(() => structuredClone(world.state.placements));
    assert.ok(placement.star);
    const corner = () => page.locator('coglet-babybear').locator('canvas').first().evaluate(c => c.toDataURL());
    const firstCorner = await corner();
    await page.getByRole('tab', { name: 'Talk', exact: true }).focus();
    await page.keyboard.press('ArrowRight');
    await page.waitForFunction(() => document.querySelector('#look-avatar [aria-checked=true]'));
    await page.waitForTimeout(100); // real ResizeObserver delivers the hidden world
    assert.deepEqual(await page.evaluate(() => world.state.placements), placement);
    assert.equal(await page.locator('#tag').isVisible(), false);
    assert.equal(await page.locator('#look-save').isDisabled(), true);
    assert.equal(await page.locator('#look-undo').isDisabled(), true);
    assert.equal(await page.getByRole('radiogroup', { name: 'Bear', exact: true }).getByRole('radio').count(), 10);
    assert.equal(await page.getByRole('radiogroup', { name: 'Colors', exact: true }).getByRole('radio').count(), 8);
    const canvas = page.locator('#look-preview');
    const pixels = () => canvas.evaluate(c => c.toDataURL());
    const first = await pixels();
    const renders = new Set();
    for (const id of avatars) {
      await page.locator(`#look-avatar [data-value="${id}"]`).click();
      for (const scheme of schemes) {
        await page.locator(`#look-colors [data-value="${scheme}"]`).click();
        renders.add(await pixels());
        assert.equal(await page.locator('#look-avatar [aria-checked=true]').getAttribute('data-value'), id);
      }
    }
    assert.ok(renders.size > 60, `${renders.size} distinct renders`);
    await page.locator('#look-undo').click();
    assert.equal(await pixels(), first);
    await page.locator('#look-avatar [data-value="mochi"]').focus();
    await page.keyboard.press('ArrowRight');
    assert.equal(await page.locator('#look-avatar [aria-checked=true]').getAttribute('data-value'), 'purl');
    await page.locator('#look-colors [data-value="original"]').focus();
    await page.keyboard.press('End');
    assert.equal(await page.locator('#look-colors [aria-checked=true]').getAttribute('data-value'), 'sunshine');
    refuse = true; await page.locator('#look-save').click();
    await page.getByText('Not saved. Your changes are still here; try Save again.').waitFor();
    assert.equal(await page.locator('#look-avatar [aria-checked=true]').getAttribute('data-value'), 'purl');
    refuse = false; await page.locator('#look-save').click();
    await page.getByText('Saved. Your Cogent keeps these looks.').waitFor();
    assert.deepEqual(saved, { avatar: 'purl', colors: 'sunshine', outfit: null, explicit: true, revision: 1 });
    // The corner bear is smaller in Customize: compare it at its Talk size.
    await page.getByRole('tab', { name: 'Talk', exact: true }).click(); await page.waitForTimeout(600);
    assert.notEqual(await corner(), firstCorner, 'saved bear AND scheme reach the real corner');
    const savedCorner = await corner();
    await page.reload(); await page.waitForFunction(() => globalThis.world); await page.evaluate(() => initialWear);
    assert.equal(await corner(), savedCorner, 'account beats per-origin storage on reload');
    await page.getByRole('tab', { name: 'Customize', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('#look-avatar [aria-checked=true]'));
    assert.equal(await page.locator('#look-colors [aria-checked=true]').getAttribute('data-value'), 'sunshine');
    await page.evaluate(async () => {
      const { Stage } = await import('/runtime/js/babybear/stage.js');
      const { draw } = await import('/runtime/js/babybear/draw.js');
      const { poseOf } = await import('/runtime/js/babybear/pose.js');
      const { appearance } = await import('/runtime/js/babybear/selection.js');
      const context = document.createElement('canvas').getContext('2d'), stops = [];
      const radial = context.createRadialGradient.bind(context);
      context.createRadialGradient = (...args) => {
        const gradient = radial(...args), add = gradient.addColorStop.bind(gradient);
        gradient.addColorStop = (at, color) => { stops.push(color); add(at, color); }; return gradient;
      };
      draw(context, { ...poseOf({}, .5, .5), paw: 1, appearance: appearance({ bear: 2, scheme: 'tuxedo' }) });
      if (stops.includes('rgba(248,185,198,1)') || stops.includes('rgba(207,154,102,1)')) throw Error('ear or paw retained old fur');
      if (!stops.includes('rgba(41,41,45,1)')) throw Error('Tuxedo fur absent');
      const original = Stage.prototype.draw;
      window.draws = 0;
      // Count only the preview. The corner also uses Stage during fallback,
      // and Talk deliberately keeps that independent face drawing.
      Stage.prototype.draw = function(...args) {
        if (this.canvas.id === 'look-preview') window.draws++;
        return original.apply(this, args);
      };
      const stage = new Stage(document.createElement('canvas'));
      stage.show('hello'); stage.draw(stage.since + 4); if (stage.name !== 'idle') throw Error('one-shot did not finish');
      for (const name of ['idle', 'thinking', 'speaking']) {
        stage.show(name); stage.draw(stage.since + 40); if (stage.name !== name) throw Error('loop expired');
      }
    });
    await page.getByRole('button', { name: 'Wave', exact: true }).click();
    const still = await pixels(); await page.waitForTimeout(150);
    assert.equal(await pixels(), still, 'Reduce Motion stays still');
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.evaluate(() => { bear.dispatchEvent(new CustomEvent('cogent-turn', { detail: { yours: false } })); });
    const moving = await pixels(); await page.waitForTimeout(150);
    assert.notEqual(await pixels(), moving, 'preview moves beside another active face');
    const tile = await page.locator('#look-avatar canvas').first().evaluate(c => c.toDataURL());
    await page.waitForTimeout(100);
    assert.equal(await page.locator('#look-avatar canvas').first().evaluate(c => c.toDataURL()), tile, 'tiles do not animate');
    await page.evaluate(() => { Object.defineProperty(document, 'hidden', { configurable: true, value: true }); document.dispatchEvent(new Event('visibilitychange')); });
    const hiddenDraws = await page.evaluate(() => window.draws); await page.waitForTimeout(100);
    assert.equal(await page.evaluate(() => window.draws), hiddenDraws, 'hidden document stops drawing');
    await page.evaluate(() => { delete document.hidden; document.dispatchEvent(new Event('visibilitychange')); });
    await page.getByRole('button', { name: 'Resting', exact: true }).click();
    await page.emulateMedia({ reducedMotion: 'reduce' });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await page.evaluate(() => scrollTo(0, 0));
    assert.equal(await page.evaluate(() => ['look-undo', 'look-save'].every(id => {
      const button = document.getElementById(id), r = button.getBoundingClientRect();
      return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) === button;
    })), true, 'the corner bear leaves Undo and Save free');
    assert.equal(await page.evaluate(() => [...document.querySelectorAll('#customize button, #cogent-tabs button')]
      .every(b => b.getBoundingClientRect().height >= 44)), true, '44 px targets');
    const layout = await page.evaluate(() => {
      const box = s => document.querySelector(s).getBoundingClientRect(), row = document.querySelector('#look-behaviors');
      return { stage: box('.look-stage'), fields: box('.look-fields'), scrolls: row.scrollWidth > row.clientWidth,
        rows: new Set([...row.children].map(b => b.offsetTop)).size,
        columns: new Set([...document.querySelectorAll('#look-avatar button')].map(b => b.offsetLeft)).size,
        clipped: [...document.querySelectorAll('#look-avatar button')].filter(b => b.scrollWidth > b.clientWidth).map(b => b.textContent) };
    });
    assert.equal(layout.columns, width === 390 ? 4 : 5); assert.deepEqual(layout.clipped, []);
    const swatches = await page.locator('#look-colors button').evaluateAll(buttons => buttons.map(b => {
      const r = b.getBoundingClientRect(); return { x: r.x, y: r.y, right: r.right, bottom: r.bottom, width: r.width, height: r.height };
    }));
    for (const [i, a] of swatches.entries()) {
      assert.ok(a.width >= 44 && a.height >= 44 && a.x >= 4 && a.right <= width - 4);
      for (const b of swatches.slice(i + 1)) assert.ok(a.right + 8 <= b.x || b.right + 8 <= a.x || a.bottom + 8 <= b.y || b.bottom + 8 <= a.y, 'selection rings never overlap');
    }
    assert.equal(await page.locator('#look-colors [data-value=original]').evaluate(b => getComputedStyle(b, '::after').content), '"O"');
    assert.equal(await page.locator('.look-later').count(), 1);
    assert.equal(await page.locator('.look-later button, .look-later a').count(), 0);
    assert.equal(await page.locator('.look-actions').evaluate(e => getComputedStyle(e).backgroundColor),
      'rgb(10, 10, 10)', 'persistent actions have an opaque ground');
    assert.ok(await page.locator('#look-colors button').first().evaluate(e =>
      getComputedStyle(e).boxShadow.includes('rgb(10, 10, 10)')), 'swatch inset uses the ground token');
    if (width === 390) {
      // Put real controls behind the fixed bar, not just at their initial geometry.
      await page.evaluate(() => {
        const tile = document.querySelector('#look-avatar button');
        const bar = document.querySelector('.look-actions').getBoundingClientRect();
        scrollBy(0, tile.getBoundingClientRect().top - bar.top - 12);
      });
      assert.ok(await page.locator('#look-avatar button').first().evaluate(e => {
        const tile = e.getBoundingClientRect(), bar = document.querySelector('.look-actions').getBoundingClientRect();
        return tile.top < bar.bottom && tile.bottom > bar.top;
      }), 'controls scroll underneath the fixed actions');
      assert.equal(await page.locator('.look-actions').evaluate(e => getComputedStyle(e).backgroundColor), 'rgb(10, 10, 10)');
      if (process.argv[2]) await page.screenshot({ path: `${process.argv[2]}/customize-390-scrolled.png` });
      const bar = await page.locator('.look-actions').evaluate(e => ({ position: getComputedStyle(e).position, bottom: e.getBoundingClientRect().bottom }));
      assert.equal(bar.position, 'fixed'); assert.equal(bar.bottom, 900);
      const disabled = await page.locator('#look-save').evaluate(e => getComputedStyle(e).backgroundColor);
      await page.locator('#look-avatar [data-value=mochi]').click();
      assert.notEqual(await page.locator('#look-save').evaluate(e => getComputedStyle(e).backgroundColor), disabled);
      await page.locator('#look-undo').click();
      await page.evaluate(() => scrollTo(0, 0));
      assert.ok(layout.stage.bottom <= layout.fields.top, 'the stage comes first');
      assert.deepEqual([layout.rows, layout.scrolls], [1, true], 'behaviors are one row that scrolls');
    } else {
      assert.ok(layout.stage.right <= layout.fields.left, 'two columns');
      await page.setViewportSize({ width, height: 700 }); await page.evaluate(() => scrollTo(0, 250));
      const top = await page.locator('.look-stage').evaluate(e => Math.round(e.getBoundingClientRect().top));
      assert.ok(top >= 0, `the stage stays on screen while the page scrolls (${top})`);
      await page.setViewportSize({ width, height: 900 }); await page.evaluate(() => scrollTo(0, 0));
    }
    if (process.argv[2]) await page.screenshot({ path: `${process.argv[2]}/customize-${width}.png`, fullPage: true });
    await page.getByRole('tab', { name: 'Talk', exact: true }).click();
    const talkDraws = await page.evaluate(async () => {
      assertHidden();
      function assertHidden() { if (!document.querySelector('#customize').hidden) throw Error('Talk not settled'); }
      const before = window.draws;
      // Cross two animation opportunities, not an arbitrary wall-clock delay.
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      assertHidden(); return { before, after: window.draws };
    });
    assert.ok(talkDraws.before > 0, 'the counter observed the real preview');
    assert.equal(talkDraws.after, talkDraws.before, 'Talk stops preview drawing');
    await page.evaluate(() => world.act(['place star on player']));
    const kept = await page.evaluate(() => structuredClone(world.state.placements));
    await page.getByRole('tab', { name: 'Customize', exact: true }).click(); await page.waitForTimeout(100);
    assert.deepEqual(await page.evaluate(() => world.state.placements), kept);
    await page.getByRole('tab', { name: 'Customize', exact: true }).focus(); await page.keyboard.press('ArrowLeft');
    await page.waitForTimeout(100);
    assert.deepEqual(await page.evaluate(() => world.state.placements), kept);
    assert.deepEqual(errors, []); await page.close();
  }
  // Every tab is a page with its own address, which Back, Forward and a reload keep.
  const routes = await browser.newPage();
  await routes.addInitScript(() => { window.Worker = class { postMessage() {} terminate() {} }; });
  const at = async (path, tab, title) => {
    await routes.waitForFunction(([path, tab]) => location.pathname + location.search === path &&
      document.getElementById(tab)?.getAttribute('aria-selected') === 'true', [path, tab]);
    assert.equal(await routes.title(), title);
  };
  const home = 'Adopt a Cogent | Softmax', length = () => routes.evaluate(() => history.length);
  const open = async path => { await routes.goto(url + path); await routes.waitForFunction(() => globalThis.world); };
  await open('/?new=1');
  await at('/?new=1', 'tab-talk', home);
  await routes.evaluate(() => { sessionStorage.owner = '1'; });
  await routes.reload(); await routes.waitForFunction(() => globalThis.world);
  const pages = [['tab-customize', '/avatar', 'Avatar | Softmax'], ['tab-settings', '/settings', 'Settings | Softmax'],
    ['tab-diary', '/diary', 'Diary | Softmax'], ['tab-log', '/activity', 'Activity | Softmax']];
  for (const [tab, path, title] of pages) { await routes.locator(`#${tab}`).click(); await at(path, tab, title); }
  const entries = await length();
  await routes.locator('#tab-log').click();
  assert.equal(await length(), entries, 'the same page adds no history');
  await routes.locator('#tab-talk').click(); await at('/?new=1', 'tab-talk', home);
  await routes.goBack(); await at('/activity', 'tab-log', 'Activity | Softmax');
  await routes.goBack(); await at('/diary', 'tab-diary', 'Diary | Softmax');
  await routes.goForward(); await at('/activity', 'tab-log', 'Activity | Softmax');
  assert.equal(await length(), entries + 1, 'Back and Forward add no history');
  await routes.locator('#tab-log').focus(); await routes.keyboard.press('Home'); await at('/?new=1', 'tab-talk', home);
  await routes.keyboard.press('ArrowRight'); await at('/avatar', 'tab-customize', 'Avatar | Softmax');
  await routes.reload(); await routes.waitForFunction(() => globalThis.world);
  await at('/avatar', 'tab-customize', 'Avatar | Softmax');
  await routes.locator('#look-avatar [aria-checked=true]').waitFor();
  assert.equal(await routes.locator('#talk-content').isVisible(), false);
  for (const [tab, path, title] of pages) { await open(path); await at(path, tab, title); }
  await open('/customize'); await at('/avatar', 'tab-customize', 'Avatar | Softmax');
  await open('/log'); await at('/activity', 'tab-log', 'Activity | Softmax');
  await routes.evaluate(() => sessionStorage.clear());
  for (const path of ['/settings', '/diary', '/activity', '/log']) { await open(path); await at('/', 'tab-talk', home); }
  await routes.close();
  saved = { avatar: "classic", colors: "original", outfit: null, explicit: false, revision: 0 };
  const fresh = await browser.newPage();
  await fresh.addInitScript(() => {
    localStorage.setItem('babybear-appearance-v1', JSON.stringify({ bear: 10, scheme: 'midnight' }));
    window.Worker = class { postMessage() {} terminate() {} };
  });
  await fresh.goto(url); await fresh.waitForFunction(() => globalThis.world); await fresh.evaluate(() => initialWear);
  assert.equal(await fresh.evaluate(() => bear.shadowRoot.querySelector('details').hidden), true, 'saved classic overrides this origin');
  await fresh.evaluate(() => { world.home = false; document.body.classList.remove('home'); document.body.dataset.bear = 'ours'; });
  assert.equal(await fresh.locator('#tag').isVisible(), true);
  await fresh.getByRole('tab', { name: 'Customize', exact: true }).click();
  assert.equal(await fresh.locator('#box').isVisible(), false, "a visitor's box does not cover Save");
  await fresh.waitForFunction(() => document.querySelector('#look-avatar [aria-checked=true]'));
  await fresh.locator('coglet-babybear').locator('#bear').click();
  assert.equal(await fresh.locator('#customize').isVisible(), false, 'the corner bear leads back to Talk');
  await fresh.close();
  // The real startup does not await wear(). A held old GET must not undo Save.
  saved = { avatar: 'classic', colors: 'original', outfit: null, explicit: false, revision: 0 };
  const race = await browser.newPage({ reducedMotion: 'reduce' });
  await race.addInitScript(() => { window.Worker = class { postMessage() {} terminate() {} }; });
  let release, captured;
  const held = new Promise(resolve => { release = resolve; });
  const started = new Promise(resolve => { captured = resolve; });
  let initial = true;
  await race.route('**/v1/connect/appearance', async route => {
    if (initial && route.request().method() === 'GET') {
      initial = false; const old = JSON.stringify(saved); captured(); await held;
      await route.fulfill({ status: 200, contentType: 'application/json', body: old });
    } else await route.continue();
  });
  await race.goto(url); await started;
  await race.getByRole('tab', { name: 'Customize', exact: true }).click();
  await race.waitForFunction(() => document.querySelector('#look-avatar [aria-checked=true]'));
  await race.locator('#look-avatar [data-value=mochi]').click();
  await race.locator('#look-colors [data-value=mint]').click();
  await race.locator('#look-save').click();
  await race.getByText('Saved. Your Cogent keeps these looks.').waitFor();
  const corner = () => race.locator('coglet-babybear').locator('canvas').first().evaluate(c => c.toDataURL());
  const newCorner = await corner();
  release(); await race.evaluate(() => initialWear);
  assert.equal(await corner(), newCorner, 'late startup GET cannot replace the saved corner');
  assert.deepEqual(saved, { avatar: 'mochi', colors: 'mint', outfit: null, explicit: true, revision: 1 });
  await race.close();
  // Looks saved elsewhere arrive live: from another tab, from the runtime, and on reconnect.
  saved = { avatar: 'classic', colors: 'original', outfit: null, explicit: false, revision: 0 };
  const context = await browser.newContext({ reducedMotion: 'reduce' });
  await context.addInitScript(() => {
    window.Worker = class { constructor() { window.runtime = this; } postMessage() {} terminate() {} };
  });
  const [here, there] = [await context.newPage(), await context.newPage()];
  for (const tab of [here, there]) { await tab.goto(url); await tab.waitForFunction(() => globalThis.world); await tab.evaluate(() => initialWear); }
  const worn = tab => tab.locator('coglet-babybear').locator('canvas').first().evaluate(c => c.toDataURL());
  const changes = async (tab, before, what) => {
    for (let tries = 0; await worn(tab) === before; tries++) { assert.ok(tries < 100, what); await tab.waitForTimeout(20); }
  };
  const push = (avatar, colors, revision) => here.evaluate(appearance => runtime.onmessage({ data: { type: 'appearance', appearance } }),
    { avatar, colors, outfit: null, explicit: true, revision });
  const chosen = () => here.locator('#look-colors [aria-checked=true]').getAttribute('data-value');
  let before = await worn(here);
  await push('mochi', 'mint', 1);
  await changes(here, before, 'a pushed change reaches the corner bear');
  assert.equal(await here.locator('#look-colors [aria-checked=true]').count(), 0, 'it loads no draft');
  saved = { avatar: 'mochi', colors: 'mint', outfit: null, explicit: true, revision: 1 };
  await there.getByRole('tab', { name: 'Customize', exact: true }).click();
  await there.waitForFunction(() => document.querySelector('#look-avatar [aria-checked=true]'));
  await here.getByRole('tab', { name: 'Customize', exact: true }).click();
  await here.waitForFunction(() => document.querySelector('#look-avatar [aria-checked=true]'));
  await here.getByRole('tab', { name: 'Talk', exact: true }).click(); await here.waitForTimeout(600);
  before = await worn(here);
  await there.locator('#look-colors [data-value=midnight]').click();
  await there.locator('#look-save').click();
  await there.getByText('Saved. Your Cogent keeps these looks.').waitFor();
  await changes(here, before, 'a save in another tab reaches the corner bear');
  assert.equal(await chosen(), 'midnight', 'a clean draft follows');
  before = await worn(here);
  await push('purl', 'tuxedo', 1);
  assert.equal(await worn(here), before, 'a stale revision changes nothing');
  assert.equal(await chosen(), 'midnight');
  await here.getByRole('tab', { name: 'Customize', exact: true }).click();
  await here.locator('#look-colors [data-value=panda]').click();
  saved = { ...saved, colors: 'blossom', revision: 3 };
  await push('mochi', 'blossom', 3);
  await here.getByText("Your Cogent's looks changed elsewhere. Your draft is still here.", { exact: true }).waitFor();
  assert.equal(await chosen(), 'panda', 'a dirty draft stays');
  await here.locator('#look-save').click();
  await here.getByText('Your draft is still here; try Save again.').waitFor();
  assert.equal(saved.colors, 'blossom', 'the old revision is refused');
  await here.locator('#look-undo').click();
  await here.locator('#look-colors [data-value=panda]').click();
  saved = { ...saved, colors: 'sunshine', revision: 5 };
  await push('mochi', 'sunshine', 5);
  await here.locator('#look-undo').click();
  assert.equal(await chosen(), 'sunshine', 'Undo goes to the newest saved looks');
  saved = { ...saved, colors: 'cocoa', revision: 6 }; // missed while disconnected
  await here.evaluate(() => runtime.onmessage({ data: { type: 'status', event: 'connected', features: [] } }));
  await here.waitForFunction(() => document.querySelector('#look-colors [aria-checked=true]').dataset.value === 'cocoa');
  await context.close();
  saved = { avatar: 'future-bear', colors: 'future-colors', outfit: 'scarf', explicit: true, revision: 4 };
  const page = await browser.newPage();
  await page.addInitScript(() => { window.Worker = class { postMessage() {} terminate() {} }; });
  await page.goto(url); await page.waitForFunction(() => globalThis.world); await page.evaluate(() => initialWear);
  await page.getByRole('tab', { name: 'Customize', exact: true }).click();
  await page.getByText('future-colors (unavailable)').waitFor();
  await page.locator('#look-colors [data-value="panda"]').click();
  await page.locator('#look-save').click(); await page.getByText('Saved. Your Cogent keeps these looks.').waitFor();
  assert.deepEqual(saved, { avatar: 'future-bear', colors: 'panda', outfit: 'scarf', explicit: true, revision: 5 });
  // The corner loads its chosen 3D bear in Talk; the preview and ten tiles stay lazy.
  solid = true; saved = { avatar: 'bramble', colors: 'original', outfit: null, explicit: true, revision: 2 };
  for (const width of [1280, 390]) {
    const three = await browser.newPage({ viewport: { width, height: 900 }, reducedMotion: 'reduce' });
    const loaded = []; three.on('request', r => { if (r.url().includes('/models/')) loaded.push(r.url()); });
    await three.addInitScript(() => { window.Worker = class { postMessage() {} terminate() {} }; });
    await three.goto(url); await three.waitForFunction(() => globalThis.world); await three.evaluate(() => initialWear);
    await three.waitForFunction(() => document.querySelector('coglet-babybear').shadowRoot.querySelector('canvas[data-renderer="3d"]'));
    assert.deepEqual(loaded.map(url => url.split('/').pop()).sort(), ['07-bramble.js', 'library.js'],
      'Talk loads only the saved corner bear and shared library, not the preview or other tiles');
    assert.equal(await three.locator('#look-avatar canvas').count(), 0, 'hidden Customize has no portraits');
    assert.equal(await three.locator('#look-preview').getAttribute('data-renderer'), null, 'hidden preview has not drawn');
    let release, requested;
    const held = new Promise(r => { release = r; }), started = new Promise(r => { requested = r; });
    await three.route('**/models/02-mochi.js', async route => { requested(); await held; await route.continue(); });
    await three.evaluate(async () => {
      const { BearRenderer } = await import('/runtime/js/babybear/bear-renderer.js'), draw = BearRenderer.prototype.draw;
      const { Stage3D } = await import('/runtime/js/babybear/bear-stage.js'), stageDraw = Stage3D.prototype.draw;
      let previewDrawing = false;
      Stage3D.prototype.draw = function(...args) {
        previewDrawing = this.canvas.id === 'look-preview';
        try { return stageDraw.apply(this, args); } finally { previewDrawing = false; }
      };
      window.portraits = 0;
      BearRenderer.prototype.draw = function(size, ...args) {
        if (size === 160) window.portraits++;
        // The corner now draws in 3D too: lose the preview's context, never its neighbor's.
        if (previewDrawing) window.previewGL = this.canvas.getContext('webgl2');
        return draw.call(this, size, ...args);
      };
    });
    await three.getByRole('tab', { name: 'Customize', exact: true }).click(); await started;
    const mochiLoading = await three.locator('#look-avatar [data-value=mochi]').evaluate(b => ({
      loading: b.dataset.loading,
      curtain: b.querySelector('.look-curtain')?.style.getPropertyValue('--curtain') ?? '',
    }));
    assert.equal(mochiLoading.loading, 'true', 'unloaded 3D tile keeps its 2D-drawing curtain closed');
    assert.ok(mochiLoading.curtain.startsWith('url(data:image/png;base64,'), 'curtain carries the 2D bear drawing');
    const hide = value => three.evaluate(value => {
      Object.defineProperty(document, 'hidden', { configurable: true, value }); document.dispatchEvent(new Event('visibilitychange'));
    }, value);
    if (width === 1280) await three.getByRole('tab', { name: 'Talk', exact: true }).click(); else await hide(true);
    const before = await three.evaluate(() => window.portraits), requests = loaded.length;
    release(); await three.waitForTimeout(1500);
    assert.equal(await three.evaluate(() => window.portraits), before, 'in-flight model does not draw a hidden portrait');
    assert.equal(loaded.length, requests, 'hidden portraits fetch no further models');
    assert.ok(before < 10, 'interrupted before completion');
    if (width === 1280) await three.getByRole('tab', { name: 'Customize', exact: true }).click(); else await hide(false);
    const drawn = () => three.waitForFunction(() => document.querySelectorAll('#look-avatar canvas[data-renderer="3d"]').length === 10
      && document.querySelector('#look-preview').dataset.renderer === '3d', null, { timeout: 120000 });
    await drawn();
    assert.equal(await three.locator('#look-avatar button[data-loading]').count(), 0, 'all 2D-drawing curtains open once 3D tiles draw');
    if (process.argv[2]) await three.screenshot({ path: `${process.argv[2]}/customize-3d-${width}.png`, fullPage: true });
    const preview = () => three.locator('#look-preview').evaluate(c => c.toDataURL()), original = await preview();
    await three.locator('#look-colors [data-value=tuxedo]').click(); await drawn();
    assert.notEqual(await preview(), original, 'the 3D stage takes the selected palette');
    const stationary = await preview(); await three.waitForTimeout(100);
    assert.equal(await preview(), stationary, '3D Reduce Motion stays still');
    if (width === 390) await hide(true);
    await three.evaluate(() => window.previewGL.getExtension('WEBGL_lose_context').loseContext());
    if (width === 390) {
      await three.waitForTimeout(100); assert.equal(await preview(), stationary, 'context failure does not paint hidden preview');
      await hide(false);
    }
    await three.waitForFunction(() => document.querySelector('#look-preview').dataset.renderer === 'compact');
    assert.notEqual(await preview(), stationary, 'context loss repaints fallback without an interaction or draw call');
    await three.close();
  }
  console.log('ok Customize: 80 combinations, persistence/failure/Undo, real World hidden reflow, keyboard, motion, desktop/phone, page addresses');
} finally { await browser.close(); server.closeAllConnections(); server.close(); rmSync(models, { recursive: true, force: true }); }
