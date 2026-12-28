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
