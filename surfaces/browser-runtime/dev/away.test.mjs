// Offline room acceptance with real markup, Babybear and World. The runtime seam
// reports non-delivery and a page-only answer; Rust guest tests prove that transition.
// NODE_PATH=/tmp/room-test/node_modules node dev/away.test.mjs
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const base = new URL("../", import.meta.url);
const runtime = `
  export const cogora = location.origin, check = () => {}, reconnect = () => {};
  export const leaveFace = () => {}, joinFace = () => {}, watchFace = () => {}; export const watchConnect = () => () => {}, watchAppearance = () => () => {};
  const listeners = [];
  export const registerPageAdapter = () => false;
  export function watch(tell) {
    listeners.push(tell);
    setTimeout(() => tell({event: 'connected', runtime: 'tab', path: '/user/test/runtimes/tab'}));
    return () => {};
  }
  window.requests = [];
  export function emit(kind, payload) {
    if (kind !== 'page.submit') return;
    const turn = JSON.parse(payload.text);
    window.requests.push(turn);
    if (turn.recall || turn.keep) return;
    const bear = document.querySelector('coglet-babybear');
    bear.textContent = JSON.stringify(window.modelFails
      ? {trouble: 'My model is unavailable. You can still use the page controls and suggestion buttons.'}
      : {say: 'Your Cogent is away; I am answering without its memory. Snow!', do: ['weather snow']});
  }
`;
const server = createServer(async (req, res) => {
  const end = (type, body) => res.writeHead(200, { "content-type": type }).end(body);
  if (req.url.startsWith("/v1/connect")) return end("application/json", JSON.stringify({ state: "account", cogent: "/user/test/cogent" }));
  if (req.url === "/v1/runtimes/tab/coglets") return end("application/json", '{"coglet_id":"face"}');
  if (req.url === "/runtime/js/coglet-runtime.js") return end("text/javascript", runtime);
  if (req.url === "/runtime/js/babybear/expressions.js") return end("text/javascript", `export default ${await readFile(new URL("../../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", import.meta.url), "utf8")}`);
  if (req.url.startsWith("/v1/")) return res.writeHead(404).end();
  try {
    const path = req.url === "/" ? "pages/playground.html" : req.url.replace(/^\/runtime\//, "web/");
    end(req.url.endsWith(".js") ? "text/javascript" : "text/html", await readFile(new URL(path, base)));
  } catch { res.writeHead(404).end(); }
}).listen(0, "127.0.0.1");
await new Promise(resolve => server.once("listening", resolve));
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  await page.addInitScript(() => {
    window.chrome = { runtime: { connect: () => ({ onDisconnect: { addListener() {} }, onMessage: { addListener(tell) { setTimeout(() => tell({ running: false })); } } }) } };
  });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  const bear = page.locator("coglet-babybear");
  await page.waitForFunction(() => document.body.classList.contains("ready"));
  await page.waitForFunction(() => window.requests?.some(r => r.recall));
  await bear.evaluate(b => b.ask("make it snow"));
  await page.waitForFunction(() => document.querySelector("#world").dataset.weather === "snow");
  await bear.locator("#bubble").filter({ hasText: "without its memory" }).waitFor();
  assert.equal(await page.evaluate(() => window.requests.at(-1).cogent), "/user/test/cogent");
  await page.evaluate(() => { window.modelFails = true; });
  await bear.evaluate(b => b.ask("hello"));
  await bear.locator("#bubble").filter({ hasText: "page controls" }).waitFor();
  // Direct controls and all three suggestions must not submit model questions.
  const before = await page.evaluate(() => window.requests.length);
  await page.locator("#lamp").click();
  await page.locator('[data-actions="weather snow"]').click();
  await page.locator('[data-actions="wear star"]').click();
  await page.waitForFunction(() => document.body.classList.contains("hatted"));
  await page.locator('[data-actions^="move star"]').click();
  await page.waitForFunction(() => !document.body.classList.contains("hatted"));
  assert.equal(await page.evaluate(() => window.requests.length), before);
  assert.deepEqual(errors, []);
  console.log("ok: unreachable room answer acts; model failure leaves controls and suggestions working");
} finally { await browser.close(); server.closeAllConnections(); server.close(); }
