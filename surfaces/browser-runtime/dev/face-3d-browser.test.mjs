// Real custom-element qualification; no account, runtime or external service.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
const { chromium } = createRequire(import.meta.url)('playwright');
const web = new URL('../web/', import.meta.url), models = mkdtempSync(`${tmpdir()}/face-models-`);
execFileSync(process.execPath, [fileURLToPath(new URL('bear-models.mjs', import.meta.url)), models], { stdio: 'inherit' });
const server = createServer(async (req, res) => {
  const send = (type, body) => res.writeHead(200, { 'content-type': type }).end(body);
  if (req.url === '/') return send('text/html', '<script type="module" src="/js/babybear.js"></script>');
  if (req.url === '/js/softmax-app.js') return send('text/javascript', 'export const watchSoftmaxApp=()=>{};');
  if (req.url === '/js/babybear/expressions.js') return send('text/javascript', `export default ${await readFile(new URL('../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json', import.meta.url))}`);
  const model = /^\/js\/babybear\/models\/([\w-]+\.js)$/.exec(req.url);
  const text = await readFile(model ? `${models}/${model[1]}` : new URL(`.${req.url}`, web)).catch(() => undefined);
  res.writeHead(text ? 200 : 404, { 'content-type': 'text/javascript' }).end(text);
}).listen(0, '127.0.0.1');
await once(server, 'listening');
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
  args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
