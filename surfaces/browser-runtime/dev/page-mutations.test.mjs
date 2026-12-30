// Offline real-DOM regression for both public-event page collectors.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jR1kAAAAASUVORK5CYII=", "base64");
try {
  for (const mode of ["connect", "chosen", "local"]) {
    const context = await browser.newContext();
    const page = await context.newPage();
    const requests = [], errors = [];
    page.on("pageerror", (error) => errors.push(String(error)));
    await context.route("https://**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.pathname.endsWith(".png")) {
        requests.push(url.href);
        return route.fulfill({ contentType: "image/png", body: png });
      }
      if (url.pathname.endsWith("connect.html")) return route.fulfill({ contentType: "text/html", body: `
        <script>addEventListener('message', e => parent.postMessage({received:e.data}, '*'));</script>` });
      if (url.pathname.endsWith(".js")) return route.fulfill({ contentType: "text/javascript",
        body: await readFile(new URL(`../web/js/${url.pathname.split('/').at(-1)}`, import.meta.url)) });
      return route.fulfill({ contentType: "text/html", body: `
        <meta name="application-name" content="Shop"><link rel="icon" href="/icon.png">
        <script>window.facts=[];addEventListener('message', e => { if(e.data.received) facts.push(e.data.received); });</script>
        ${mode === "local" ? `<script type="module">
          import {localPage} from '/page-local.js';localPage(f => facts.push(f));
        </script>` : `<script src="https://runtime.test/js/connect.js" ${mode === "chosen" ? 'data-icon="/chosen.png"' : ''}></script>`}` });
    });
    await page.goto("https://shop.test/", { waitUntil: "load" });
    await page.waitForFunction(() => facts.at(-1)?.icon);
    const initial = await page.evaluate(() => facts.at(-1));
    let before = requests.length;
    await page.evaluate(() => {
      document.title = "Private changing title";
      document.head.append(Object.assign(document.createElement("style"), { textContent: "body{color:red}" }));
      document.head.append(document.createElement("script"));
    });
    await page.waitForTimeout(100);
    assert.equal(requests.length, before, `${mode}: unrelated head edits do not load icons`);
    await page.evaluate(() => document.querySelector("meta").content = "New shop");
    await page.waitForFunction(() => facts.at(-1)?.name === "New shop");
    assert.equal(requests.length, before, `${mode}: name-only edit reuses icon`);
    assert.equal(await page.evaluate(() => facts.at(-1).icon), initial.icon);
    // Attribute selector changes must remove and restore the published name.
    await page.evaluate(() => document.querySelector("meta").name = "unrelated");
    await page.waitForFunction(() => facts.at(-1)?.name === undefined);
    await page.evaluate(() => document.querySelector("meta").setAttribute("property", "og:site_name"));
    await page.waitForFunction(() => facts.at(-1)?.name === "New shop");
    await page.evaluate(() => document.querySelector("meta").remove());
    await page.waitForFunction(() => facts.at(-1)?.name === undefined);
    await page.evaluate(() => {
      const group = document.createElement("div");
      group.innerHTML = '<meta property="og:site_name" content="Added shop">';
      document.head.append(group);
    });
    await page.waitForFunction(() => facts.at(-1)?.name === "Added shop");
    assert.equal(requests.length, before, `${mode}: metadata insertion/removal reuses icon`);
    await page.evaluate((chosen) => {
      if (chosen) document.querySelector("script[data-icon]").dataset.icon = "/changed.png";
      else document.querySelector("link").href = "/changed.png";
    }, mode === "chosen");
    await page.waitForFunction(() => facts.at(-1)?.icon);
    await page.waitForTimeout(100);
    assert.ok(requests.slice(before).some(url => url.endsWith("/changed.png")), `${mode}: changed icon loaded`);
    before = requests.length;
    await page.evaluate(() => document.querySelector("link").remove());
    await page.waitForTimeout(100);
    if (mode !== "chosen") {
      assert.equal(await page.evaluate(() => facts.at(-1).icon), undefined, `${mode}: removed icon cleared`);
      await page.evaluate(() => {
        const group = document.createElement("div");
        group.innerHTML = '<link rel="icon" href="/added.png">';
        document.head.append(group);
      });
      await page.waitForFunction(() => facts.at(-1)?.icon);
      assert.ok(requests.slice(before).some(url => url.endsWith("/added.png")), `${mode}: nested icon insertion loaded`);
      await page.evaluate(() => document.querySelector("link").rel = "stylesheet");
      await page.waitForFunction(() => !facts.at(-1)?.icon);
      await page.evaluate(() => document.querySelector("link").rel = "icon");
      await page.waitForFunction(() => facts.at(-1)?.icon);
    }
    for (const event of ["focus", "blur", "pageshow", "visibilitychange"]) {
      const count = await page.evaluate(() => facts.length);
      await page.evaluate(event => (event === "visibilitychange" ? document : window).dispatchEvent(new Event(event)), event);
      await page.waitForFunction(count => facts.length > count && facts.at(-1)?.icon, count);
    }
    assert.deepEqual(errors, []);
    await context.close();
  }
  console.log("Page head mutations: passed (Connect, configured PNG, local)");
} finally { await browser.close(); }
