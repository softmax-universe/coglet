// Offline Chromium: top-level runtime uses the same presence and Worker path.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  const root = new URL("../", import.meta.url);
  const home = await readFile(new URL("pages/home.html", root), "utf8");
  const logo = /<img src="(data:image\/png;base64,[^"]+)"/.exec(home)[1];
  const html = (await readFile(new URL("pages/playground.html", root), "utf8"))
    .replaceAll('"LOGO"', `"${logo}"`)
    .replace('<script type="module" src="/runtime/js/playground.js"></script>', `<script type="module">
      window.workers=[];
      window.Worker=class {
        constructor(){workers.push(this);this.sent=[];}
        postMessage(m){this.sent.push(m);} terminate(){}
      };
      window.runtime=await import('/runtime/js/coglet-runtime.js');
      window.signal=session=>workers.at(-1).onmessage({data:{type:'page-reporting',session}});
    </script>`);
  for (const listening of [false, true]) {
    const context = await browser.newContext();
    const page = await context.newPage(), errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    await context.route("https://**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.pathname.startsWith("/runtime/js/")) return route.fulfill({ contentType: "text/javascript",
        body: await readFile(new URL(`web/js/${url.pathname.split('/').at(-1)}`, root)) });
      return route.fulfill({ contentType: "text/html", body: html });
    });
    await page.goto("https://page.test/private?never-reported");
    await page.waitForFunction(() => window.runtime);
    await page.waitForTimeout(100);
    assert.deepEqual(await page.evaluate(() => workers[0].sent), [{ type: "page-ready" }]);
    // The page really has a decodable favicon, not merely a link to a missing file.
    assert.equal(await page.evaluate(async () => {
      const image = new Image(); image.src = document.querySelector('link[rel=icon]').href;
      await image.decode(); return image.naturalWidth > 0;
    }), true);
    if (listening) {
      await page.evaluate(() => signal("first"));
      const first = await page.evaluate(() => workers[0].sent.at(-1));
      assert.equal(first.page.site, "https://page.test");
      assert.equal(first.page.name, "Softmax Cogent");
      assert.ok(first.page.icon);
      const png = Buffer.from(first.page.icon, "base64");
      assert.ok(png.length <= 8192);
      assert.equal(png.readUInt32BE(16), 64); assert.equal(png.readUInt32BE(20), 64);
      assert.equal(JSON.stringify(first).includes("private"), false);
      assert.equal("title" in first.page, false);
      await page.waitForTimeout(30);
      await page.evaluate(() => { dispatchEvent(new Event('blur')); signal(); signal('second'); });
      const second = await page.evaluate(() => workers[0].sent.at(-1));
      assert.ok(second.page.focused_ms >= first.page.focused_ms);
    }
    // Use the actual focus/visibility event handlers, with deterministic browser facts.
    await page.evaluate(() => {
      Object.defineProperty(document, 'hasFocus', { configurable: true, value: () => false });
      Object.defineProperty(document, 'hidden', { configurable: true, value: true });
      dispatchEvent(new Event('blur')); document.dispatchEvent(new Event('visibilitychange'));
    });
    if (listening) {
      const latest = await page.evaluate(() => workers[0].sent.at(-1));
      assert.equal(latest.page.focused, false); assert.equal(latest.page.visible, false);
      await page.evaluate(() => {
        Object.defineProperty(document, 'hasFocus', { value: () => true });
        Object.defineProperty(document, 'hidden', { value: false });
        dispatchEvent(new Event('focus'));
      });
      const latestFocus = await page.evaluate(() => workers[0].sent.at(-1));
      assert.equal(latestFocus.page.focused, true); assert.equal(latestFocus.page.visible, true);
      assert.ok(latestFocus.page.focused_ms < 1000);
    } else assert.deepEqual(await page.evaluate(() => workers[0].sent), [{ type: "page-ready" }]);
    await page.evaluate(() => { signal(); runtime.reconnect(); });
    await page.waitForTimeout(100);
    assert.deepEqual(await page.evaluate(() => workers.at(-1).sent), []);
    await page.evaluate(() => workers.at(-1).onmessage({data:{type:'status',event:'connected'}}));
    assert.deepEqual(await page.evaluate(() => workers.at(-1).sent), [{ type: "page-ready" }]);
    assert.deepEqual(errors, []);
    await context.close();
  }
  console.log("Top-level browser presence: passed");
} finally { await browser.close(); }
