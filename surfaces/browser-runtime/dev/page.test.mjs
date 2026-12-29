// What Softmax Connect reports of the page around it (ADR-0079), without a browser or a Cogora:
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
writeFileSync(`${js}/link.js`, `export const openSocket = (cogora, register, { frame, closed }) => {
    globalThis.serverClose = closed;
    globalThis.serverFrame = frame;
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
  const ask = (origin, session = "s1") => listeners.message({ source: frame.contentWindow, origin, data: { cogent: "page?", session } });
  // A page already focused for a minute must not look newly focused when this
  // Mac opens its listener. The router rejects this 60_000 ms age (web.rs).
  now = 61_000;
  ticks[0]();
  assert.equal(told.length, 0, "focus observation without a listener sends nothing");
  ask("https://elsewhere.test");
  assert.equal(told.length, 0);
  ask("https://cogora.test");
  await new Promise((resolve) => setImmediate(resolve));
  const last = () => ({ ...told.at(-1).data });
  assert.equal(told.at(-1).to, "https://cogora.test");
  assert.deepEqual(last(), {
    cogent: "page", session: "s1", visible: true, focused: true, focused_ms: 60_000, icon: "aWNvbg==", name: "Shop",
  });
  // Explicit stop (no session), then start: focus itself has not changed.
  listeners.message({ source: frame.contentWindow, origin: "https://cogora.test", data: { cogent: "page?" } });
  const paused = told.length;
  now = 71_000;
  ticks[0]();
  assert.equal(told.length, paused);
  ask("https://cogora.test", "s2");
  assert.equal(last().focused_ms, 70_000, "stop/start preserves focus age");
  now = 81_000;
  ask("https://cogora.test", "s3");
  assert.equal(last().focused_ms, 80_000, "runtime reconnect preserves focus age");
  assert.ok(!JSON.stringify(told).includes("secret"), "the site only");
  const count = told.length;
  now = 85_000;
  ticks[0]();
  assert.equal(told.length, count, "nothing changed");
  focused = false;
  listeners.blur();
  assert.equal(last().focused, false);
  focused = true;
  listeners.focus();
  assert.equal(last().focused_ms, 0, "it has the focus anew");
  listeners.message({ source: frame.contentWindow, origin: "https://cogora.test", data: { cogent: "page?" } });
  const stopped = told.length;
  focused = false;
  listeners.blur(); ticks[0]();
  assert.equal(told.length, stopped, "last listener loss stops reports");
  now = 90_000;
  focused = true;
  listeners.focus();
  now = 95_000;
  ask("https://cogora.test", "s4");
  assert.equal(last().focused_ms, 5000, "focus acquired without a listener is tracked too");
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
  assert.deepEqual(parent.asked, [], "no listener, no request to the parent");
  workers[0].onmessage({ data: { type: "page-reporting", session: "s1" } });
  assert.deepEqual(parent.asked, [{ cogent: "page?", session: "s1" }]);
  const data = { cogent: "page", session: "s1", site: "https://bank.test", visible: true, focused: true, focused_ms: 10 };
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
  assert.equal(workers[1].sent.length, 0, "reconnect never replays site data");
  workers[1].onmessage({ data: { type: "page-reporting", session: "s2" } });
  messages[0]({ source: parent, origin: "https://shop.test", data });
  assert.equal(workers[1].sent.length, 0, "old interval is fenced");
});

for (const end of ["live", "stop", "disconnect", "restart"]) test(`listener start before reportPage initializes (${end})`, async () => {
  const asked = [], messages = [], workers = [], visibility = [];
  const parent = { postMessage: (data) => asked.push(data) };
  Object.assign(globalThis, {
    parent,
    document: { ...frameDocument, hidden: false, addEventListener: (type, run) => {
      if (type === "visibilitychange") visibility.push(run);
    } },
    addEventListener: (type, run) => type === "message" && messages.push(run),
    Worker: class { sent = []; constructor() { workers.push(this); } postMessage(m) { this.sent.push(m); } terminate() {} },
  });
  const runtime = await import(`${pathToFileURL(`${js}/coglet-runtime.js`)}?early=${end}`);
  const signal = (session) => workers[0].onmessage({ data: { type: "page-reporting", session } });
  signal("early");
  assert.deepEqual(asked, [], "authorization alone does not collect parent metadata");
  if (end === "stop" || end === "disconnect") signal(); // Worker clears on either event.
  if (end === "restart") runtime.reconnect();
  runtime.reportPage();
  const current = workers.at(-1);
  const reply = (session) => messages[0]({ source: parent, origin: "https://shop.test", data: {
    cogent: "page", session, visible: true, focused: true, name: "Shop",
  } });
  if (end === "live") {
    assert.deepEqual(asked, [{ cogent: "page?", session: "early" }], "recover the live instruction");
    assert.deepEqual(current.sent, [], "wait for fresh metadata");
    reply("early");
    assert.equal(current.sent.at(-1).page.site, "https://shop.test");
    assert.equal(current.sent.at(-1).session, "early");
  } else {
    assert.deepEqual(asked, [], "a revoked instruction cannot be recovered");
    reply("early");
    visibility.forEach((run) => run());
    assert.deepEqual(current.sent, [], "no reports from stale metadata");
  }
  current.sent.length = 0;
  current.onmessage({ data: { type: "page-reporting" } });
  visibility.forEach((run) => run());
  assert.deepEqual(current.sent, [], "stop forgets cached facts");
  current.onmessage({ data: { type: "page-reporting", session: "fresh" } });
  reply("early");
  assert.deepEqual(current.sent, [], "late replies stay fenced");
  reply("fresh");
  assert.equal(current.sent.at(-1).session, "fresh");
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
  return (page, session = "s1") => globalThis.self.onmessage({ data: { type: "page", page, session } });
}

const page = { site: "https://shop.test", visible: true, focused: true, focused_at: Date.now() - 5000 };

test("feature advertisement alone never authorizes reporting; start and stop fence stale facts", async () => {
  const say = await worker({ features: ["page-listener-v1"] });
  assert.deepEqual(globalThis.sent, [{ type: "page_reporting_ready" }]);
  globalThis.sent.length = 0;
  say(page);
  assert.deepEqual(globalThis.sent, []);
  globalThis.serverFrame({ type: "page_reporting", session: "s1" });
  say(page);
  const [{ type, site, focused_ms, focused_at, session }] = globalThis.sent;
  assert.deepEqual([type, site, focused_at, session], ["page", "https://shop.test", undefined, "s1"]);
  assert.ok(focused_ms >= 5000);
  globalThis.sent.length = 0;
  globalThis.serverFrame({ type: "page_reporting" });
  say(page);
  assert.deepEqual(globalThis.sent, [], "last listener lost");
  globalThis.serverFrame({ type: "page_reporting", session: "s2" });
  say(page);
  assert.deepEqual(globalThis.sent, [], "stale interval");
  say(page, "s2");
  assert.equal(globalThis.sent.length, 1);
  globalThis.serverClose("signed out");
  globalThis.sent.length = 0;
  say(page, "s2");
  assert.deepEqual(globalThis.sent, [], "disconnect invalidates reporting immediately");
});

for (const features of [undefined, ["page"]]) test(`older Cogora (${features}) is told no new frames`, async () => {
  const say = await worker({ features });
  globalThis.serverFrame({ type: "page_reporting", session: "s1" });
  say(page);
  assert.deepEqual(globalThis.sent, []);
});
