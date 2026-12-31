// The page's start of the Worker when the Worker cannot be loaded, without a browser or
// a Cogora:
//
//   node --test dev/load.test.mjs
//
// web/js/coglet-runtime.js is the real one. The page, the Worker and the timers are
// stand-ins, which fire what Chromium does: a plain Event `error` for a script that cannot
// be fetched, and an ErrorEvent for an error that a running Worker did not catch.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

const js = mkdtempSync(`${tmpdir()}/coglet-load-`);
after(() => rmSync(js, { recursive: true, force: true }));
cpSync(new URL("../web/js", import.meta.url), js, { recursive: true });
writeFileSync(`${js}/package.json`, '{"type":"module"}');

/** The timers that are pending. */
let timers;
globalThis.setTimeout = (run, wait) => {
  const timer = { run, wait };
  timers.push(timer);
  return timer;
};
globalThis.clearTimeout = (timer) => { timers = timers.filter((other) => other !== timer); };
Math.random = () => 1; // The whole wait.
console.warn = () => {};
globalThis.addEventListener = () => {};
// Model a top-level runtime page, including the DOM used by page presence.
globalThis.parent = globalThis;
globalThis.location = { protocol: "https:", origin: "https://page.test" };
globalThis.MutationObserver = class { observe() {} };
globalThis.document = { head: {}, hidden: false, hasFocus: () => true,
  querySelector: () => null, querySelectorAll: () => [], addEventListener() {} };
globalThis.ErrorEvent = class extends Event {};

let workers;
globalThis.Worker = class {
  sent = [];
  terminated = false;
  constructor() { workers.push(this); }
  postMessage(message) { this.sent.push(message); }
  terminate() { this.terminated = true; }
  says(data) { this.onmessage({ data }); }
  cannotLoad() { this.onerror(new Event("error")); }
  throws() { this.onerror(new ErrorEvent("error")); }
};

const connected = { type: "status", event: "connected", runtime: "r1", path: "/user/someone/runtimes/tab" };

test("only joinFace joins, a new Worker joins again, and no answer means no other face", async () => {
  const runtime = await page();
  const joins = (worker) => worker.sent.filter(({ type }) => type === "face-join").map(({ kind }) => kind);
  const told = [];
  runtime.watchFace(({ theirs }) => told.push(theirs));
  workers[0].says(connected);
  await Promise.resolve();
  assert.deepEqual([joins(workers[0]), told], [[], [false]]);
  assert.throws(() => runtime.joinFace("mac_app"), /unknown face kind/);
  runtime.joinFace("extension");
  assert.deepEqual([joins(workers[0]), told], [["extension"], [false, undefined]]);
  timers.find(({ wait }) => wait === 5000).run();
  assert.deepEqual(told, [false, undefined, false]);
  workers[0].says({ type: "face", state: { active: false, theirs: true, winner_kind: "mac_app" } });
  workers[0].says({ type: "status", event: "signed-out" });
  assert.deepEqual(told.slice(3), [true, false]);
  runtime.reconnect();
  assert.deepEqual(joins(workers[1]), ["extension"]);
  runtime.leaveFace();
  runtime.joinFace("extension");
  assert.deepEqual(workers[1].sent.slice(-2), [{ type: "face-leave" }, { type: "face-join", kind: "extension" }],
    "leave/rejoin reaches the same Worker, which must renew the connection");
  runtime.leaveFace();
  runtime.reconnect();
  assert.deepEqual(joins(workers[2]), []);
});

let pages = 0;
/** A new page with its runtime. */
async function page() {
  timers = [];
  workers = [];
  const runtime = await import(`${pathToFileURL(`${js}/coglet-runtime.js`)}?${pages++}`);
  const events = [];
  runtime.watch(({ event }) => events.push(event));
  return {
    ...runtime,
    events,
    worker: () => workers.at(-1),
    /** Ends the one pending wait and returns how long it was. */
    waits() {
      assert.equal(timers.length, 1, "one try is pending");
      const { run, wait } = timers.pop();
      run();
      return wait;
    },
  };
}

/** How many Workers there are that nothing has ended. */
const alive = () => workers.filter((worker) => !worker.terminated).length;

