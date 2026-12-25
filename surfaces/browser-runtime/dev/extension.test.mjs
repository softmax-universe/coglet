// The browser runtime in a page of a Chrome extension, in Chromium, against a real
// cogorad: `node dev/extension.test.mjs COGORAD COGORA_ADAPTER`. Run build.sh first.
//
// A proxy stands in for Cloudflare Access: it lets a request through only with its
// cookie, which like Access's names no `SameSite`.
import assert from "node:assert/strict";
import { once } from "node:events";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { serve, USER } from "./server.mjs";
import { demos, store } from "./store.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const [cogorad, adapter] = process.argv.slice(2);
const dir = mkdtempSync(`${tmpdir()}/coglet-extension-`);
const asked = [], answers = []; // What the model was asked, and what it will say.
const provider = createServer(async (from, to) => {
  let body = "";
  for await (const part of from) body += part;
  asked.push(JSON.parse(body).messages);
  to.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content: answers.shift() } }] }));
});
await once(provider.listen(0, "127.0.0.1"), "listening");
writeFileSync(`${dir}/key`, "test-key\n");
const cogora = await serve({
  cogorad, accounts: "http://127.0.0.1:1", // Nobody signs in at softmax.com here.
  chat: { adapter, key: `${dir}/key`, url: `http://127.0.0.1:${provider.address().port}` },
});
const DEMO = `/user/${USER}/demo`, COGENT = `/user/${USER}/cogent`;
await store(cogora.call, COGENT, demos.cogent, { route_targets: [`/user/${USER}/runtimes`] });
assert.ok((await cogora.call("POST", `/v1/coglets${COGENT}:start`)).status < 300);

