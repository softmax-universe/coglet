// Real Babybear, Connect and playground with optional web storage denied.
// NODE_PATH=/tmp/room-test/node_modules node dev/storage.test.mjs
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const base = new URL("../", import.meta.url);
const runtime = `
  export const cogora = location.origin, check = () => {}, reconnect = () => {};
  export const leaveFace = () => {}, joinFace = () => {}, watchFace = () => {}; export const watchConnect = () => () => {}, watchAppearance = () => () => {};
  export const registerPageAdapter = () => false;
  export function watch(tell) {
    window.watched = (window.watched ?? 0) + 1;
    setTimeout(() => tell({event: 'connected', runtime: 'tab', path: '/user/test/runtimes/tab'}));
    return () => {};
  }
  window.requests = [];
  export function emit(kind, payload) {
    if (kind !== 'page.submit') return;
    const turn = JSON.parse(payload.text);
    window.requests.push(turn);
    if (turn.recall || turn.keep) return;
    document.querySelector('coglet-babybear').textContent = JSON.stringify({say: 'A typed answer.'});
  }
`;
const server = createServer(async (req, res) => {
  const end = (type, body) => res.writeHead(200, { "content-type": type }).end(body);
  if (req.url === "/empty") return end("text/html", "<!doctype html><title>Voice fixture</title>");
  if (req.url === "/connect") return end("text/html", '<iframe src="/runtime/connect.html" width="400" height="600"></iframe>');
  if (req.url === "/bear") return end("text/html", '<coglet-babybear always></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>');
  if (req.url.startsWith("/v1/connect")) return end("application/json", JSON.stringify({ state: "visitor", cogent: "/user/test/cogent" }));
  if (req.url === "/v1/runtimes/tab/coglets") return end("application/json", '{"coglet_id":"face"}');
  if (req.url === "/runtime/js/coglet-runtime.js") return end("text/javascript", runtime);
  if (req.url === "/runtime/js/babybear/expressions.js") return end("text/javascript", `export default ${await readFile(new URL("../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", import.meta.url), "utf8")}`);
  if (req.url === "/v1/runtimes/speak") return res.writeHead(204).end();
  if (req.url.startsWith("/v1/")) return res.writeHead(404).end();
  try {
    const path = req.url === "/" ? "pages/playground.html" : req.url.replace(/^\/runtime\//, "web/");
    end(req.url.endsWith(".js") ? "text/javascript" : "text/html", await readFile(new URL(path, base)));
  } catch { res.writeHead(404).end(); }
}).listen(0, "127.0.0.1");
await new Promise(resolve => server.once("listening", resolve));
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  for (const how of ["getter", "methods"]) {
    for (const path of ["/bear", "/connect", "/#adopted"]) {
      const context = await browser.newContext({ reducedMotion: "reduce" });
      try {
        await context.addInitScript((how) => {
          for (const name of ["localStorage", "sessionStorage"]) {
            const denied = () => { throw new DOMException("Storage denied", "SecurityError"); };
            if (how === "getter") Object.defineProperty(window, name, { get: denied });
            else for (const method of ["getItem", "setItem", "removeItem"]) Object.defineProperty(window[name], method, { value: denied });
          }
          window.chrome = { runtime: { connect: () => ({ onDisconnect: { addListener() {} }, onMessage: { addListener(tell) { setTimeout(() => tell({ running: false })); } } }) } };
        }, how);
        const page = await context.newPage(), errors = [];
        page.on("pageerror", e => errors.push(e.message));
        await page.goto(`http://127.0.0.1:${server.address().port}${path}`);
        const surface = path === "/connect" ? page.frameLocator("iframe") : page;
        const bear = surface.locator("coglet-babybear");
        if (path === "/connect") {
          await bear.locator("#bubble").filter({ hasText: "you can adopt me" }).waitFor({ timeout: 5000 });
        } else if (path.startsWith("/#")) {
          await page.waitForFunction(() => document.body.classList.contains("ready"), { timeout: 5000 });
          await page.locator("#lamp").click(); // Saves the changed world.
        }
        assert.ok(await bear.evaluate(async () => {
          for (let i = 0; i < 100 && !window.watched; i++) await new Promise(resolve => setTimeout(resolve, 20));
          return window.watched > 0;
        }), "connection setup reaches runtime watching");
        await bear.evaluate(b => b.talk());
        await bear.locator("input").fill("Hello?");
        await bear.locator("input").press("Enter");
        await bear.locator("#bubble").filter({ hasText: "A typed answer." }).waitFor({ timeout: 5000 });
        if (path === "/bear") {
          const audio = await context.newPage();
          await audio.goto(`http://127.0.0.1:${server.address().port}/empty`);
          await audio.evaluate(async () => {
            const Native = AudioContext;
            window.rates = [];
            window.AudioContext = class extends Native {
              constructor(options) { super(options); window.rates.push(options.sampleRate); }
            };
            const voice = await import("/runtime/js/babybear/aloud.js");
            await voice.offer();
            voice.warm();
          });
          assert.deepEqual(await audio.evaluate(() => window.rates), [24000], "blocked rate read uses the existing default");
          await audio.close();
          assert.equal(await bear.locator("#sound").getAttribute("aria-pressed"), "true", "default stays aloud");
          await bear.locator("#sound").dispatchEvent("click");
          assert.equal(await bear.locator("#sound").getAttribute("aria-pressed"), "false");
        }
        assert.deepEqual(errors, []);
        console.log(`ok: ${path} with throwing storage ${how}`);
      } finally { await context.close(); }
    }
  }
} finally { await browser.close(); server.closeAllConnections(); server.close(); }
