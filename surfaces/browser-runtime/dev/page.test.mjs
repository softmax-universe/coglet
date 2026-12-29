// ADR-0079 fail-closed fallback: no site collection until a privacy-safe handshake exists.
// Real Connect, frame and Worker sources; DOM/network/core stand-ins.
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

// Compare the embedding site's complete observable trace across private intervals.
// A real frame module drives the real embedding script, including its icon API.
for (const early of [false, true]) test(`private listener intervals are invisible to the site (early=${early})`, async () => {
  async function trace(listening) {
    const parentMessages = [], reports = [], icons = [], metadata = [], hostListeners = {}, frameMessages = [], workers = [];
    const parent = { postMessage: (data, origin) => {
      parentMessages.push({ data, origin });
      hostListeners.message({ source: frame.contentWindow, origin: "https://cogora.test", data });
    } };
    const frame = { style: {}, contentWindow: { postMessage: (data) => {
      reports.push(data);
      for (const run of frameMessages) run({ source: parent, origin: "https://shop.test", data });
    } }, remove() {} };
    const hostDocument = {
      currentScript: { src: "https://cogora.test/runtime/js/connect.js" },
      createElement: (tag) => { assert.equal(tag, "iframe", "no canvas or metadata collection"); return frame; },
      querySelector: (selector) => { metadata.push(selector); return null; },
      body: { append() {} }, hidden: false, hasFocus: () => true,
      addEventListener() {},
    };
    runInNewContext(readFileSync(new URL("../web/js/connect.js", import.meta.url), "utf8"), {
      document: hostDocument, URL, location: { href: "https://shop.test/cart?secret" },
      Image: class { constructor() { icons.push("created"); } set src(url) { icons.push(url); } },
      setInterval() { throw new Error("no metadata polling"); },
      addEventListener: (type, run) => { hostListeners[type] = run; },
    });
    Object.assign(globalThis, {
      parent,
      document: { hidden: false, querySelector: () => null, querySelectorAll: () => [], addEventListener() {} },
      addEventListener: (type, run) => { if (type === "message") frameMessages.push(run); },
      Worker: class { sent = []; constructor() { workers.push(this); } postMessage(m) { this.sent.push(m); } terminate() {} },
    });
    const runtime = await import(`${pathToFileURL(`${js}/coglet-runtime.js`)}?early=${early}&listening=${listening}`);
    const signal = (session) => workers.at(-1).onmessage({ data: { type: "page-reporting", session } });
    if (early && listening) signal("private-early");
    runtime.reportPage();
    if (listening) {
      signal("private-first"); signal(); signal("private-second");
    }
    // Unsolicited/late parent replies cannot activate the disabled path either.
    for (const session of [undefined, "private-early", "private-first", "private-second"]) {
      for (const run of frameMessages) run({ source: parent, origin: "https://shop.test", data: {
        cogent: "page", session, visible: true, focused: true, name: "Shop", icon: "aWNvbg==",
      } });
    }
    runtime.reconnect();
    if (listening) { signal("private-reconnected"); signal(); }
    runtime.reportPage();
    // Even the old, now unsupported page? request must not sample or fetch anything.
    hostListeners.message({ source: frame.contentWindow, origin: "https://cogora.test", data: { cogent: "page?", session: "old" } });
    await new Promise((resolve) => setImmediate(resolve));
    return { parentMessages, reports, icons, metadata, sent: workers.flatMap((w) => w.sent) };
  }
  const quiet = await trace(false), active = await trace(true);
  assert.deepEqual(active, quiet, "no listener-dependent messages, intervals or icon requests");
  assert.deepEqual(active, { parentMessages: [], reports: [], icons: [], metadata: [], sent: [] });
});

test("Connect still handles sizing and dismissal without page reporting", () => {
  let receive, removed = false, appended = false;
  const frame = { style: {}, contentWindow: {}, remove() { removed = true; } };
  runInNewContext(readFileSync(new URL("../web/js/connect.js", import.meta.url), "utf8"), {
    URL, document: {
      currentScript: { src: "https://cogora.test/runtime/js/connect.js" },
      createElement: () => frame, body: { append() { appended = true; } },
    },
    addEventListener: (_, run) => { receive = run; },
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

let count = 0;
async function worker(features) {
  globalThis.cogoraSays = { features };
  globalThis.sent = [];
  const posted = [];
  globalThis.fetch = async () => new Response(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0), { headers: { "content-type": "application/wasm" } });
  globalThis.self = {
    location: { href: "http://page.invalid/worker.js?cogora=http://page.invalid", origin: "http://page.invalid" },
    postMessage: (message) => posted.push(message),
  };
  await import(`${pathToFileURL(`${js}/worker.js`)}?${count++}`);
  while (!posted.some(({ event }) => event === "connected")) await new Promise((resolve) => setImmediate(resolve));
  return (session) => globalThis.self.onmessage({ data: { type: "page", session, page: {
    site: "https://shop.test", visible: true, focused: true, focused_at: Date.now(),
  } } });
}

for (const features of [undefined, ["page"], ["page-listener-v1"]]) test(`Worker never declares readiness or reports (${features})`, async () => {
  const say = await worker(features);
  assert.deepEqual(globalThis.sent, [], "capability advertisement does not opt in");
  say("s1");
  globalThis.serverFrame({ type: "page_reporting", session: "s1" });
  say("s1");
  globalThis.serverFrame({ type: "page_reporting" });
  say("s1");
  globalThis.serverFrame({ type: "page_reporting", session: "s2" });
  say("s1"); say("s2");
  globalThis.serverClose("signed out");
  say("s2");
  assert.deepEqual(globalThis.sent, [], "start/stop, stale replies and disconnect all fail closed");
});
