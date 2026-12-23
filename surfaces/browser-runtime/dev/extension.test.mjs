// The browser runtime in a page of a Chrome extension, in Chromium, against a real
// cogorad: `node dev/extension.test.mjs COGORAD`. Run build.sh first.
//
// A proxy stands in for Cloudflare Access: it lets a request through only with its
// cookie, which like Access's names no `SameSite`.
import assert from "node:assert/strict";
import { once } from "node:events";
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { serve, USER } from "./server.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const cogora = await serve({ cogorad: process.argv[2] });
const DEMO = `/user/${USER}/demo`;

const upstream = (from) => request(`${cogora.url}${from.url}`, { method: from.method, headers: from.headers });
const signedIn = (from) => /\bCF_Authorization=ok\b/.test(from.headers.cookie);
let busy = 0; // How many lists of frames to turn away.
const access = createServer((from, to) => {
  if (from.url === "/sign-in") return to.writeHead(200, { "set-cookie": "CF_Authorization=ok; HttpOnly; Path=/" }).end();
  if (!signedIn(from)) return to.writeHead(302, { location: "https://access.invalid/" }).end();
  if (busy && from.url.endsWith("/frames")) return busy--, to.writeHead(503).end();
  const on = upstream(from);
  on.on("response", (answer) => { to.writeHead(answer.statusCode, answer.headers); answer.pipe(to); });
  on.on("error", () => to.destroy());
  to.on("close", () => on.destroy());
  from.pipe(on);
});
const sockets = []; // Whether each was signed in.
access.on("upgrade", (from, socket) => {
  sockets.push(signedIn(from));
  socket.end("HTTP/1.1 302 Found\r\nlocation: https://access.invalid/\r\n\r\n");
});
await once(access.listen(0, "127.0.0.1"), "listening");
const HOST = `http://127.0.0.1:${access.address().port}`;

// The key of the Softmax extension, which gives it the id that Cogora admits.
const KEY = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAuDmNhc51HG8+pbermoAk/GghU+i4i8PVpzoHPmEdlZMTpJZXSw5v4Mt4YkEFUT1tD4EBV9iIN5NeM3LZrJMmov2X+tfhdj+rTFCIudNcGlnK4f0DQYIuYMzuxyR4u2/XeXw8LgDCyjmAc5MRbjp+8czubL+BUeE6Ce94a3QdP0ob7xiwFu3EfX/yxM8CSMCNik0XcZpmfySjDJ614R4xwCc+/6SACPxnPJPk1kaksXc+NyZxUbsGHnw/LAtUNUE0U2wvN/8jqHTZYd+rP5Wte47pqpeLra7UarTqu4CAaix3io0EZmw1EXwGlIK89IVSeuz//IAnfOa9GuWfL3L1RQIDAQAB";
const dir = mkdtempSync(`${tmpdir()}/coglet-extension-`);
function extension(name, more) {
  const root = `${dir}/${name}`;
  mkdirSync(root);
  cpSync(fileURLToPath(new URL("../build/web", import.meta.url)), `${root}/runtime`, { recursive: true });
  writeFileSync(`${root}/manifest.json`, JSON.stringify({
    manifest_version: 3, name, version: "1", host_permissions: ["http://127.0.0.1/*"],
    background: { service_worker: "background.js" },
    content_security_policy: { extension_pages: "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'" }, ...more,
  }));
  writeFileSync(`${root}/background.js`, "");
  writeFileSync(`${root}/page.html`, `<!doctype html><meta name="cogora" content="${HOST}">
    <button data-coglet-click="add">Click</button><p data-coglet-output="count"></p>
    <form data-coglet-submit="say"><input><button>Send</button></form><p data-coglet-output="chat"></p>
    <coglet-babybear always></coglet-babybear>
    <script type="module" src="page.js"></script>`);
  writeFileSync(`${root}/page.js`, `import { watch } from "./runtime/js/coglet-runtime.js";
    import "./runtime/js/babybear.js";
    window.events = []; watch((event) => window.events.push(event));`);
  return root;
}
const roots = [extension("softmax", { key: KEY }), extension("other", {})];
const context = await chromium.launchPersistentContext(`${dir}/profile`, {
  channel: "chromium", headless: true,
  args: [`--disable-extensions-except=${roots}`, `--load-extension=${roots}`],
});

