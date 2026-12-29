// Graph lifecycle without a router, browser, or compiled coglets:
// node --test dev/graph-lifecycle.test.mjs
// Real graph.js and graph-worker.js; only core/WASI and the browser Worker API
// are stand-ins. Thread-backed cases can really wedge graph.open off the page.
import assert from "node:assert/strict";
import { readFileSync, mkdtempSync, writeFileSync, cpSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { Worker as Thread } from "node:worker_threads";
import { pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";
import { after, test } from "node:test";

const dir = mkdtempSync(`${tmpdir()}/graph-lifecycle-`);
after(() => rmSync(dir, { recursive: true, force: true }));
cpSync(new URL("../web/js/graph-worker.js", import.meta.url), `${dir}/graph-worker.js`);
writeFileSync(`${dir}/package.json`, '{"type":"module"}');
writeFileSync(`${dir}/wasi.js`, 'export const hex = () => "00";');
writeFileSync(`${dir}/core.js`, `
export async function loadCore() {
  if (globalThis.mode === "instantiate") {
    self.postMessage({ phase: "instantiate" });
    await new Promise(() => {});
  }
  return { wasi: { folder: () => "graph" }, command(request) {
    if (request.op === "graph.open") {
      self.postMessage({ phase: "open" });
      if (globalThis.mode === "stuck") while (true) {}
      if (globalThis.mode === "failure") throw new Error("open failed");
    }
    if (request.op === "graph.poll") return {
      calls: [], message: { from: "/test", kind: "answer", body: {} }
    };
  } };
}`);
writeFileSync(`${dir}/thread.mjs`, `
import { parentPort, workerData } from "node:worker_threads";
globalThis.mode = workerData;
globalThis.self = { postMessage: data => parentPort.postMessage(data) };
let release;
globalThis.fetch = async () => {
  self.postMessage({ phase: "fetch" });
  if (mode === "fetch" || mode === "delay") await new Promise(r => release = r);
  return new Response(Uint8Array.of(0,97,115,109,1,0,0,0), {
    headers: { "content-type": "application/wasm" }
  });
};
await import("./graph-worker.js");
parentPort.on("message", data => {
  if (data.release) release();
  else self.onmessage({ data });
});
`);
const source = readFileSync(new URL("../web/js/graph.js", import.meta.url), "utf8")
  .replaceAll("export ", "")
  .replaceAll("import.meta.url", JSON.stringify(import.meta.url)) + "\nglobalThis.openGraph = openGraph;";

function harness(mode = "silent") {
  const timers = new Map(), workers = [], listeners = new Set();
  let clock = 0, sequence = 0;
  class Worker {
    constructor() {
      workers.push(this);
      this.sent = [];
      this.events = [];
      this.terminated = 0;
      if (mode !== "silent") {
        this.thread = new Thread(pathToFileURL(`${dir}/thread.mjs`), { workerData: mode });
        this.thread.on("message", data => { this.events.push(data); this.emit(data); });
        this.thread.on("error", error => this.onerror?.({ message: error.message }));
      }
    }
    emit(data) { this.onmessage?.({ data }); }
    postMessage(data) { this.sent.push(data); this.thread?.postMessage(data); }
    terminate() { this.terminated++; this.stopped = this.thread?.terminate(); }
  }
  const context = { Worker, URL, Promise, Error,
    setTimeout(go, wait) { const id = ++sequence; timers.set(id, { go, at: clock + wait }); return id; },
    clearTimeout(id) { timers.delete(id); },
  };
  runInNewContext(source, context);
  const graph = context.openGraph({ wasm: new Uint8Array(), members: [] });
  const worker = workers[0];
  const controller = new AbortController();
  const signal = {
    get aborted() { return controller.signal.aborted; },
    get reason() { return controller.signal.reason; },
    addEventListener(type, listener) { listeners.add(listener); controller.signal.addEventListener(type, listener); },
    removeEventListener(type, listener) { listeners.delete(listener); controller.signal.removeEventListener(type, listener); },
  };
  const run = (answers = async () => ({})) => graph.run({ to: "/test", kind: "ask", body: {} }, answers, signal);
  const advance = (ms) => {
    clock += ms;
    for (const [id, timer] of [...timers]) if (timer.at <= clock) { timers.delete(id); timer.go(); }
  };
  const clean = () => {
    assert.equal(worker.terminated, 1);
    assert.equal(worker.onmessage, null);
    assert.equal(worker.onerror, null);
    assert.equal(timers.size, 0);
    assert.equal(listeners.size, 0);
  };
  const until = async (predicate) => {
    for (let i = 0; !predicate(); i++) {
      assert(i < 200, "Worker did not reach test phase");
      await new Promise(resolve => setTimeout(resolve, 5));
    }
  };
  return { graph, worker, timers, listeners, controller, run, advance, clean, until };
}

test("a Worker that never acknowledges open expires and retains its rejection for run", async () => {
  const h = harness();
  assert.equal(h.worker.sent.length, 1);
  h.advance(29_999);
  assert.equal(h.worker.terminated, 0);
  h.advance(1);
  await assert.rejects(h.run(), /too long to start/);
  assert.equal(h.worker.sent.length, 1, "no send to an ended Worker");
  h.clean();
});

for (const [mode, phase] of [["fetch", "fetch"], ["instantiate", "instantiate"], ["stuck", "open"]]) {
  test(`startup deadline covers held ${mode} before the first poll`, async (t) => {
    const h = harness(mode);
    t.after(async () => { h.graph.close(); await h.worker.stopped; });
    const pending = h.run();
    await h.until(() => h.worker.events.some(e => e.phase === phase));
    assert(!h.worker.events.some(e => e.begin || e.opened));
    h.advance(30_000);
    await assert.rejects(pending, /too long to start/);
    h.clean();
  });
}

test("delayed initialization acknowledges success before run and leaves pre-opened idle graphs alive", async (t) => {
  const h = harness("delay");
  t.after(async () => { h.graph.close(); await h.worker.stopped; });
  await h.until(() => h.worker.events.some(e => e.phase === "fetch"));
  h.advance(20_000);
  h.worker.postMessage({ release: true });
  await h.until(() => h.worker.events.some(e => e.opened));
  assert.equal(h.timers.size, 0);
  h.advance(300_000);
  assert.equal(h.worker.terminated, 0);
  const result = await h.run();
  assert.equal(result.kind, "answer");
  assert(h.worker.events.findIndex(e => e.opened) < h.worker.events.findIndex(e => e.begin));
  h.clean();
});

test("run submitted during delayed startup succeeds after acknowledgement", async (t) => {
  const h = harness("delay");
  t.after(async () => { h.graph.close(); await h.worker.stopped; });
  const pending = h.run();
  await h.until(() => h.worker.events.some(e => e.phase === "fetch"));
  h.advance(20_000);
  h.worker.postMessage({ release: true });
  assert.equal((await pending).kind, "answer");
  h.clean();
});

for (const action of ["close", "abort", "already-aborted"]) {
  test(`${action} during startup cleans up and cannot later succeed`, async () => {
    const h = harness();
    const late = h.worker.onmessage;
    if (action === "already-aborted") h.controller.abort(new Error("stopped"));
    const pending = h.run();
    if (action === "close") h.graph.close();
    else h.controller.abort(new Error("stopped"));
    await assert.rejects(pending, action === "close" ? /closed/ : /stopped/);
    late({ data: { opened: true, begin: true, message: { kind: "answer" } } });
    h.advance(60_000);
    h.clean();
  });
}

test("late events after timeout cannot revive the graph, invoke calls or install timers", async () => {
  const h = harness();
  let calls = 0;
  const pending = h.run(async () => { calls++; });
  const late = h.worker.onmessage, lateError = h.worker.onerror;
  h.advance(30_000);
  await assert.rejects(pending, /too long to start/);
  for (const data of [{ opened: true }, { begin: true }, { call: {} }, { message: {} }, { error: "late" }]) late({ data });
  lateError({ message: "late" });
  h.graph.close();
  assert.equal(calls, 0);
  h.clean();
});

test("initialization failure rejects immediately and clears the startup deadline", async (t) => {
  const h = harness("failure");
  t.after(async () => { h.graph.close(); await h.worker.stopped; });
  await assert.rejects(h.run(), /open failed/);
  h.clean();
});

test("turn watchdog still applies after successful startup", async () => {
  const h = harness();
  const pending = h.run();
  h.worker.emit({ opened: true });
  h.advance(60_000);
  assert.equal(h.worker.terminated, 0);
  h.worker.emit({ begin: true });
  h.advance(30_000);
  await assert.rejects(pending, /a coglet took too long/);
  h.clean();
});

test("ending the graph does not cancel application calls or post their late answers", async () => {
  const h = harness();
  let finish, calls = 0;
  const pending = h.run(() => { calls++; return new Promise(resolve => { finish = resolve; }); });
  h.worker.emit({ opened: true });
  h.worker.emit({ call: { call: 1, capability: "test", request: {}, from: "/test" } });
  assert.equal(calls, 1);
  h.controller.abort(new Error("stopped"));
  await assert.rejects(pending, /stopped/);
  finish({ ok: true });
  await Promise.resolve();
  assert(!h.worker.sent.some(e => e.answer));
  h.clean();
});
