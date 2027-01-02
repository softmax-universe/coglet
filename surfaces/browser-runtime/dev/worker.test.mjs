// The Worker's start when core.wasm cannot be loaded, without a browser or a Cogora:
//
//   node --test dev/worker.test.mjs
//
// web/js/worker.js is the real one, and so is what compiles the core. fetch, the timers,
// self, the connection and the core itself are stand-ins.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

const js = mkdtempSync(`${tmpdir()}/coglet-worker-`);
after(() => rmSync(js, { recursive: true, force: true }));
cpSync(new URL("../web/js", import.meta.url), js, { recursive: true });
const stand = (file, code) => writeFileSync(`${js}/${file}`, code);
stand("package.json", '{"type":"module"}');
stand("core.js", `export const loadCore = async () => ({ command: (request) => {
  globalThis.commands.push(request);
  return { did: request.op };
} });`);
// Cogora takes every `register`.
stand("link.js", `export const openSocket = (cogora, register, { frame }) => {
    globalThis.frame = frame;
    queueMicrotask(() => frame({ type: "registered", runtime_id: "r1", path: "/user/someone/runtimes/tab" }));
    return () => {};
  }, openStream = openSocket, signedOut = (response) => response.status === 401;`);

const realTimer = globalThis.setTimeout;
/** The waits that the Worker asked for. A check ends one with `go`. */
let timers;
globalThis.setTimeout = (go, wait) => { timers.push({ go, wait }); };
Math.random = () => 1; // The whole wait.
let warnings;
console.warn = (text) => warnings.push(text);

async function until(what, met) {
  for (let tries = 0; !met(); tries++) {
    assert.ok(tries < 400, `no ${what}`);
    await new Promise((resolve) => realTimer(resolve, 5));
  }
}

const wasm = Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0); // An empty module.
const answer = (body = wasm, { status = 200, type = "application/wasm" } = {}) =>
  () => new Response(body, { status, headers: { "content-type": type } });
const gone = () => { throw new TypeError("Failed to fetch"); };
const breaks = answer(new ReadableStream({ pull: (stream) => stream.error(new TypeError("network error")) }));

let workers = 0;
/** A new Worker. `core` answers the tries to fetch core.wasm, one after the other. */
async function worker(core, { signedIn = () => new Response("{}"), cogora = "http://page.invalid" } = {}) {
  timers = [];
  warnings = [];
  const posted = [];
  const commands = globalThis.commands = [];
  let fetched = 0;
  globalThis.fetch = async (url) => (String(url).endsWith("/core.wasm") ? core[fetched++]() : signedIn());
  globalThis.self = {
    // The test loads worker.js from a file, so the page's host has to be named.
    location: { href: `http://page.invalid/worker.js?cogora=${cogora}`, origin: "http://page.invalid" },
    postMessage: (message) => posted.push(message),
  };
  await import(`${pathToFileURL(`${js}/worker.js`)}?${workers++}`);
  const said = (event) => posted.find((message) => message.event === event);
  return {
    posted,
    commands,
    said,
    fetched: () => fetched,
    send: (data) => globalThis.self.onmessage({ data }),
    /** The wait before the next try. Ends it. */
    async waits() {
      await until("wait", () => timers.length);
      const { go, wait } = timers.shift();
      go();
      return wait;
    },
    async ends(event) {
      await until(event, () => said(event));
      assert.equal(timers.length, 0, "it does not try again");
      return said(event);
    },
  };
}

test("the runtime registers after core.wasm could not be fetched, with what the page sent meanwhile", async () => {
  const it = await worker([gone, answer()]);
  await until("wait", () => timers.length);
  it.send({ type: "command", reply: 7, request: { op: "look" } });
  assert.deepEqual(it.posted, [], "nothing is said yet");
  assert.match(warnings[0], /core\.wasm.*Failed to fetch/);
  await it.waits();
  await until("connection", () => it.said("connected"));
  assert.deepEqual(it.posted.find((message) => message.type === "reply"), { type: "reply", reply: 7, ok: { did: "look" } });
  assert.equal(it.said("failed"), undefined);
});

const command = (reply, payload = "") => ({ type: "command", reply, request: { op: `look-${reply}`, payload } });
const replies = (it) => it.posted.filter(({ type }) => type === "reply");

test("startup bounds event count across repeated failures and refuses commands explicitly", async () => {
  const it = await worker([gone, gone, answer()]);
  await until("wait", () => timers.length);
  it.send(command(0));
  for (let i = 0; i < 127; i++) it.send({ type: "event", kind: "page.click", payload: { i } });
  for (let attempt = 0; attempt < 2; attempt++) {
    for (let i = 0; i < 1000; i++) it.send({ type: "event", kind: "page.click", payload: { i } });
    it.send(command(attempt + 1));
    assert.match(replies(it).at(-1).error, /startup buffer is full/);
    await it.waits();
  }
  await until("connection", () => it.said("connected"));
  assert.deepEqual(it.commands.map(({ op }) => op), ["look-0"]);
  assert.equal(replies(it).filter(({ ok }) => ok).length, 1);
  it.send(command(3));
  assert.deepEqual(replies(it).at(-1), { type: "reply", reply: 3, ok: { did: "look-3" } });
});