const upstream = (from) => request(`${cogora.url}${from.url}`, { method: from.method, headers: from.headers });
let expired = false; // Whether Access has forgotten everybody.
const signedIn = (from) => !expired && /\bCF_Authorization=ok\b/.test(from.headers.cookie);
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
function extension(name, more) {
  const root = `${dir}/${name}`;
  mkdirSync(root);
  cpSync(fileURLToPath(new URL("../build/web", import.meta.url)), `${root}/runtime`, { recursive: true });
  for (const name of ["babybear", "chat", "counter"]) {
    cpSync(fileURLToPath(new URL(`../build/${name}.wasm`, import.meta.url)), `${root}/${name}.wasm`);
  }
  writeFileSync(`${root}/manifest.json`, JSON.stringify({
    manifest_version: 3, name, version: "1", host_permissions: ["http://127.0.0.1/*"], permissions: ["offscreen"],
    background: { service_worker: "background.js" },
    content_security_policy: { extension_pages: "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'" }, ...more,
  }));
  writeFileSync(`${root}/background.js`, `self.events = [];
    chrome.runtime.onMessage.addListener(({ happened }) => { if (happened) events.push(happened); });`);
  // As the extension uses it: a page without a window, that others in the extension talk to.
  writeFileSync(`${root}/hidden.html`, `<!doctype html><meta name="cogora" content="${HOST}">
    <meta name="coglets" content="babybear.wasm">
    <p data-coglet-output="babybear"></p><script type="module" src="hidden.js"></script>`);
  writeFileSync(`${root}/hidden.js`, `import { emit, watch } from "./runtime/js/coglet-runtime.js";
    const tell = (happened) => chrome.runtime.sendMessage({ happened });
    watch(tell);
    const shown = document.querySelector("p");
    new MutationObserver(() => tell({ event: "shown", ...JSON.parse(shown.textContent) })).observe(shown, { childList: true });
    chrome.runtime.onMessage.addListener(({ submit }) => {
      if (submit) emit("page.submit", { target: "babybear", text: JSON.stringify(submit) });
    });`);
  for (const [page, meta] of [
    ["page", `<meta name="cogora" content="${HOST}"><meta name="coglets" content="counter.wasm chat.wasm babybear.wasm">`],
    ["bare", `<meta name="cogora" content="${HOST}">`],
    ["wrong", `<meta name="cogora" content="${HOST}"><meta name="coglets" content="${HOST}/babybear.wasm">`],
    ["public", `<meta name="cogora" content="${cogora.publicUrl}"><meta name="coglets" content="babybear.wasm">`],
  ]) writeFileSync(`${root}/${page}.html`, `<!doctype html>${meta}
    <button data-coglet-click="add">Click</button><p data-coglet-output="count"></p>
    <form data-coglet-submit="say"><input><button>Send</button></form><p data-coglet-output="chat"></p>
    ${page === "page" ? "<coglet-babybear always></coglet-babybear>" : ""}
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
async function open(id, name = "page") {
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("page error:", e.message));
  await page.goto(`chrome-extension://${id}/${name}.html`);
  return page;
}
const tryLaunch = (page, name) => cogora.call("POST", `/v1/runtimes/${page.runtime}/coglets`, {
  source: `${DEMO}/${name}`, route_targets: [`/user/${USER}`],
});
async function launch(page, name) {
  const { body, status } = await tryLaunch(page, name);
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
  assert.equal((await happened(page, "disconnected")).reason, "lost");
  await cogora.start();
  const [fresh] = await until(async () => { const r = await runtimes(); return r.length && r; }, "again");
  assert.notEqual(fresh.runtime_id, page.runtime);
  return `stopped in ${took} ms`;
});
await check("a page without a list runs no coglet, and one that lists a server's does not start", async () => {
  const bare = await open(SOFTMAX, "bare");
  bare.runtime = (await happened(bare, "connected")).runtime;
  assert.equal((await tryLaunch(bare, "page-counter")).body.code, "not_packaged");
  await bare.close();
  const wrong = await open(SOFTMAX, "wrong");
  assert.match((await happened(wrong, "failed")).error, /not in this package/);
  await wrong.close();
});
await check("a coglet that differs from the packaged one is refused", async () => {
  page.runtime = await page.evaluate(() => window.events.findLast((e) => e.event === "connected").runtime);
  const wasm = readFileSync(new URL("../build/counter.wasm", import.meta.url));
  const { wasm: _, ...manifest } = demos["page-counter"];
  writeFileSync(new URL("../build/changed.wasm", import.meta.url), Buffer.concat([wasm, Buffer.from([0, 2, 1, 120])])); // An empty section `x`.
  await store(cogora.call, `${DEMO}/changed`, { ...manifest, wasm: "changed.wasm" });
  const { status, body } = await tryLaunch(page, "changed");
  assert.equal(status, 422, JSON.stringify(body));
  assert.equal(body.code, "not_packaged");
  assert.match(body.error, /sha256:[0-9a-f]{64}$/);
  assert.equal((await happened(page, "refused")).code, "not_packaged");
  rmSync(new URL("../build/changed.wasm", import.meta.url));
  await launch(page, "page-counter");
});
await check("closing it ends its runtime", async () => {
  await page.close();
  await until(async () => (await runtimes()).length === 0, "gone");
});
const worker = await until(() => context.serviceWorkers().find((w) => w.url().includes(SOFTMAX)), "the service worker");
/** The next thing that the hidden page tells, which has `what`. */
const told = (what) => until(() => worker.evaluate((what) => {
  const at = self.events.findIndex((e) => what in e || e.event === what);
  return at >= 0 && self.events.splice(0, at + 1).at(-1);
}, what), what);
const submit = (what) => worker.evaluate((submit) => chrome.runtime.sendMessage({ submit }).catch(() => {}), { cogent: COGENT, ...what });
async function face() {
  const { runtime } = await told("connected");
  const { status, body } = await cogora.call("POST", `/v1/runtimes/${runtime}/face`);
  assert.equal(status, 201, JSON.stringify(body));
  return runtime;
}
const hide = () => worker.evaluate(() => chrome.offscreen.createDocument({
  url: "hidden.html", reasons: ["WORKERS"], justification: "runs coglets" }));