const cases = [];
async function check(name, test) {
  const page = await browser.newPage({ reducedMotion: 'reduce' });
  const requests = [], errors = [];
  page.on('request', r => { if (r.url().includes('/models/')) requests.push(r.url().split('/').pop()); });
  page.on('pageerror', e => errors.push(e.message));
  await page.addInitScript(() => {
    window.Worker = class { constructor() { setTimeout(() => this.onmessage?.({ data: { type: 'status', event: 'disconnected' } })); } postMessage() {} terminate() {} };
    const get = HTMLCanvasElement.prototype.getContext;
    window.contexts = [];
    HTMLCanvasElement.prototype.getContext = function(kind, options) {
      const c = get.call(this, kind, options); if (kind === 'webgl2' && c) contexts.push(c); return c;
    };
  });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.evaluate(() => customElements.whenDefined('coglet-babybear'));
  try { await test(page, requests); assert.deepEqual(errors, []); console.log('ok', name); }
  catch (e) { cases.push(name); console.error('FAIL', name, e.message, errors, await page.locator('coglet-babybear').evaluate(b => ({hidden:b.hidden,html:b.shadowRoot?.innerHTML.slice(-200)}))); }
  finally { await page.close(); }
}
const add = (page, choice, visible = true) => page.evaluate(([choice, visible]) => {
  const b = window.bear = document.createElement('coglet-babybear');
  b.setAttribute('always', ''); if (visible) b.setAttribute('early', '');
  if (choice) b.appearance = choice;
  document.body.append(b); window.frames = 0; b.posed = () => window.frames++;
}, [choice, visible]);
const canvas = page => page.locator('coglet-babybear').locator('canvas').first();
const solid = page => page.waitForFunction(() => bear.shadowRoot.querySelector('canvas').dataset.renderer === '3d', null, { timeout: Number(process.env.FACE_TIMEOUT ?? 20000) });
try {
  for (let id = 1; id <= 10; id++) await check(`element bear ${id}`, async (page, requests) => {
    await add(page, { bear: id, scheme: 'mint' }); await solid(page);
    assert.equal(requests.filter(n => /^\d/.test(n)).length, 1);
    assert.ok(requests.some(n => n.startsWith(String(id).padStart(2, '0'))));
    assert.ok(await canvas(page).evaluate(c => c.getContext('2d').getImageData(0,0,c.width,c.height).data.some((v,i) => i%4===3 && v>200)));
  });
  await check('account choice overrides local without rewriting it', async (page, requests) => {
    await page.evaluate(() => localStorage.setItem('babybear-appearance-v1', JSON.stringify({bear:2,scheme:'panda'})));
    await page.route('**/v1/connect/appearance', r => r.fulfill({ json: { avatar: 'luna', colors: 'mint', outfit: null } }));
    await add(page);
    await page.evaluate(async () => (await import('/js/babybear/looks.js')).wear(bear)); await solid(page);
    assert.ok(requests.includes('10-luna.js'), 'saved account bear actually reaches renderer');
    assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('babybear-appearance-v1')).bear), 2);
    assert.equal(await page.locator('coglet-babybear').locator('details').evaluate(d => d.hidden), true);
  });
  await check('loading fallback then first draw and frame cost', async page => {
    let release; const gate = new Promise(r => { release = r; });
    await page.route('**/models/*', async r => { await gate; await r.continue(); });
    await add(page); await page.waitForTimeout(100);
    assert.equal(await canvas(page).getAttribute('data-renderer'), 'compact');
    const start = Date.now(); release(); await solid(page);
    console.log('first 3D draw after asset release, ms:', Date.now()-start);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    const timing = await page.evaluate(async () => {
      const times = []; bear.posed = () => times.push(performance.now());
      await new Promise(r => setTimeout(r, 1200));
      return { frames: times.length, meanInterval: (times.at(-1)-times[0])/(times.length-1) };
    }); console.log('element cadence:', timing); assert.ok(timing.frames > 1);
  });
  for (const kind of ['no WebGL2', 'model failure', 'context loss']) await check(kind, async page => {
    if (kind === 'no WebGL2') await page.evaluate(() => {
      const get = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function(k,o) { return k === 'webgl2' ? null : get.call(this,k,o); };
    });
    if (kind === 'model failure') await page.route('**/models/*', r => r.abort());
    await add(page);
    if (kind === 'context loss') { await solid(page); await page.evaluate(() => contexts.at(-1).getExtension('WEBGL_lose_context').loseContext()); }
    await page.waitForTimeout(1000);
    assert.equal(await canvas(page).getAttribute('data-renderer'), 'compact');
    assert.ok(await canvas(page).evaluate(c => c.getContext('2d').getImageData(0,0,c.width,c.height).data.some(v => v)));
  });
  await check('Reduce Motion, hidden page, ownership and conversation', async page => {
    await add(page); await solid(page);
    const image = await canvas(page).evaluate(c => c.toDataURL()); await page.waitForTimeout(600);
    assert.equal(await canvas(page).evaluate(c => c.toDataURL()), image);
    await page.evaluate(() => { bear.say('Keep this conversation'); Object.defineProperty(document,'hidden',{configurable:true,value:true}); document.dispatchEvent(new Event('visibilitychange')); window.frames=0; });
    await page.waitForTimeout(600); assert.equal(await page.evaluate(() => window.frames), 0);
    await page.evaluate(() => { Object.defineProperty(document,'hidden',{configurable:true,value:false}); document.dispatchEvent(new Event('visibilitychange')); });
    await page.evaluate(() => bear.setAttribute('words','')); await page.waitForTimeout(100);
    const count = await page.evaluate(() => window.frames); await page.waitForTimeout(600);
    assert.equal(await page.evaluate(() => window.frames), count);
    await page.evaluate(() => { bear.removeAttribute('words'); bear.appearance={bear:1,scheme:'tuxedo'}; bear.feel('poke'); });
    assert.equal(await page.locator('coglet-babybear').locator('#bubble').textContent(), 'Keep this conversation');
  });
  await check('signals reach the 3D player without replacing conversation', async page => {
    await page.evaluate(async () => {
      const { BearRenderer } = await import('/js/babybear/bear-renderer.js');
      const draw = BearRenderer.prototype.draw;
      BearRenderer.prototype.draw = function(size, lib, scheme, player) {
        window.signal = { name: player.baseName, beat: player.playing, gaze: player.gaze, level: player.level, zip: player.zip };
        return draw.call(this, size, lib, scheme, player);
      };
    });
    await add(page); await solid(page);
    // Expression lifetimes use wall time, not render time. Software rendering
    // can outlast a beat between two protocol calls: own the clock in this
    // signal-routing test, while retaining the real player and renderer.
    await page.evaluate(() => {
      window.clock = performance.now(); performance.now = () => window.clock;
      bear.say('Keep this conversation');
    });
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.evaluate(() => { bear.look(1,-1); bear.feel('working'); });
    await page.waitForFunction(() => signal.name === 'working' && signal.gaze[0] > 0);
    await page.evaluate(() => bear.feel('poke'));
    await page.waitForFunction(() => signal.beat === 'poke');
    await page.evaluate(() => { window.clock += 1200; bear.feel('listening'); });
    await page.waitForFunction(() => signal.name === 'listening');
    await page.evaluate(() => bear.feel('speaking'));
    await page.waitForFunction(() => signal.name === 'speaking');
    assert.equal(await page.locator('coglet-babybear').locator('#bubble').textContent(), 'Keep this conversation');
    // Optional renderer inputs are independent of service/audio ownership.
    assert.deepEqual(await page.evaluate(async () => {
      const { FaceStage } = await import('/js/babybear/face-stage.js');
      let ready;
      const loaded = new Promise(resolve => { ready = resolve; });
      const c = document.createElement('canvas'), stage = new FaceStage(c, ready);
      stage.select({bear:1,scheme:'original'});
      const { poseOf } = await import('/js/babybear/pose.js');
      const { behaviors } = await import('/js/babybear/catalog.js');
      const pose = {...poseOf(behaviors.speaking,0,0),name:'speaking',zip:true}; stage.draw(0,false,pose,{level:.7,gaze:[1,0]});
      await loaded; stage.draw(.1,false,pose,{level:.7,gaze:[1,0]});
      if (c.dataset.renderer !== '3d') throw Error('optional inputs did not reach 3D');
      const result = {zip:signal.zip,level:signal.level}; stage.dispose(); return result;
    }), {zip:true,level:.7});
  });
  await check('repeated poke restarts loaded animated playback', async page => {
    await page.evaluate(async () => {
      const { Stage3D } = await import('/js/babybear/bear-stage.js');
      const { BearPlayer } = await import('/js/babybear/bear-player.js');
      const show = Stage3D.prototype.show, play = BearPlayer.prototype.play;
      window.pokes = []; window.plays = 0;
      Stage3D.prototype.show = function(name, clock) {
        if (name === 'poke') pokes.push(clock);
        return show.call(this, name, clock);
      };
      BearPlayer.prototype.play = function(name, ...args) {
        if (name === 'poke') window.plays++;
        return play.call(this, name, ...args);
      };
    });
    await add(page); await solid(page);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.waitForTimeout(300);
    await page.evaluate(() => {
      window.clock = performance.now(); performance.now = () => window.clock;
      bear.feel('poke'); window.firstPlays = plays;
      window.clock += 900; bear.feel('poke');
    });
    const replay = await page.evaluate(() => ({ pokes, plays, firstPlays }));
    assert.equal(replay.pokes.length, 2, 'same beat starts a second instance before expiry');
    assert.ok(Math.abs(replay.pokes[1] - replay.pokes[0] - .9) < .001);
    assert.equal(replay.plays, replay.firstPlays + 1, 'loaded BearPlayer really replays');
    await page.waitForTimeout(300);
    assert.equal(await page.evaluate(() => pokes.length), 2, 'ordinary draws do not restart');
  });
  await check('no request until visible, including offscreen', async (page, requests) => {
    await add(page, undefined, false); await page.waitForTimeout(200); assert.deepEqual(requests, []);
    await page.evaluate(() => { bear.style.marginTop='2000px'; bear.setAttribute('early',''); bear.remove(); document.body.append(bear); });
    await page.waitForTimeout(200); assert.deepEqual(requests, []);
    await page.evaluate(() => bear.scrollIntoView()); await solid(page);
    assert.deepEqual(requests.sort(), ['01-biscuit.js','library.js']);
  });
  for (const motion of ['reduce', 'no-preference']) await check(`visible face reconnects offscreen (${motion})`, async (page, requests) => {
    await page.emulateMedia({ reducedMotion: motion });
    await add(page, {bear:1,scheme:'original'}); await solid(page);
    await page.evaluate(() => {
      bear.remove(); bear.appearance = {bear:2,scheme:'mint'};
      bear.style.marginTop = '2000px'; window.frames = 0;
      window.previousContexts = contexts.length;
      document.body.append(bear);
    });
    await page.waitForTimeout(300);
    assert.deepEqual(requests.sort(), ['01-biscuit.js','library.js'], 'reconnect waits for fresh visible observation before loading');
    assert.equal(await page.evaluate(() => contexts.length), await page.evaluate(() => previousContexts), 'no offscreen GPU recreation');
    assert.equal(await page.evaluate(() => window.frames), 0, 'offscreen face stays paused');
    await page.evaluate(() => bear.scrollIntoView()); await solid(page);
    await page.waitForFunction(() => window.frames > 0);
    assert.deepEqual(requests.sort(), ['01-biscuit.js','02-mochi.js','library.js']);
  });
  assert.deepEqual(cases, [], 'failed element cases');
} finally { await browser.close(); server.closeAllConnections(); server.close(); rmSync(models,{recursive:true,force:true}); }
