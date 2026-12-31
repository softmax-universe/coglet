// Real frame and Worker sources with DOM/network/core stand-ins.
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
  globalThis.serverClose = closed; globalThis.serverFrame = frame;
  queueMicrotask(() => frame({ type: "registered", runtime_id: "r1", features: globalThis.features }));
  return (message) => globalThis.sent.push(message);
}, openStream = openSocket, signedOut = () => false;`);
const source = readFileSync(new URL("../web/js/connect.js", import.meta.url), "utf8");

test("Connect publication and icon requests do not depend on private intervals", async () => {
  async function trace(listening) {
    let receive, load, mutate;
    const icons = [], messages = [], events = {};
    const frame = { style: {}, addEventListener: (_, f) => load = f,
      contentWindow: { postMessage: (data) => messages.push(data) }, remove() {} };
    const document = { currentScript: { src: "https://cogora.test/runtime/js/connect.js" },
      hasFocus: () => true, hidden: false, head: {}, body: { append() {} },
      addEventListener: (type, f) => events[type] = f,
      querySelector: (s) => s.startsWith("link") ? { href: "https://shop.test/icon.png" } : { content: "Shop" },
      createElement: (tag) => tag === "iframe" ? frame : {
        getContext: () => ({ drawImage() {} }), toDataURL: () => "data:image/png;base64,cG5n",
      },
    };
    runInNewContext(source, { document, URL, Date: class extends Date { static now() { return 1000; } },
      location: { origin: "https://shop.test" }, navigator: { platform: "MacIntel", userAgent: "Chrome/1" },
      MutationObserver: class { constructor(f) { mutate = f; } observe() {} },
      Image: class { set src(url) { icons.push(url); queueMicrotask(() => this.onload()); } },
      queueMicrotask, setTimeout, clearTimeout, addEventListener: (t, f) => t === "message" ? receive = f : events[t] = f,
    });
    load();
    if (listening) for (const session of ["s1", undefined, "s2"]) receive({ source: frame.contentWindow,
      origin: "https://cogora.test", data: { cogent: "page?", session } });
    events.focus(); mutate();
    await new Promise(setImmediate);
    return JSON.parse(JSON.stringify({ icons, messages }));
  }
  const quiet = await trace(false), active = await trace(true);
  assert.deepEqual(active, quiet);
  assert.equal(active.icons.length, 3);
  assert.equal(active.messages.at(-1).icon, "cG5n");
  assert.equal(JSON.stringify(active).includes("s1"), false);
});

test("frame keeps only current facts, never asks parent, and gates/fences private intervals", async () => {
  let receive, visible;
  globalThis.parent = {};
  globalThis.addEventListener = (_, f) => receive = f;
  globalThis.document = { addEventListener() {} };
  const { pagePresence } = await import(pathToFileURL(`${js}/page-presence.js`));
  const sent = [];
  const doc = { hidden: false, addEventListener: (_, f) => visible = f };
  const p = pagePresence((m) => sent.push(m), doc);
  const focusAt = Date.now() - 10000;
  const facts = (extra = {}, origin = "https://shop.test") => receive({ source: parent, origin,
    data: { cogent: "page", visible: true, focused: true, focused_at: focusAt, site: "https://lie.test/path", ...extra } });
  facts();
  assert.deepEqual(sent, [], "nothing leaves frame without a listener or readiness");
  p.interval("early"); assert.equal(sent.length, 0);
  p.enable();
  const enabledCount = sent.length;
  p.enable();
  assert.equal(sent.length, enabledCount, "enabling twice does not duplicate a report or collector");
  assert.equal(sent.filter((m) => m.type === "page").length, 1);
  assert.equal(sent.at(-1).session, "early", "start before initialization survives");
  assert.equal(sent.at(-1).page.site, "https://shop.test", "origin is browser supplied");
  assert.ok(sent.at(-1).page.focused_ms >= 10000);
  p.interval(); const stopped = sent.length;
  facts({ name: "Late" }); visible();
  assert.equal(sent.length, stopped, "stop discards reported facts and late callbacks cannot report");
  p.interval("second");
  assert.equal(sent.at(-1).page.name, "Late", "latest browser-local facts, not interval history");
  p.reset(); facts(); assert.equal(sent.at(-1).session, "second");
  p.interval("reconnected");
  assert.ok(sent.at(-1).page.focused_ms >= 10000, "reconnect never renews focus age");
  doc.hidden = true; visible(); assert.equal(sent.at(-1).page.visible, false);
});

let count = 0;
async function worker(features) {
  globalThis.features = features; globalThis.sent = [];
  const posted = [];
  globalThis.fetch = async () => new Response(Uint8Array.of(0,97,115,109,1,0,0,0), { headers: { "content-type": "application/wasm" } });
  globalThis.self = { location: { href: "http://page.invalid/worker.js", origin: "http://page.invalid" },
    postMessage: (m) => posted.push(m) };
  await import(`${pathToFileURL(`${js}/worker.js`)}?${count++}`);
  while (!posted.some(({ event }) => event === "connected")) await new Promise(setImmediate);
  return (data) => self.onmessage({ data });
}
for (const features of [undefined, ["page"], ["page-listener-v1"]]) test(`Worker feature/ready/interval fences (${features})`, async () => {
  const say = await worker(features);
  const report = (session) => say({ type: "page", session, page: { site: "https://shop.test" } });
  assert.deepEqual(sent, []);
  serverFrame({ type: "page_reporting", session: "unsolicited" }); report("unsolicited");
  assert.deepEqual(sent, []);
  say({ type: "page-ready" }); say({ type: "page-ready" });
  const supported = features?.includes("page-listener-v1");
  assert.equal(sent.length, supported ? 1 : 0);
  serverFrame({ type: "page_reporting", session: "s1" }); report("s1");
  assert.equal(sent.filter((m) => m.type === "page").length, supported ? 1 : 0);
  serverFrame({ type: "page_reporting" }); report("s1");
  serverFrame({ type: "page_reporting", session: "s2" }); report("s1"); report("s2");
  const before = sent.length;
  serverClose("signed out"); report("s2");
  serverFrame({ type: "page_reporting", session: "late" }); report("late");
  assert.equal(sent.length, before, "no stale reply after disconnect/signout");
});


test("Connect preserves origin-checked sizing and dismissal", () => {
  let receive, removed = false, appended = false;
  const frame = { style: {}, contentWindow: {}, addEventListener() {}, remove() { removed = true; } };
  runInNewContext(source, {
    URL, Date, navigator: {}, MutationObserver: class { observe() {} },
    document: {
      currentScript: { src: "https://cogora.test/runtime/js/connect.js" },
      hasFocus: () => false, addEventListener() {}, head: {},
      createElement: () => frame, body: { append() { appended = true; } },
    },
    addEventListener: (type, run) => { if (type === "message") receive = run; },
  });
  assert.equal(appended, true);
  const message = (origin, data) => receive({ source: frame.contentWindow, origin, data });
  message("https://other.test", { height: 200, cogent: "hidden" });
  assert.equal(removed, false);
  message("https://cogora.test", { height: 200 });
  assert.equal(frame.style.height, "200px");
  message("https://cogora.test", { cogent: "hidden" });
  assert.equal(removed, true);
});

for (const features of [undefined, ["page-adapter-v1"]]) test(`Worker forwards features and tells visibility only where taken (${features})`, async () => {
  const say = await worker(features);
  assert.deepEqual(sent, []);
  say({ type: "page-visibility", visible: true });
  say({ type: "page-visibility", visible: false });
  assert.deepEqual(sent, features ? [true, false].map((visible) => ({ type: "page_visibility", visible })) : []);
  serverFrame({ type: "registered", runtime_id: "r2", features });
  assert.equal(sent.length, features ? 3 : 0, "a registration is told what the page last said");
  const before = sent.length;
  serverClose("lost");
  say({ type: "page-visibility", visible: true });
  assert.equal(sent.length, before);
});

test("Worker forwards Cogora's features with connected", async () => {
  for (const [features, forwarded] of [[["page-adapter-v1"], ["page-adapter-v1"]], [undefined, []]]) {
    globalThis.features = features;
    const posted = [];
    globalThis.self = { location: { href: "http://page.invalid/worker.js", origin: "http://page.invalid" },
      postMessage: (m) => posted.push(m) };
    await import(`${pathToFileURL(`${js}/worker.js`)}?${count++}`);
    while (!posted.some(({ event }) => event === "connected")) await new Promise(setImmediate);
    assert.deepEqual(posted.find(({ event }) => event === "connected").features, forwarded);
  }
});

for (const features of [["page-focus-v1"], ["page-adapter-v1"], []]) test(`focus frames are negotiated (${features})`, async () => {
  const say = await worker(features);
  say({ type: "page-visibility", visible: true, focused: true, browser: "safari" });
  const focus = features.includes("page-focus-v1"), legacy = features.includes("page-adapter-v1");
  assert.deepEqual(sent, focus ? [{ type: "page_visibility", visible: true, focused: true, browser: "safari" }] :
    legacy ? [{ type: "page_visibility", visible: true }] : []);
  say({ type: "page-visibility", visible: false, focused: true, browser: "firefox" });
  if (focus) assert.deepEqual(sent.at(-1), { type: "page_visibility", visible: false, focused: false, browser: "firefox" });
  serverClose("lost");
  const before = sent.length;
  serverFrame({ type: "registered", runtime_id: "new", features });
  assert.equal(sent.length, before, "reconnect cannot replay stale focus facts");
});
