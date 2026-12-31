// Offline browser proof: adapter focus facts do not depend on display reporting.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  for (const [ua, family] of [["Safari/1", "safari"], ["Firefox/1", "firefox"], ["Chrome/1 Edg/1", "edge"]]) {
    const context = await browser.newContext({ userAgent: ua });
    await context.route("https://page.test/**", async route => {
      const path = new URL(route.request().url()).pathname;
      if (path.startsWith("/runtime/js/")) return route.fulfill({ contentType: "text/javascript",
        body: await readFile(new URL(`../web/js/${path.split('/').at(-1)}`, import.meta.url)) });
      return route.fulfill({ contentType: "text/html", body: `<script type="module">
        window.workers=[]; window.Worker=class { constructor(){this.sent=[];workers.push(this);} postMessage(m){this.sent.push(m);} terminate(){} };
        window.runtime=await import('/runtime/js/coglet-runtime.js');
        runtime.registerPageAdapter({describe:()=>({text:''}),act:()=>({payload_json:'{}'})});
      </script>` });
    });
    const page = await context.newPage();
    await page.goto("https://page.test/");
    await page.waitForFunction(() => window.runtime);
    await page.evaluate(() => {
      Object.defineProperty(document, 'hasFocus', { configurable: true, value: () => true });
      workers[0].onmessage({data:{type:'status',event:'connected',features:['page-focus-v1']}});
    });
    const latest = () => page.evaluate(() => workers[0].sent.filter(m=>m.type==='page-visibility').at(-1));
    assert.deepEqual(await latest(), { type: "page-visibility", visible: true, focused: true, browser: family });
    const before = await page.evaluate(() => workers[0].sent.length);
    await page.waitForTimeout(1100);
    assert.ok(await page.evaluate(() => workers[0].sent.length) > before, "producer refreshes while active");
    await page.evaluate(() => {
      Object.defineProperty(document, 'hasFocus', { value: () => false });
      dispatchEvent(new Event('blur'));
    });
    assert.equal((await latest()).focused, false);
    await page.evaluate(() => {
      Object.defineProperty(document, 'hidden', { configurable: true, value: true });
      document.dispatchEvent(new Event('visibilitychange'));
    });
    assert.equal((await latest()).visible, false);
    await page.evaluate(() => runtime.close());
    const closed = await page.evaluate(() => workers[0].sent.length);
    await page.waitForTimeout(1100);
    assert.equal(await page.evaluate(() => workers[0].sent.length), closed);
    await context.close();
  }
  console.log("Negotiated page focus producer: passed");
} finally { await browser.close(); }
