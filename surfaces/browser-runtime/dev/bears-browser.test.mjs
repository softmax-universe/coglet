// Headless, network-free UI/rendering/performance qualification. No runtime/service required.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const root = new URL('../web/', import.meta.url);
const server = createServer(async (req, res) => {
  const send = (type, body) => res.writeHead(200, { 'content-type': type }).end(body);
  if (req.url === '/') return send('text/html', '<coglet-babybear always early></coglet-babybear><script type="module" src="/js/babybear.js"></script>');
  if (req.url === '/js/softmax-app.js') return send('text/javascript', 'export const watchSoftmaxApp=()=>{};');
  if (req.url === '/js/babybear/expressions.js') return send('text/javascript', `export default ${await readFile(new URL('../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json', import.meta.url))}`);
  try { send('text/javascript', await readFile(new URL(req.url.slice(1), root))); }
  catch { res.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await new Promise(r => server.once('listening', r));
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  const page = await browser.newPage();
  const errors = []; page.on('pageerror', e => errors.push(e.message));
  // Keep the real page adapter and its document handlers; replace only the Worker transport.
  await page.addInitScript(() => {
    window.runtimeMessages = [];
    window.Worker = class {
      constructor() {
        setTimeout(() => this.onmessage?.({ data: { type: 'status', event: 'disconnected' } }));
      }
      postMessage(message) { window.runtimeMessages.push(message); }
      terminate() {}
    };
  });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const bear = page.locator('coglet-babybear');
  await page.waitForTimeout(100);
  assert.deepEqual(errors, []);
  const clicks = () => page.evaluate(() => window.runtimeMessages.filter(m => m.type === 'event' && m.kind === 'page.click'));
  await bear.locator('#bear').click({ timeout: 3000 });
  assert.deepEqual(await clicks(), [{ type: 'event', kind: 'page.click', payload: { target: 'babybear' } }], 'real bear clicks still reach the page adapter');
  await page.evaluate(() => { window.runtimeMessages = []; });
  await bear.locator('summary').click({ timeout: 3000 });
  assert.equal(await bear.locator('details').evaluate(d => d.open), true, 'summary default action still opens the picker');
  for (const label of ['Bear', 'Palette']) {
    const select = bear.locator(`select[aria-label="${label}"]`);
    // A composed click crosses a shadow boundary unless stopped at the picker.
    await select.evaluate(s => s.dispatchEvent(new MouseEvent('click', { bubbles: true, composed: true })));
    await select.focus();
    await select.press('ArrowDown');
    await select.press('Tab');
  }
  assert.deepEqual(await clicks(), [], 'summary and select interactions never emit bear clicks');
  assert.equal(await bear.locator('select[aria-label="Bear"] option').count(), 10);
  assert.equal(await bear.locator('select[aria-label="Palette"] option').count(), 8);
  assert.equal(await bear.locator('select[aria-label="Outfit"] option').count(), 6);
  await bear.locator('select[aria-label="Outfit"]').selectOption('emerald-scarf');
  await bear.locator('select[aria-label="Palette"]').selectOption('mint');
  await page.reload();
  assert.equal(await bear.locator('select[aria-label="Outfit"]').inputValue(), 'emerald-scarf');
  assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('babybear-appearance-v1')).outfit), 'emerald-scarf');
  // A newer client's unknown choice remains selectable and survives a partial edit.
  await page.evaluate(() => localStorage.setItem('babybear-appearance-v1', JSON.stringify({bear:1,scheme:'original',outfit:'future-outfit'})));
  await page.reload();
  assert.equal(await bear.locator('select[aria-label="Outfit"]').inputValue(), 'future-outfit');
  await bear.locator('summary').click();
  await bear.locator('select[aria-label="Palette"]').selectOption('mint');
  assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('babybear-appearance-v1')).outfit), 'future-outfit');
  await bear.locator('select[aria-label="Outfit"]').selectOption('');
  assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('babybear-appearance-v1')).outfit), null);
  // Every combination really draws; palette switches do not replace the canvas or conversation.
  const checksums = new Set();
  for (let id = 1; id <= 10; id++) {
    await bear.locator('select[aria-label="Bear"]').selectOption(String(id));
    for (const palette of ['original','tuxedo','panda','cocoa','blossom','mint','midnight','sunshine']) {
      await bear.locator('select[aria-label="Palette"]').selectOption(palette);
      const image = await bear.locator('canvas').first().evaluate(c => c.toDataURL());
      checksums.add(image);
    }
  }
  assert.ok(checksums.size > 60, `${checksums.size} distinct compact renders`);
  assert.deepEqual(await clicks(), [], 'changing appearance does not emit page.click');
  await page.reload();
  assert.equal(await bear.locator('select[aria-label="Bear"]').inputValue(), '10');
  assert.equal(await bear.locator('select[aria-label="Palette"]').inputValue(), 'sunshine');
  await bear.evaluate(b => { window.framesSeen = 0; b.posed = () => window.framesSeen++; b.feel('thinking'); });
  const session = await page.context().newCDPSession(page);
  await session.send('Performance.enable');
  const metrics = async () => Object.fromEntries((await session.send('Performance.getMetrics')).metrics.map(m => [m.name,m.value]));
  const before = await metrics();
  await page.waitForTimeout(1000);
  const after = await metrics();
  assert.ok(after.TaskDuration - before.TaskDuration < .5, "rendering uses less than half one CPU in fixture");
  const frames = await page.evaluate(() => framesSeen);
  assert.ok(frames <= 27 && frames >= 5, `${frames} frames/sec`);
  console.log(`compact render: ${frames}fps, task CPU ${(1000 * (after.TaskDuration-before.TaskDuration)).toFixed(1)}ms/second`);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange')); window.framesSeen = 0;
  });
  await page.waitForTimeout(200);
  assert.equal(await page.evaluate(() => framesSeen), 0, 'hidden page does no rendering');
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.evaluate(() => { window.framesSeen = 0; });
  await page.waitForTimeout(1100);
  assert.ok(await page.evaluate(() => framesSeen) <= 3);
  assert.deepEqual(errors, []);
  console.log('ok ten bears/eight palettes, persistence, switch rendering, hidden pause and reduced motion');
} finally { await browser.close(); server.closeAllConnections(); server.close(); }
