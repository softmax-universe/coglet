// Offline browser acceptance: real room markup + World, no router or model stand-in.
// npm install --prefix /tmp/room-test playwright@1.65.2
// NODE_PATH=/tmp/room-test/node_modules node surfaces/browser-runtime/dev/geometry.test.mjs
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
const { chromium } = createRequire(import.meta.url)('playwright');
const base = new URL('../', import.meta.url);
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
      return { missed, star, player, photos, safe, full, guide: w.guide(), invalid: await w.act(['inspect #own', 'place star on #player', 'place star on player extra']) };
    });
    assert.deepEqual(result.missed, []);
    assert.ok(Math.abs(result.star.bottom - result.player.top) < 2, JSON.stringify(result));
    assert.ok(Math.abs((result.star.left + result.star.right - result.player.left - result.player.right) / 2) < 2);
    for (const p of result.photos) assert.ok(p.error < 2, JSON.stringify(p));
    for (let i = 1; i < result.photos.length; i++) assert.ok(result.photos[i - 1].rect.right < result.photos[i].rect.left, JSON.stringify(result.photos));
    assert.ok(!result.safe.includes('PRIVATE_SENTINEL'));
    assert.ok(!result.guide.includes('PRIVATE_SENTINEL'));
    assert.ok(result.full.includes('PRIVATE_SENTINEL'));
    assert.equal(result.invalid.length, 3);
    assert.ok(Buffer.byteLength(result.safe.split('Text that is open:')[0]) < 12000);
    assert.match(result.safe, /window.*landmark/);
    assert.match(result.safe, /Placement skill/);
    console.log(`ok room placement + snapshot + privacy (${width}px)`);
    await page.close();
  }
} finally { await browser.close(); server.close(); }