test("a Worker that could not load is started again, and watchers get the usual events", async () => {
  const it = await page();
  it.worker().cannotLoad();
  assert.equal(alive(), 0);
  assert.equal(it.waits(), 1000);
  assert.equal(workers.length, 2);
  it.worker().says(connected);
  assert.deepEqual(it.events, ["connected"]);
  const late = [];
  it.watch(({ event }) => late.push(event));
  await Promise.resolve();
  assert.deepEqual(late, ["connected"]);
  it.emit("page.click", { target: "add" });
  assert.equal(it.worker().sent.at(-1).kind, "page.click");
  assert.equal(alive(), 1);
  assert.equal(timers.length, 0);
});

test("the wait grows up to a limit, and starts over once a Worker has loaded", async () => {
  const it = await page();
  const waits = [];
  for (let i = 0; i < 7; i++) {
    it.worker().cannotLoad();
    waits.push(it.waits());
  }
  assert.deepEqual(waits, [1000, 2000, 4000, 8000, 16000, 30000, 30000]);
  it.worker().says(connected);
  it.worker().says({ type: "broken", error: "full" }); // The page starts another one.
  it.worker().cannotLoad();
  assert.equal(it.waits(), 1000);
});

test("an uncaught error of a running Worker does not restart it", async () => {
  const it = await page();
  it.worker().throws(); // Also before it has said anything.
  it.worker().says(connected);
  it.worker().throws();
  assert.equal(workers.length, 1);
  assert.equal(alive(), 1);
  assert.equal(timers.length, 0);
  assert.deepEqual(it.events, ["connected"]);
});

test("reconnect() leaves one Worker and no pending try", async () => {
  const it = await page();
  it.worker().cannotLoad();
  it.reconnect();
  assert.equal(workers.length, 2);
  assert.equal(alive(), 1);
  assert.equal(timers.length, 0);
  workers[0].cannotLoad(); // Too late to count.
  assert.equal(timers.length, 0);
  assert.equal(alive(), 1);
  it.worker().cannotLoad();
  assert.equal(it.waits(), 1000);
});

test("what was asked of a Worker that did not load fails instead of waiting for ever", async () => {
  const it = await page();
  const before = assert.rejects(it.inspect("look", "c1"), /did not load/);
  it.worker().cannotLoad();
  const meanwhile = assert.rejects(it.inspect("look", "c1"), /did not load/);
  it.waits();
  await Promise.all([before, meanwhile]);
});

/** A top-level page of Cogora's own origin, with what an adapter needs. */
async function adapted() {
  const listeners = [];
  const { document } = globalThis;
  globalThis.document = { ...document, querySelector: (s) => s === "meta[name=cogora]" ? { content: "https://page.test" } : null,
    addEventListener: (type, listener) => { if (type === "visibilitychange") listeners.push(listener); } };
  const it = await page();
  return { ...it, document: globalThis.document,
    turns(hidden) { globalThis.document.hidden = hidden; for (const listener of listeners) listener(); },
    done() { globalThis.document = document; } };
}
const outcomes = (worker) => worker.sent.filter(({ type }) => type === "outcome").map(({ outcome }) => outcome);
const shows = (worker) => worker.sent.filter(({ type }) => type === "page-visibility").map(({ visible }) => visible);
const settle = () => new Promise(setImmediate);
const ask = (worker, id, capability, args = {}) =>
  worker.says({ type: "action", action: { id, correlation_id: `c-${id}`, capability, args } });

test("page.describe and page.act go to the registered adapter, bounded, and never throw", async () => {
  const it = await adapted();
  try {
    const first = it.worker();
    ask(first, "none", "page.describe");
    await settle();
    assert.equal(outcomes(first)[0].error.code, "unavailable");
    let described = "é".repeat(7000), answer = async ({ payload_json }) => ({ payload_json });
    assert.equal(it.registerPageAdapter({ describe: async () => ({ text: `a${described}` }), act: (args) => answer(args) }), true);
    const last = async (id, capability, args) => {
      ask(it.worker(), id, capability, args);
      await settle();
      return outcomes(it.worker()).at(-1);
    };
    const cut = await last("long", "page.describe");
    assert.equal(cut.result.text, `a${"é".repeat(6143)}`, "whole characters within 12 KiB");
    assert.deepEqual(await last("act", "page.act", { payload_json: "{}" }),
      { id: "act", correlation_id: "c-act", status: "succeeded", result: { payload_json: "{}" } });
    assert.equal((await last("big", "page.act", { payload_json: "é".repeat(8193) })).error.code, "invalid_argument");
    answer = async () => ({ payload_json: "é".repeat(8193) });
    assert.equal((await last("huge", "page.act", { payload_json: "{}" })).error.code, "resource_exhausted");
    answer = async () => { throw new Error("it broke"); };
    assert.deepEqual((await last("throws", "page.act", { payload_json: "{}" })).error,
      { code: "internal", message: "Error: it broke", retryable: false });
    it.turns(true);
    answer = async () => assert.fail("a hidden page does not act");
    assert.equal((await last("hidden", "page.act", { payload_json: "{}" })).error.code, "unavailable");
    it.turns(false);
    let release;
    answer = () => new Promise((resolve) => { release = resolve; });
    ask(first, "late", "page.act", { payload_json: "{}" });
    await settle();
    it.reconnect();
    release({ payload_json: "{}" });
    await settle();
    assert.ok(!outcomes(first).some(({ id }) => id === "late"));
    assert.deepEqual(outcomes(it.worker()), [], "the new Worker never asked");
    assert.deepEqual(shows(first), [true, false, true]);
    assert.deepEqual(shows(it.worker()), [true], "a new Worker is told again");
  } finally { it.done(); }
});

