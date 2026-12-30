// Offline Chromium: real embedding script, empty frame, collector, runtime,
// Worker. Account service, Wasm core and router transport stand in.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  for (const state of ["nobody", "visitor", "account"]) {
    const context = await browser.newContext();
    await context.addInitScript(() => {
      window.parentMessages = [];
      addEventListener('message', e => parentMessages.push(e.data));
    });
    const page = await context.newPage();
    const requests = [], errors = [], sent = [];
    let closed = false;
    page.on("pageerror", (e) => errors.push(String(e)));
    page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    page.on("worker", (worker) => worker.on("close", () => { closed = true; }));
    await context.route("https://**/*", async (route) => {
      const request = route.request(), url = new URL(request.url());
      if (url.pathname === "/fixture-send") { sent.push(request.postDataJSON()); return route.fulfill({ body: "" }); }
      requests.push([request.method(), url.pathname]);
      if (url.pathname.endsWith("/link.js")) return route.fulfill({ contentType: "text/javascript", body: `
        export const signedOut = () => false;
        export function openSocket(url, register, {frame}) {
          const send = m => fetch('/fixture-send', {method:'POST',body:JSON.stringify(m)});
          self.fixtureFrame = frame;
          queueMicrotask(() => { send(register); frame({type:'registered',runtime_id:'r1',features:['page-listener-v1','face-arbitration-v1']}); });
          send.end = () => {};
          return send;
        }
        export const openStream = openSocket;` });
      if (url.hostname === "shop.test") return route.fulfill({ contentType: "text/html",
        headers: { "content-security-policy": "default-src 'none'; script-src https://cogora.test; frame-src https://cogora.test" },
        body: `<meta name="application-name" content="Shop"><p>Private page content</p>
          <script src="https://cogora.test/runtime/js/connect.js" data-presence-only data-look></script>` });
      if (url.pathname === "/v1/connect") return route.fulfill({ json: { state } });
      if (url.pathname === "/v1/runtimes") return route.fulfill({ json: { runtimes: [{ runtime_id: "r1" }] } });
      if (url.pathname.endsWith("/core.wasm")) return route.fulfill({ contentType: "application/wasm", body: Buffer.from([0,97,115,109,1,0,0,0]) });
      if (url.pathname.endsWith("/core.js")) return route.fulfill({ contentType: "text/javascript", body: "export const loadCore=async()=>({command:()=>({})});" });
      const relative = url.pathname.replace(/^\/runtime\//, "");
      return route.fulfill({ contentType: relative.endsWith(".html") ? "text/html" : "text/javascript",
        body: await readFile(new URL(`../web/${relative}`, import.meta.url)) });
    });
    await page.goto("https://shop.test/private", { waitUntil: "load" });
    const frame = page.frames().find((f) => f.url().endsWith("presence.html"));
    assert.ok(frame);
    await frame.waitForLoadState("load");
    const box = await page.locator("iframe").boundingBox();
    assert.equal(box.width, 0); assert.equal(box.height, 0);
    assert.equal(await page.locator("iframe").getAttribute("tabindex"), "-1");
    assert.equal(await page.locator("iframe").getAttribute("aria-hidden"), "true");
    assert.equal(await frame.locator("body").innerText(), "");
    assert.equal(await frame.evaluate(() => document.hidden), false, "zero area does not hide the frame document");
    if (state === "account") {
      for (let i = 0; i < 100 && !sent.some((m) => m.type === "page_reporting_ready"); i++) await page.waitForTimeout(20);
      assert.ok(sent.some(m => m.type === "page_reporting_ready"));
      assert.ok(!sent.some(m => m.type === "page"), "no report before a private interval");
      const worker = page.workers()[0];
      await worker.evaluate(() => fixtureFrame({ type: "page_reporting", session: "first" }));
      for (let i = 0; i < 100 && !sent.some((m) => m.type === "page"); i++) await page.waitForTimeout(20);
      const report = sent.find((m) => m.type === "page");
      assert.ok(report, `signed-in empty embed reports through the real Worker: ${JSON.stringify({ sent, requests, errors })}`);
      assert.equal(report.site, "https://shop.test"); assert.equal(report.name, "Shop");
      assert.equal(report.visible, true); assert.equal(report.focused, true);
      assert.equal(JSON.stringify(sent).includes("Private page content"), false);
      await page.evaluate(() => { Object.defineProperty(document, 'hasFocus', { value: () => false }); dispatchEvent(new Event('blur')); });
      for (let i = 0; i < 100 && sent.at(-1).focused !== false; i++) await page.waitForTimeout(20);
      assert.equal(sent.at(-1).focused, false);
      await page.evaluate(() => { Object.defineProperty(document, 'hidden', { value: true }); document.dispatchEvent(new Event('visibilitychange')); });
      for (let i = 0; i < 100 && sent.at(-1).visible !== false; i++) await page.waitForTimeout(20);
      assert.equal(sent.at(-1).visible, false);
      await worker.evaluate(() => fixtureFrame({ type: "page_reporting" }));
      await page.waitForTimeout(50);
      const stopped = sent.length;
      await page.evaluate(() => dispatchEvent(new Event('focus')));
      await page.waitForTimeout(50); assert.equal(sent.length, stopped, "listener stop fences reports");
      await worker.evaluate(() => fixtureFrame({ type: "page_reporting", session: "second" }));
      for (let i = 0; i < 100 && sent.at(-1).session !== "second"; i++) await page.waitForTimeout(20);
      assert.equal(sent.at(-1).session, "second");
      assert.deepEqual(await page.evaluate(() => parentMessages), [], "no sign-in/listener signal to site");
      await page.goto("about:blank");
      for (let i = 0; i < 100 && !closed; i++) await page.waitForTimeout(20);
      assert.equal(closed, true, "leaving closes the runtime Worker");
    } else {
      await page.waitForTimeout(100);
      assert.deepEqual(sent, []);
      assert.deepEqual(await page.evaluate(() => parentMessages), [], "same silence when signed out");
      assert.ok(!requests.some(([, p]) => /worker|core\.wasm|coglet-runtime/.test(p)), "signed-out/visitor loads no runtime");
    }
    assert.ok(!sent.some((m) => m.type.startsWith("face_")), "a frame without pixels never joins the faces");
    assert.ok(requests.every(([method]) => method === "GET"), "never creates session or Cogent");
    assert.ok(!requests.some(([, p]) => /babybear|look\.js|softmax-app|audio/.test(p)), "no visible-bear or look dependencies");
    assert.deepEqual(errors, []);
    await context.close();
  }
  console.log("Presence-only strict-CSP browser fixture: passed");
} finally { await browser.close(); }
