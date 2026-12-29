// What Softmax Connect reports of the page around it (ADR-0077), without a browser or a Cogora:
//
//   node --test dev/page.test.mjs
//
// web/js/connect.js, coglet-runtime.js and worker.js are the real ones. The documents, the
// Worker, the connection and the core are stand-ins.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";

const js = mkdtempSync(`${tmpdir()}/coglet-page-`);
after(() => rmSync(js, { recursive: true, force: true }));
cpSync(new URL("../web/js", import.meta.url), js, { recursive: true });
writeFileSync(`${js}/package.json`, '{"type":"module"}');
writeFileSync(`${js}/core.js`, "export const loadCore = async () => ({ command: () => ({}) });");
writeFileSync(`${js}/link.js`, `export const openSocket = (cogora, register, { frame }) => {
    queueMicrotask(() => frame({ type: "registered", runtime_id: "r1", ...globalThis.cogoraSays }));
    return (message) => globalThis.sent.push(message);
  }, openStream = openSocket, signedOut = () => false;`);

test("the script on a site tells its frame what it is and whether the person is on it", async () => {
  const told = [], listeners = {}, ticks = [];
  let focused = true, now = 1000;
  const frame = { style: {}, contentWindow: { postMessage: (data, to) => told.push({ data, to }) }, remove() {} };
  const icon = { width: 0, getContext: () => ({ drawImage() {} }), toDataURL: () => "data:image/png;base64,aWNvbg==" };
  const document = {
    currentScript: { src: "https://cogora.test/runtime/js/connect.js" },
    createElement: (tag) => (tag === "iframe" ? frame : icon),
    querySelector: (selector) => (selector.includes("og:site_name") ? { content: " Shop " } : null),
    body: { append() {} },
    hidden: false,
    hasFocus: () => focused,
    addEventListener() {},
  };
  runInNewContext(readFileSync(new URL("../web/js/connect.js", import.meta.url), "utf8"), {
    document, URL, location: { href: "https://shop.test/cart?id=secret" },
    Image: class { decode() { return Promise.resolve(); } },
    Date: { now: () => now },
    setTimeout: (run) => run(), setInterval: (run) => ticks.push(run), clearInterval() {},
    addEventListener: (type, run) => { listeners[type] = run; },
  });
  assert.equal(told.length, 0, "nothing before the frame asks");
  const ask = (origin) => listeners.message({ source: frame.contentWindow, origin, data: { cogent: "page?" } });
  ask("https://elsewhere.test");
  assert.equal(told.length, 0);
  ask("https://cogora.test");
  await new Promise((resolve) => setImmediate(resolve));
  const last = () => ({ ...told.at(-1).data });
  assert.equal(told.at(-1).to, "https://cogora.test");
  assert.deepEqual(last(), {
    cogent: "page", visible: true, focused: true, focused_ms: 0, icon: "aWNvbg==", name: "Shop",
  });
  assert.ok(!JSON.stringify(told).includes("secret"), "the site only");
  const count = told.length;
  now = 5000;
  ticks[0]();
  assert.equal(told.length, count, "nothing changed");
  focused = false;
  listeners.blur();
  assert.equal(last().focused, false);
  focused = true;
  listeners.focus();
  assert.equal(last().focused_ms, 0, "it has the focus anew");
});

const parent = { asked: [], postMessage(data) { this.asked.push(data); } };
let workers = [];
const messages = [];
const frameDocument = { hidden: false, querySelector: () => null, querySelectorAll: () => [], addEventListener() {} };

test("the frame takes the site from the browser and hears only the page around it", async () => {
  Object.assign(globalThis, {
    parent, document: frameDocument,
    addEventListener: (type, run) => type === "message" && messages.push(run),
    Worker: class { sent = []; constructor() { workers.push(this); } postMessage(m) { this.sent.push(m); } terminate() {} },
  });
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: {
    userAgent: "Mozilla/5.0 (Macintosh) AppleWebKit Chrome/1 Safari/1", maxTouchPoints: 0,
  } });
  const runtime = await import(pathToFileURL(`${js}/coglet-runtime.js`));
  runtime.reportPage();
  assert.deepEqual(parent.asked, [{ cogent: "page?" }]);
  const data = { cogent: "page", site: "https://bank.test", visible: true, focused: true, focused_ms: 10 };
  messages[0]({ source: {}, origin: "https://other.test", data });
  assert.equal(workers[0].sent.length, 0);
  messages[0]({ source: parent, origin: "https://shop.test", data });
  const { page } = workers[0].sent.at(-1);
  assert.equal(page.site, "https://shop.test");
  assert.equal(page.browser, "chrome");
  assert.equal(page.platform, "mac");
  frameDocument.hidden = true;
  messages[0]({ source: parent, origin: "https://shop.test", data });
  assert.equal(workers[0].sent.at(-1).page.visible, false, "a hidden tab is not seen");
  runtime.reconnect();
  assert.equal(workers[1].sent[0].page.site, "https://shop.test", "a new Worker hears it too");
});

let count = 0;
async function worker(says) {
  globalThis.cogoraSays = says;
  globalThis.sent = [];
  const posted = [];
  globalThis.fetch = async () => new Response(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0), { headers: { "content-type": "application/wasm" } });
  globalThis.self = {
    location: { href: "http://page.invalid/worker.js?cogora=http://page.invalid", origin: "http://page.invalid" },
    postMessage: (message) => posted.push(message),
  };
  await import(`${pathToFileURL(`${js}/worker.js`)}?${count++}`);
  while (!posted.some(({ event }) => event === "connected")) await new Promise((resolve) => setImmediate(resolve));
  return (page) => globalThis.self.onmessage({ data: { type: "page", page } });
}

const page = { site: "https://shop.test", visible: true, focused: true, focused_at: Date.now() - 5000 };

test("the Worker reports to a Cogora that takes pages, and says how long ago the focus came", async () => {
  const say = await worker({ features: ["page"] });
  say(page);
  const [{ type, site, focused_ms, focused_at }] = globalThis.sent;
  assert.deepEqual([type, site, focused_at], ["page", "https://shop.test", undefined]);
  assert.ok(focused_ms >= 5000);
});

test("an older Cogora is told nothing that would end the connection", async () => {
  const say = await worker({});
  say(page);
  assert.deepEqual(globalThis.sent, []);
});
