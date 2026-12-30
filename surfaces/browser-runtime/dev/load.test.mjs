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