async function until(test, what) {
  for (let i = 0; i < 400; i++) {
    const value = await test();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`timed out: ${what}`);
}
let failed = false;
async function check(name, body) {
  try { console.log(`ok   ${name}: ${await body() ?? ""}`); }
  catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
}
const runtimes = async () => (await cogora.call("GET", "/v1/runtimes")).body.runtimes;
const happened = (page, event) => until(() => page.evaluate((e) => window.events.find((x) => x.event === e), event), event);
const shows = (page, output, text) => until(async () =>
  (await page.locator(`[data-coglet-output=${output}]`).textContent()).startsWith(text), text);
async function open(id) {
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("page error:", e.message));
  await page.goto(`chrome-extension://${id}/page.html`);
  return page;
}
async function launch(page, name) {
  const { body, status } = await cogora.call("POST", `/v1/runtimes/${page.runtime}/coglets`, {
    source: `${DEMO}/${name}`, route_targets: [`/user/${USER}`],
  });
  assert.equal(status, 201, JSON.stringify(body));
}

const SOFTMAX = "cknfnngnbjjibipdknkkbgiknfnjjkep";
let page;
await check("a page of the extension learns that nobody is signed in", async () => {
  const early = await open(SOFTMAX);
  await happened(early, "signed-out");
  await early.close();
});
await check("signed in, it registers as a runtime of its user", async () => {
  const site = await context.newPage();
  await site.goto(`${HOST}/sign-in`);
  await site.close();
  page = await open(SOFTMAX);
  const { runtime, path, owner } = await happened(page, "connected");
  assert.equal(owner, `user:${USER}`);
  Object.assign(page, { runtime, path });
  return path;
});
await check("its Babybear starts", async () => {
  await until(() => page.locator("coglet-babybear #bear").isVisible(), "the bear");
});
await check("coglets run in it, and reach one that Cogora runs", async () => {
  await launch(page, "page-counter");
  await launch(page, "page-chat");
  for (let i = 1; i <= 3; i++) {
    await page.locator("[data-coglet-click=add]").click();
    await shows(page, "count", `${i} clicks`);
  }
  await page.locator("form[data-coglet-submit=say] input").fill(`${DEMO}/echo anyone there?`);
  await page.locator("form[data-coglet-submit=say] button").click();
  await shows(page, "chat", `${DEMO}/echo: echo: anyone there?`);
});
await check("nothing is lost while Cogora is busy", async () => {
  busy = 2;
  await page.locator("form[data-coglet-submit=say] input").fill(`${DEMO}/echo and now?`);
  await page.locator("form[data-coglet-submit=say] button").click();
  await shows(page, "chat", `${DEMO}/echo: echo: and now?`);
  assert.equal(busy, 0);
});
await check("it stays connected past the time that silence is allowed", async () => {
  await new Promise((resolve) => setTimeout(resolve, 50_000));
  assert.equal((await runtimes())[0]?.runtime_id, page.runtime);
});
await check("it registers again when Cogora comes back, which stops without delay", async () => {
  const began = performance.now();
  await cogora.stop();
  const took = Math.round(performance.now() - began);
  assert.ok(took < 5000, `${took} ms`);
  await happened(page, "disconnected");
  await cogora.start();
  const [fresh] = await until(async () => { const r = await runtimes(); return r.length && r; }, "again");
  assert.notEqual(fresh.runtime_id, page.runtime);
  return `stopped in ${took} ms`;
});
await check("closing it ends its runtime", async () => {
  await page.close();
  await until(async () => (await runtimes()).length === 0, "gone");
});
await check("another extension is refused, though the same person is signed in", async () => {
  const id = await until(() => context.serviceWorkers().map((w) => w.url().split("/")[2]).find((i) => i !== SOFTMAX), "its id");
  const other = await open(id);
  assert.equal((await happened(other, "refused")).error, "only pages of this host and of the configured extensions");
  assert.deepEqual(await runtimes(), []);
  await other.close();
});
await check("Chrome still leaves the sign-in out of an extension's WebSocket", async () => {
  // If this fails, a socket would do for extensions too.
  const plain = await open(SOFTMAX);
  await plain.evaluate((url) => new Promise((resolve) => { new WebSocket(url).onclose = resolve; }), `${HOST.replace("http", "ws")}/v1/runtimes/ws`);
  assert.deepEqual(sockets, [false]);
});
await context.close();
await cogora.close();
access.close();
rmSync(dir, { recursive: true, force: true });
process.exit(failed ? 1 : 0);
