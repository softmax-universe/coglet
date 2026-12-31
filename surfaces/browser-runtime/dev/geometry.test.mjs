// Offline browser acceptance: real room markup + World, no router or model stand-in.
// npm install --prefix /tmp/room-test playwright@1.65.2
// NODE_PATH=/tmp/room-test/node_modules node surfaces/browser-runtime/dev/geometry.test.mjs
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
const { chromium } = createRequire(import.meta.url)('playwright');
const base = new URL('../', import.meta.url);
// Independent reading of the drawn contact, not Geometry.goal's answer.
const contact = async page => page.evaluate(() => {
  const star = document.querySelector('[data-thing=star] svg');
  const foot = new DOMPoint(50, 93.1).matrixTransform(star.getScreenCTM());
  const record = document.querySelector('#player ellipse[cx="92"]');
  const point = new DOMPoint(+record.getAttribute('cx'), +record.getAttribute('cy')).matrixTransform(record.getScreenCTM());
  return { gap: foot.y - point.y, dx: foot.x - point.x };
});
const server = createServer(async (req, res) => {
  try {
    const path = req.url === '/' ? 'pages/playground.html' : req.url.replace(/^\/runtime\//, 'web/').slice(req.url.startsWith('/runtime/') ? 0 : 1);
    let content = await readFile(new URL(path, base));
    if (req.url === '/') content = content.toString().replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, '');
    res.setHeader('Content-Type', req.url.endsWith('.js') ? 'text/javascript' : 'text/html');
    res.end(content);
  } catch { res.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await new Promise(r => server.once('listening', r));
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  for (const width of [1440, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 900 }, reducedMotion: 'reduce' });
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    const result = await page.evaluate(async () => {
      const { World } = await import('/runtime/js/playground/world.js');
      const w = new World({ head: () => ({ left: 0, right: 0, top: 0, bottom: 0 }), feel() {} });
      w.home = true; w.load({ place: 'den' }); w.guest(true, true);
      window.room = w;
      const { PICTURES } = await import('/runtime/js/playground/art.js');
      const ids = Object.keys(PICTURES);
      let saved;
      w.addEventListener('change', () => { saved = w.copy(1); });
      const missed = await w.act(['place star on player', ...ids.map(id => `place ${id} on string`), 'inspect']);
      const rect = e => { const r = e.getBoundingClientRect(); return { left: r.left, right: r.right, top: r.top, bottom: r.bottom }; };
      const star = rect(document.querySelector('[data-thing=star]')), player = rect(document.getElementById('player'));
      const path = document.querySelector('#line path');
      const photos = ids.map((id, i) => {
        const e = document.querySelector(`[data-thing=${id}]`), p = e.querySelector('.photo');
        const angle = parseFloat(p.style.getPropertyValue('--tilt')) * Math.PI / 180;
        const r = e.getBoundingClientRect(), h = p.offsetHeight;
        const tape = [r.left + r.width / 2 - Math.sin(angle) * h * .075, r.top + Math.cos(angle) * h * .075 - h * .06];
        const q = path.getPointAtLength(path.getTotalLength() * (.1 + .8 * i / (ids.length - 1)));
        const target = new DOMPoint(q.x, q.y).matrixTransform(path.getScreenCTM());
        return { rect: rect(p), error: Math.hypot(tape[0] - target.x, tape[1] - target.y) };
      });
      window.savedRoom = saved;
      // Privacy: both DOM and state contain the secret; only safe originals may leave.
      w.state.own = 'PRIVATE_SENTINEL'; w.state.text = 'own'; w.state.words['home sign'] = 'PRIVATE_SENTINEL'; w.state.secret = ['home sign']; w.load(w.state);
      const safe = w.describe('', false), full = w.describe('', true);
      return { missed, star, player, photos, safe, full, guide: w.guide(), invalid: await w.act(['inspect #own', 'place star on #player', 'place star on player extra', 'place star on window', 'place star beside window']), windowBox: w.snapshot().split('; ').find(s => s.startsWith('window ')) };
    });
    assert.deepEqual(result.missed, []);
    const first = await contact(page);
    assert.ok(Math.abs(first.gap) < 2 && Math.abs(first.dx) < 2, JSON.stringify(first));
    if (process.env.SCREENSHOTS) {
      await page.screenshot({ path: `${process.env.SCREENSHOTS}/record-${width}.png` });
    }
    for (const p of result.photos) assert.ok(p.error < 2, JSON.stringify(p));
    for (let i = 1; i < result.photos.length; i++) assert.ok(result.photos[i - 1].rect.right < result.photos[i].rect.left, JSON.stringify(result.photos));
    assert.ok(!result.safe.includes('PRIVATE_SENTINEL'));
    assert.ok(!result.guide.includes('PRIVATE_SENTINEL'));
    assert.ok(result.full.includes('PRIVATE_SENTINEL'));
    assert.equal(result.invalid.length, 5);
    // The den sky really is its window, not the field's full-world sky layer.
    const wb = result.windowBox.split(' ').slice(2).map(Number);
    assert.ok(wb[0] >= 25 && wb[0] <= 27 && wb[1] >= 5 && wb[1] <= 7, result.windowBox);
    assert.ok(wb[2] - wb[0] < 23 && wb[3] - wb[1] < 48, result.windowBox);
    assert.ok(!result.guide.includes('lamp|window'));
    assert.ok(Buffer.byteLength(result.safe.split('Text that is open:')[0]) < 12000);
    assert.match(result.safe, /window.*landmark/);
    assert.match(result.safe, /Placement skill/);
    // Restore the actual change-event copy with normal motion, not reduced motion.
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    const restored = await page.evaluate(async () => {
      const w = window.room;
      const old = JSON.parse(window.savedRoom);
      old.things.star = [8, 45]; // Pre-fix coordinates above the horn; relation is unchanged.
      w.load(old);
      document.getElementById('world').classList.add('music');
      const missed = await w.act(['go den']); // Re-showing the same room must preserve contact too.
      const star = document.querySelector('[data-thing=star]'), svg = star.querySelector('svg');
      const record = document.querySelector('#player ellipse[cx="92"]');
      const sample = () => ({ contact: new DOMPoint(50, 93.1).matrixTransform(svg.getScreenCTM()).y -
        new DOMPoint(92, 108).matrixTransform(record.getScreenCTM()).y,
        svgTop: svg.getBoundingClientRect().top, animation: getComputedStyle(svg).animationName });
      const samples = [sample()];
      await new Promise(resolve => setTimeout(resolve, 300)); samples.push(sample());
      await new Promise(resolve => setTimeout(resolve, 400)); samples.push(sample());
      return { missed, resting: w.state.resting.star, samples };
    });
    assert.deepEqual(restored.missed, []);
    assert.equal(restored.resting, true);
    for (const s of restored.samples) {
      assert.ok(Math.abs(s.contact) < 2, JSON.stringify(restored));
      assert.equal(s.animation, 'none');
      assert.ok(Math.abs(s.svgTop - restored.samples[0].svgTop) < .1);
    }
    // A desktop save must regain actual contact at narrow width, and vice versa.
    // Also change height alone: world percentages and vw-sized objects scale differently.
    for (const viewport of [{ width, height: 650 }, { width: width === 1440 ? 390 : 1440, height: 900 }]) {
      await page.setViewportSize(viewport);
      await page.waitForTimeout(100); // ResizeObserver delivery, with normal motion still enabled.
      const layout = () => page.evaluate(() => {
                        const path = document.querySelector('#line path');
        const photos = [...document.querySelectorAll('.picture')].map((e, i, all) => {
          const photo = e.querySelector('.photo'), r = e.getBoundingClientRect();
          const angle = parseFloat(photo.style.getPropertyValue('--tilt')) * Math.PI / 180, h = photo.offsetHeight;
          const q = path.getPointAtLength(path.getTotalLength() * (.1 + .8 * i / (all.length - 1)));
          const t = new DOMPoint(q.x, q.y).matrixTransform(path.getScreenCTM());
          const b = photo.getBoundingClientRect();
          return { left: b.left, right: b.right, error: Math.hypot(r.left + r.width / 2 - Math.sin(angle) * h * .075 - t.x,
            r.top + Math.cos(angle) * h * .075 - h * .06 - t.y) };
        });
        return { resting: room.state.resting.star, photos };
      });
      for (const reload of [false, true]) {
        if (reload) await page.evaluate(() => room.load(JSON.parse(savedRoom)));
        const c = { ...await layout(), ...await contact(page) };
        assert.equal(c.resting, true);
        for (const p of c.photos) assert.ok(p.error < 2, JSON.stringify({ viewport, reload, p }));
        for (let i = 1; i < c.photos.length; i++) assert.ok(c.photos[i - 1].right < c.photos[i].left);
        assert.ok(Math.abs(c.gap) < 2 && Math.abs(c.dx) < 2, JSON.stringify({ viewport, reload, c }));
      }
    }
    // Both direct/manual movement and resizing invalidate saved contact; old saves
    // without the optional field still load, and arbitrary entries are ignored.
    const cleared = await page.evaluate(async () => {
      const w = window.room, star = document.querySelector('[data-thing=star]');
      star.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      const moved = !w.state.resting.star && !star.classList.contains('resting');
      w.load(JSON.parse(window.savedRoom));
      await w.act(['size star small']);
      const sized = !w.state.resting.star && !star.classList.contains('resting');
      const old = JSON.parse(window.savedRoom); delete old.resting; delete old.placements; old.things.star = [50, 30]; w.load(old);
      const legacy = !star.classList.contains('resting') && getComputedStyle(star.querySelector('svg')).animationName === 'bob';
      w.load({ ...old, resting: { star: 'true', unknown: true } });
      const filtered = Object.keys(w.state.resting).length === 0;
      w.load({ ...old, resting: { star: true } });
      const unverified = !star.classList.contains('resting');
      w.load({ ...old, placements: { star: { relation: 'on', target: 'honey', place: 'den' }, honey: { relation: 'on', target: 'star', place: 'den' } } });
      const cycle = !w.state.resting.star && !w.state.resting.honey;
      return { moved, sized, legacy, filtered, unverified, cycle };
    });
    // Mutating a support invalidates direct and transitive dependents immediately.
    // Their coordinates must not jump back on a later layout change or reload.
    await page.emulateMedia({ reducedMotion: 'reduce' });
    for (const mutation of ['move', 'size', 'wear', 'key', 'drag', 'place']) {
      const before = await page.evaluate(async mutation => {
        const w = window.room;
        w.guest(true, true); w.load({ place: 'den' });
        const missed = await w.act(['move honey 50 65', 'place star on honey', 'place crown beside star', 'place ball on player']);
        if (missed.length) throw new Error(JSON.stringify(missed));
        if (!w.state.resting.star || !w.state.resting.crown) throw new Error('setup contact missing');
        const honey = document.querySelector('[data-thing=honey]');
        if (mutation === 'key') honey.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
        else if (mutation === 'drag') {
          // Exercise the actual pointer path without requiring a trusted pointer capture.
          honey.setPointerCapture = () => {};
          const r = honey.getBoundingClientRect(), x = r.left + r.width / 2, y = r.top + r.height / 2;
          honey.dispatchEvent(new PointerEvent('pointerdown', { pointerId: 1, clientX: x, clientY: y }));
          honey.dispatchEvent(new PointerEvent('pointermove', { pointerId: 1, clientX: x + 20, clientY: y }));
          honey.dispatchEvent(new PointerEvent('pointerup', { pointerId: 1, clientX: x + 20, clientY: y }));
        } else {
          if (mutation === 'wear') w.guest(false, true);
          const command = { move: 'move honey 60 70', size: 'size honey big', wear: 'wear honey', place: 'place honey on player' }[mutation];
          const failed = await w.act([command]);
          if (failed.length) throw new Error(JSON.stringify(failed));
        }
        const check = () => ['star', 'crown'].every(id => !w.state.resting[id] && !w.state.placements[id] &&
          !document.querySelector(`[data-thing=${id}]`).classList.contains('resting'));
        const copy = JSON.parse(w.copy(1));
        return { cleared: check(), unrelated: w.state.resting.ball,
          cleanSave: ['star', 'crown'].every(id => !copy.resting[id] && !copy.placements[id]),
          at: ['star', 'crown'].map(id => w.state.things[id]) };
      }, mutation);
      assert.equal(before.cleared, true, mutation);
      assert.equal(before.cleanSave, true, mutation);
      assert.equal(before.unrelated, true, mutation);
      await page.setViewportSize({ width, height: page.viewportSize().height === 900 ? 850 : 900 });
      await page.waitForTimeout(100);
      const after = await page.evaluate(() => {
        const w = window.room;
        const read = () => ({ at: ['star', 'crown'].map(id => w.state.things[id]),
          clean: ['star', 'crown'].every(id => !w.state.resting[id] && !w.state.placements[id] &&
            !document.querySelector(`[data-thing=${id}]`).classList.contains('resting')) });
        const resized = read();
        w.load(JSON.parse(w.copy(2)));
        return { resized, restored: read() };
      });
      for (const state of Object.values(after)) {
        assert.equal(state.clean, true, mutation);
        assert.deepEqual(state.at, before.at, mutation);
      }
    }
    // Every offered toy has a drawn foot and support, not empty SVG margins.
    await page.emulateMedia({ reducedMotion: 'reduce' });
    const supports = await page.evaluate(async () => {
      const { TOYS } = await import('/runtime/js/playground/art.js');
      const w = window.room, errors = [];
      const anchor = (e, kind) => {
        const mark = e.querySelector(`[data-${kind}]`), [x, y] = mark.dataset[kind].split(' ').map(Number);
        return new DOMPoint(x, y).matrixTransform(mark.getScreenCTM());
      };
      for (const place of ['den', 'field']) {
        for (const target of ['lamp', ...Object.keys(TOYS).filter(id => id !== 'star')]) {
          w.load({ place });
          const missed = await w.act([`place star on ${target}`]);
          const e = document.querySelector('[data-thing=star]'), t = target === 'lamp' ? document.getElementById(target) : document.querySelector(`[data-thing=${target}]`);
          const a = anchor(e, 'foot'), b = anchor(t, 'support');
          errors.push({ place, target, missed, error: Math.hypot(a.x - b.x, a.y - b.y), front: target === 'lamp' || +e.style.zIndex > +t.style.zIndex });
        }
      }
      return errors;
    });
    for (const s of supports) { assert.deepEqual(s.missed, [], JSON.stringify(s)); assert.ok(s.error < 2, JSON.stringify(s)); assert.equal(s.front, true, JSON.stringify(s)); }
    await page.evaluate(() => room.load({ place: 'field' }));
    assert.ok(!await page.evaluate(() => room.snapshot().includes('window landmark')));
    assert.deepEqual(cleared, { moved: true, sized: true, legacy: true, filtered: true, unverified: true, cycle: true });
    console.log(`ok room placement + restore with motion + snapshot + privacy (${width}px)`);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    const visibility = await page.evaluate(async () => {
      const { pageAdapter } = await import('/runtime/js/playground/site.js');
      const w = window.room;
      w.home = false; w.guest(true, true);
      const adapter = pageAdapter({ act: lines => w.act(lines) });
      const act = async lines => JSON.parse((await adapter.act({ payload_json: JSON.stringify({ lines }) })).payload_json);
      let hidden = false;
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
      const hide = value => { hidden = value; document.dispatchEvent(new Event('visibilitychange')); };
      const original = window.setTimeout;
      const results = [];
      try {
        // Hold the real World's first move at its animation wait, then hide. Both
        // the current batch's remainder and a second queued batch must be refused.
        for (const reshow of [false, true]) {
          w.load({ place: 'field' });
          let release, entered;
          const held = new Promise(resolve => { entered = resolve; });
          window.setTimeout = (callback, delay, ...args) => {
            if (delay !== 800) return original(callback, delay, ...args);
            release = callback; entered(); return 0;
          };
          const first = act(['move ball 50 70', 'go den']);
          await held;
          const queued = act(['go den', 'hop ball']);
          hide(true);
          if (reshow) hide(false); // Hiding cancels, not merely pauses, this work.
          release();
          results.push({ first: await first, queued: await queued, place: w.state.place });
          hide(false);
        }
        hide(true);
        results.push({ hidden: await act(['go den']), place: w.state.place });
        hide(false);
        results.push({ fresh: await act(['go den']), place: w.state.place });
      } finally {
        window.setTimeout = original;
        delete document.hidden;
      }
      return results;
    });
    for (const result of visibility.slice(0, 2)) assert.deepEqual(result, {
      first: { did: 1, missed: ['go den'] }, queued: { did: 0, missed: ['go den', 'hop ball'] }, place: 'field',
    });
    assert.deepEqual(visibility[2], { hidden: { did: 0, missed: ['go den'] }, place: 'field' });
    assert.deepEqual(visibility[3], { fresh: { did: 1, missed: [] }, place: 'den' });
    console.log(`ok hidden-page batch cancellation + queued refusal + fresh recovery (${width}px)`);
    await page.close();
  }
} finally { await browser.close(); server.close(); }