await check("the shared Babybear runs in the extension's hidden page and asks the Cogent", async () => {
  await hide();
  await face();
  answers.push("Hello there.");
  const began = performance.now();
  await submit({ text: "Hi", voice: false, time: "now" });
  assert.equal((await told("say")).say, "Hello there.");
  return `answered in ${Math.round(performance.now() - began)} ms`;
});
await check("a task for Chrome comes out, and its result goes back through a new Babybear", async () => {
  answers.push("CHROME_TASK: Say what the lamp costs.");
  await submit({ text: "What does this cost?", voice: true, time: "now", chrome: { tasks: true, facts: { site: "shop.example" } } });
  const { chrome_task: task } = await told("chrome_task");
  assert.equal(task.task, "Say what the lamp costs.");
  assert.match(asked.at(-1)[0].content, /shop\.example/);
  await worker.evaluate(() => chrome.offscreen.closeDocument());
  await until(async () => (await runtimes()).length === 0, "gone");
  await hide();
  await face();
  await submit({ chrome_task_result: { id: task.id, answer: "It costs 41 euros.", voice: true, time: "now" } });
  assert.equal((await told("say")).say, "It costs 41 euros.");
  answers.push("Please check.");
  await submit({ chrome_task_result: { id: "gone", failed: "deadline_exceeded", may_have_acted: true, voice: false, time: "now" } });
  assert.equal((await told("say")).say, "Please check.");
  assert.match(asked.at(-1)[0].content, /may have happened/);
});
await check("a long answer fits", async () => {
  answers.push("word ".repeat(6000));
  await submit({ text: "Tell me a lot", voice: false, time: "now" });
  assert.match((await told("say")).say, /^(word ){3000}.*…$/);
});
await check("a question that cannot be read gets an answer, and the next one works", async () => {
  await submit({ text: "half \ud83d", voice: false, time: "now" });
  assert.match((await told("trouble")).trouble, /could not read/);
  answers.push("Here I am.");
  await submit({ text: "And now?", voice: false, time: "now" });
  assert.equal((await told("say")).say, "Here I am.");
});
await check("once the sign-in is over it says so, and stops", async () => {
  expired = true;
  await submit({ text: "Still there?", voice: false, time: "now" });
  assert.equal((await told("disconnected")).reason, "signed-out");
  await told("signed-out");
  expired = false;
  await new Promise((resolve) => setTimeout(resolve, 2000));
  assert.deepEqual(await runtimes(), []);
  await worker.evaluate(() => chrome.offscreen.closeDocument());
});
await check("on the public host it shows the Cogent that the browser has there", async () => {
  const shown = await open(SOFTMAX, "public");
  await happened(shown, "signed-out");
  const post = (path) => shown.evaluate(async (url) => {
    const response = await fetch(url, { method: "POST", credentials: "include", headers: { "content-type": "application/json" }, body: "null" });
    return { status: response.status, body: await response.json() };
  }, `${cogora.publicUrl}${path}`);
  const made = await post("/v1/connect");
  assert.match(made.body.cogent, /^\/web\//, JSON.stringify(made));
  await shown.reload();
  const { runtime, path } = await happened(shown, "connected");
  assert.ok(path.startsWith(made.body.cogent.replace(/cogent$/, "runtimes/")));
  const launched = await post(`/v1/runtimes/${runtime}/face`);
  assert.equal(launched.status, 201, JSON.stringify(launched));
  await shown.close();
});
await check("another extension is refused, though the same person is signed in", async () => {
  const id = await until(() => context.serviceWorkers().map((w) => w.url().split("/")[2]).find((i) => i !== SOFTMAX), "its id");
  const other = await open(id);
  assert.equal((await happened(other, "refused")).code, "not_allowed");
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
provider.close();
rmSync(dir, { recursive: true, force: true });
process.exit(failed ? 1 : 0);