test("startup bounds payload bytes without truncating or reordering admitted commands", async () => {
  const it = await worker([gone, gone, answer()]);
  await until("wait", () => timers.length);
  const payload = "é🐻".repeat(45_000);
  it.send(command(0, payload));
  it.send(command(1, payload));
  it.send(command(2, payload));
  assert.match(replies(it)[0].error, /payload limit/);
  await it.waits();
  await until("wait", () => timers.length);
  it.send(command(3, "x".repeat(1024 * 1024)));
  assert.match(replies(it)[1].error, /payload limit/);
  it.send(command(4)); // A refusal does not poison the queue.
  await it.waits();
  await until("connection", () => it.said("connected"));
  assert.deepEqual(it.commands.map(({ op, payload }) => ({ op, payload })), [
    { op: "look-0", payload }, { op: "look-1", payload }, { op: "look-4", payload: "" },
  ]);
  assert.deepEqual(replies(it).filter(({ ok }) => ok).map(({ reply }) => reply), [0, 1, 4]);
  assert.deepEqual(replies(it).map(({ reply }) => reply).sort(), [0, 1, 2, 3, 4]);
});

test("large events share the byte budget and unsupported payloads are refused whole", async () => {
  const it = await worker([gone, answer()]);
  await until("wait", () => timers.length);
  for (let i = 0; i < 100; i++) it.send({ type: "event", kind: "page.click", payload: "x".repeat(100_000) });
  assert.equal(it.posted.filter(({ event }) => event === "refused").length, 97);
  it.send(command(0, "x".repeat(100_000)));
  assert.match(replies(it).at(-1).error, /payload limit/);
  for (const payload of [new Uint8Array(10), new Map([["key", "value"]]), new Array(1024 * 1024)]) {
    it.send(command(replies(it).length, payload));
    assert.match(replies(it).at(-1).error, /unsupported|payload limit/);
  }
  const cycle = {}; cycle.self = cycle;
  it.send(command(4, cycle));
  assert.match(replies(it).at(-1).error, /unsupported/);
  it.send(command(5));
  await it.waits();
  await until("connection", () => it.said("connected"));
  assert.deepEqual(it.commands.map(({ op }) => op), ["look-5"]);
  assert.equal(replies(it).length, 6);
});

test("startup admits at most 128 commands, even when each is small", async () => {
  const it = await worker([gone, answer()]);
  await until("wait", () => timers.length);
  for (let i = 0; i < 256; i++) it.send(command(i));
  assert.equal(replies(it).length, 128);
  assert.ok(replies(it).every(({ error }) => /full/.test(error)));
  await it.waits();
  await until("connection", () => it.said("connected"));
  assert.deepEqual(replies(it).filter(({ ok }) => ok).map(({ reply }) => reply), Array.from({ length: 128 }, (_, i) => i));
  assert.equal(replies(it).length, 256);
});

test("terminal startup clears pending commands and refuses later inspect commands", async () => {
  for (const event of ["failed", "signed-out"]) {
    let release;
    const held = () => new Promise((resolve) => { release = resolve; });
    const it = await worker([held], { signedIn: () => new Response(null, { status: 401 }) });
    it.send(command(0));
    it.send({ type: "face-join", kind: "web" });
    it.send({ type: "event", kind: "page.click", payload: "old" });
    release(answer("no", { status: event === "failed" ? 404 : 503 })());
    await it.ends(event);
    assert.equal(it.posted.filter((message) => message.event === "refused").length, 1, "only the click");
    for (let i = 1; i <= 256; i++) it.send(command(i));
    assert.equal(replies(it).length, 257);
    assert.ok(replies(it).every(({ error }) => error.includes(event === "failed" ? "startup failed" : "startup signed out")));
    assert.deepEqual(it.commands, []);
  }
});

test("the wait grows up to a limit, over a server that restarts and a download that breaks off", async () => {
  const busy = [500, 502, 503, 408, 429].map((status) => answer("later", { status }));
  const it = await worker([...busy, breaks, gone, answer()]);
  const waits = [];
  for (let i = 0; i < 7; i++) waits.push(await it.waits());
  assert.deepEqual(waits, [1000, 2000, 4000, 8000, 16000, 30000, 30000]);
  await until("connection", () => it.said("connected"));
  assert.match(warnings[0], /HTTP 500/);
});

test("what a retry cannot mend fails at once", async () => {
  const cases = [
    [answer(Uint8Array.of(1, 2, 3, 4)), /CompileError/],
    [answer("no", { status: 404 }), /HTTP 404/],
    [answer(wasm, { type: "text/html" }), /TypeError/],
  ];
  for (const [core, error] of cases) {
    const it = await worker([core]);
    assert.match((await it.ends("failed")).error, error);
    assert.equal(it.fetched(), 1);
  }
});

test("an extension's own core is not fetched again", async () => {
  const it = await worker([gone], { cogora: "http://cogora.invalid" });
  await it.ends("failed");
});

test("nobody signed in ends the tries", async () => {
  const it = await worker([gone], { signedIn: () => new Response(null, { status: 401 }) });
  await it.ends("signed-out");
});

test("the runtime hands the page a change of the account's looks", async () => {
  const runtime = await worker([answer()]);
  await until("connection", () => runtime.said("connected"));
  globalThis.frame({ type: "appearance", avatar: "mochi", colors: "mint", explicit: true, revision: 3, other: 1 });
  assert.deepEqual(runtime.posted.at(-1), { type: "appearance",
    appearance: { avatar: "mochi", colors: "mint", outfit: null, explicit: true, revision: 3 } });
});

test("a change of the account's settings or diary reaches the page", async () => {
  const it = await worker([answer()]);
  await until("connection", () => it.said("connected"));
  globalThis.frame({ type: "connect_changed", kind: "settings", revision: 3 });
  assert.deepEqual(it.posted.at(-1), { type: "connect_changed", kind: "settings", revision: 3 });
});
