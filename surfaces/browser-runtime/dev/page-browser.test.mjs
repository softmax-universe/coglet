// Offline Chromium fixture: real Connect embedding script and frame runtime.
// NODE_PATH=/tmp/page-test/node_modules node dev/page-browser.test.mjs
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jR1kAAAAASUVORK5CYII=", "base64");
  async function trace(listening, choice) {
    const context = await browser.newContext();
    const page = await context.newPage();
    const icons = [], errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    await context.route("https://**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.pathname.endsWith(".png")) {
        if (["fetch", "image"].includes(route.request().resourceType())) icons.push(url.href);
        if (url.pathname === "/blocked.png") return route.abort();
        let body = png;
        if (url.pathname === "/invalid.png") body = Buffer.from("not a PNG");
        if (url.pathname === "/oversized.png") body = Buffer.concat([png, Buffer.alloc(8192)]);
        if (url.pathname === "/wide.png") { body = Buffer.from(png); body.writeUInt32BE(129, 16); }
        if (url.pathname === "/animated.png") {
          const chunk = Buffer.alloc(20); chunk.writeUInt32BE(8); chunk.write("acTL", 4);
          body = Buffer.concat([png.subarray(0, 33), chunk, png.subarray(33)]);
        }
        return route.fulfill({ contentType: "image/png", body });
      }
      if (url.hostname === "shop.test") return route.fulfill({ contentType: "text/html", body: `
        <meta name="application-name" content="Shop">${choice === "none" ? "" : '<link rel="icon" href="/icon.png">'}
        <script>window.messages=[];addEventListener('message', e=>messages.push(e.data));</script>
        <script src="https://cogora.test/runtime/js/connect.js" ${choice && choice !== "none" ? `data-icon="/${choice}.png"` : ""}></script>` });
      if (url.pathname.endsWith("connect.html")) return route.fulfill({ contentType: "text/html", body: `
        <script type="module">
          import './js/page-presence.js';
          window.workers=[];
          window.Worker=class {
            constructor(){workers.push(this);this.sent=[];}
            postMessage(m){this.sent.push(m);} terminate(){}
          };
          const runtime=await import('./js/coglet-runtime.js');
          runtime.reportPage(); window.runtime=runtime;
          window.signal=session=>workers.at(-1).onmessage({data:{type:'page-reporting',session}});
        </script>` });
      const name = url.pathname.split("/").at(-1);
      return route.fulfill({ contentType: "text/javascript", body: await readFile(new URL(`../web/js/${name}`, import.meta.url)) });
    });
    await page.goto("https://shop.test/private?not-reported", { waitUntil: "load" });
    const frame = page.frames().find((f) => f.url().includes("connect.html"));
    await frame.waitForFunction(() => window.runtime);
    await page.waitForTimeout(100);
    await frame.waitForFunction((none) => {
      signal("probe"); const m = workers.at(-1).sent.at(-1); signal();
      return m && (none || typeof m.page.icon === "string");
    }, choice === "none");
    if (choice === "none") assert.equal(await frame.evaluate(() => {
      signal("probe"); const m = workers.at(-1).sent.at(-1); signal(); return m.page.icon;
    }), undefined);
    const focusAt = await frame.evaluate(() => {
      signal("probe"); const m = workers.at(-1).sent.at(-1); signal(); return m.page.focused_ms;
    });
    await frame.evaluate((listening) => {
      workers[0].sent=[];
      if (listening) { signal("first"); signal(); signal("second"); }
    }, listening);
    const during = await frame.evaluate(() => workers.flatMap((w) => w.sent));
    if (listening) {
      assert.equal(during.length, 2);
      assert.equal(during[0].page.site, "https://shop.test");
      assert.equal(during[0].page.name, "Shop");
      assert.ok(during[0].page.focused_ms >= focusAt);
      assert.equal("url" in during[0].page, false);
    } else assert.deepEqual(during, [], "no listener means nothing leaves the frame");
    await frame.evaluate(() => { signal(); runtime.reconnect(); });
    await page.evaluate(() => document.querySelector('meta').content = 'Updated');
    await page.waitForTimeout(100);
    assert.deepEqual(await frame.evaluate(() => workers.at(-1).sent), [], "late icon/change after stop and restart stays local");
    const messages = await page.evaluate(() => window.messages);
    assert.deepEqual(errors, []);
    await context.close();
    return { messages, icons };
  }
  for (const choice of [undefined, "chosen", "invalid", "oversized", "wide", "animated", "blocked", "none"]) {
    const active = await trace(true, choice), quiet = await trace(false, choice);
    assert.deepEqual(active, quiet, `identical parent-visible messages and icon requests (${choice})`);
    if (choice === "none") { assert.deepEqual(active.icons, []); continue; }
    assert.ok(active.icons.some((url) => url.endsWith(`/${choice || "icon"}.png`)));
    if (choice === "chosen") assert.ok(!active.icons.some((url) => url.endsWith("/icon.png")), "chosen PNG takes precedence");
    else assert.ok(active.icons.some((url) => url.endsWith("/icon.png")), "favicon fallback");
  }
  console.log("Connect browser presence: passed");
} finally { await browser.close(); }