test("only a top-level page of Cogora's origin registers an adapter", async () => {
  const nobody = { describe: () => ({ text: "" }), act: () => ({ payload_json: "" }) };
  const elsewhere = await page(); // Its Cogora is where its copy of the files is, not at the page.
  assert.equal(elsewhere.registerPageAdapter(nobody), false);
  const it = await adapted();
  try {
    globalThis.parent = {};
    assert.equal(it.registerPageAdapter(nobody), false);
    assert.deepEqual(shows(it.worker()), []);
  } finally { globalThis.parent = globalThis; it.done(); }
});

test("the playground's adapter, and its site coglet after the sign-in is known", async () => {
  const { pageAdapter, serveSite } = await import(pathToFileURL(`${js}/playground/site.js`));
  const did = [];
  const adapter = pageAdapter({ page: () => "the room", act: async (lines) => { did.push(...lines); return ["fly"]; } });
  assert.deepEqual(adapter.describe(), { text: "the room" });
  const lines = ["fly", 7, ...Array(50).fill("hop ball")];
  assert.deepEqual(await adapter.act({ payload_json: JSON.stringify({ lines }) }), { payload_json: '{"did":39,"missed":["fly"]}' });
  assert.equal(did.length, 40);
  await assert.rejects(adapter.act({ payload_json: "{}" }), /list of lines/);

  const launched = [];
  globalThis.fetch = async (url, { method }) => { launched.push(`${method} ${url}`); return new Response(); };
  let listener, knows, account = false;
  serveSite({ watch: (f) => { listener = f; }, begun: new Promise((resolve) => { knows = resolve; }), signedIn: () => account });
  const features = ["page-adapter-v1"];
  listener({ event: "connected", runtime: "old-cogora", features: [] });
  listener({ event: "connected", runtime: "gone", features });
  listener({ event: "disconnected" });
  listener({ event: "connected", runtime: "r1", features });
  await settle();
  assert.deepEqual(launched, [], "not before the sign-in is known");
  account = true;
  knows();
  await settle();
  assert.deepEqual(launched, ["POST /v1/runtimes/r1/page"]);
  listener({ event: "connected", runtime: "r2", features });
  await settle();
  assert.equal(launched.at(-1), "POST /v1/runtimes/r2/page");
  account = false;
  listener({ event: "connected", runtime: "visitor", features });
  await settle();
  assert.equal(launched.length, 2);
});

test("adapter refreshes focus each second only with negotiated support", async () => {
  const it = await adapted();
  const oldSet = globalThis.setInterval, oldClear = globalThis.clearInterval;
  let tick, cleared = 0;
  globalThis.setInterval = (f, ms) => { assert.equal(ms, 1000); tick = f; return 123; };
  globalThis.clearInterval = () => { cleared++; tick = undefined; };
  try {
    it.registerPageAdapter({ describe: () => ({ text: "" }), act: () => ({ payload_json: "" }) });
    it.worker().says({ type: "status", event: "connected", features: ["page-focus-v1"] });
    assert.ok(tick);
    const before = shows(it.worker()).length;
    tick();
    assert.equal(shows(it.worker()).length, before + 1);
    it.worker().says({ type: "status", event: "disconnected" });
    assert.equal(tick, undefined);
    assert.ok(cleared);
  } finally { globalThis.setInterval = oldSet; globalThis.clearInterval = oldClear; it.done(); }
});
