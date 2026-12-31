// The Worker's part in active-face arbitration, without a browser or a Cogora:
//
//   node --test dev/face-arbitration.test.mjs
//
// web/js/worker.js is the real one. The connection, both clocks, the timers and the core
// are stand-ins.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

const js = mkdtempSync(`${tmpdir()}/coglet-faces-`);
after(() => rmSync(js, { recursive: true, force: true }));
cpSync(new URL("../web/js", import.meta.url), js, { recursive: true });
writeFileSync(`${js}/package.json`, '{"type":"module"}');
writeFileSync(`${js}/core.js`, "export const loadCore = async () => ({ command: () => ({}) });");
writeFileSync(`${js}/link.js`, `export const openSocket = (cogora, register, { frame, closed }) => {
  const messages = [];
  const send = (message) => { messages.push(message); globalThis.sent.push(message); };
  send.end = () => { globalThis.ended++; closed("lost"); };
  globalThis.server = { frame, closed };
  globalThis.connections.push({ sent: messages, frame });
  queueMicrotask(() => frame({ type: "registered", runtime_id: "r1", features: globalThis.features }));
  return send;
}, openStream = openSocket, signedOut = () => false;`);

let now, wall, timers;
performance.now = () => now;
Date.now = () => wall;
globalThis.setTimeout = (run, wait = 0, ...args) => {
  const timer = { at: now + wait, run: () => run(...args) };
  timers.push(timer);
  return timer;
};
globalThis.clearTimeout = (timer) => { timers = timers.filter((other) => other !== timer); };
function pass(milliseconds) {
  const until = now + milliseconds;
  for (;;) {
    const [next] = timers.filter(({ at }) => at <= until).sort((a, b) => a.at - b.at);
    if (!next) break;
    timers = timers.filter((other) => other !== next);
    wall += next.at - now;
    now = next.at;
    next.run();
  }
  wall += until - now;
  now = until;
}

const ME = "a".repeat(32), OTHER = "b".repeat(32);
let workers = 0;
/** A connected Worker whose page asked for `kind`, or for nothing. */
async function worker(kind, features = ["face-arbitration-v1"]) {
  [now, wall, timers] = [1000, 1000, []];
  Object.assign(globalThis, { features, sent: [], ended: 0, connections: [] });
  const posted = [];
  globalThis.fetch = async () => new Response(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0), { headers: { "content-type": "application/wasm" } });
  globalThis.self = { location: { href: "http://page.invalid/worker.js", origin: "http://page.invalid" },
    postMessage: (message) => posted.push(message) };
  await import(`${pathToFileURL(`${js}/worker.js`)}?${workers++}`);
  const say = (data) => self.onmessage({ data });
  if (kind) say({ type: "face-join", kind });
  while (!posted.some(({ event }) => event === "connected")) await new Promise(setImmediate);
  const faces = () => sent.filter(({ type }) => type.startsWith("face_"));
  /** What the page was last told: [active, theirs, winner_kind]. */
  const state = () => Object.values(posted.findLast(({ type }) => type === "face")?.state ?? {});
  /** Cogora's answer to the last poll. */
  const answer = (winner, winner_kind, extra = {}) => server.frame({ type: "face_state", generation: ME,
    request: faces().at(-1).request, revision: 2, winner_generation: winner, winner_kind,
    lease_ms: winner === ME ? 15000 : 0, ...extra });
  return { say, faces, state, answer, posted };
}
const joined = () => server.frame({ type: "face_joined", generation: ME });

for (const kind of ["web", "extension"]) {
  test(`a page that asks joins as ${kind}, polls in time and shows only while it wins`, async () => {
    const it = await worker(kind);
    assert.deepEqual(it.faces(), [{ type: "face_join", peer_key: "0".repeat(32), face_kind: kind }]);
    assert.deepEqual(it.state(), [false, undefined, null]);
    it.say({ type: "face-join", kind });
    assert.equal(it.faces().length, 1, "one join for a connection");
    joined();
    assert.deepEqual(it.faces().at(-1), { type: "face_poll", generation: ME, request: 1 });
    it.answer(ME, kind);
    assert.deepEqual(it.state(), [true, false, kind]);
    pass(5000);
    assert.deepEqual(it.faces().at(-1), { type: "face_poll", generation: ME, request: 2 });
    it.answer(OTHER, "mac_app");
    assert.deepEqual(it.state(), [false, true, "mac_app"]);
    pass(4000);
    it.answer(null, null);
    assert.deepEqual(it.state(), [false, undefined, null], "nobody wins while an old lease runs out");
    it.say({ type: "face-leave" });
    assert.deepEqual(it.faces().at(-1), { type: "face_leave", generation: ME });
    assert.deepEqual(it.state(), [false, false, null]);
    const count = it.faces().length;
    pass(60_000);
    assert.equal(it.faces().length, count);
    assert.equal(ended, 0);
  });
}

for (const kind of ["web", "extension"]) {
  for (const pending of [false, true]) {
    test(`${kind} rejoining after explicit leave ${pending ? "before" : "after"} admission gets a fresh connection`, async () => {
      const it = await worker(kind);
      const old = connections[0];
      if (!pending) { joined(); it.answer(ME, kind); }
      it.say({ type: "face-leave" });
      assert.equal(ended, 0, "leaving alone does not interrupt runtime work");
      it.say({ type: "face-join", kind });
      assert.equal(ended, 1, "a terminal participation requires a fresh connection");
      const count = old.sent.length;
      await new Promise(setImmediate); // The reconnect delay is scheduled after close.
      pass(1000);
      await new Promise(setImmediate);
      assert.equal(connections.length, 2);
      assert.equal(old.sent.filter(({ type }) => type === "face_join").length, 1);
      assert.equal(connections[1].sent.filter(({ type }) => type === "face_join").length, 1);
      assert.deepEqual(it.state(), [false, undefined, null]);
      old.frame({ type: "face_joined", generation: ME });
      old.frame({ type: "face_state", generation: ME, request: 1, revision: 99,
        winner_generation: ME, winner_kind: kind, lease_ms: 15000 });
      assert.equal(old.sent.length, count, "late admission cannot send on the old connection");
      assert.deepEqual(it.state(), [false, undefined, null], "old winner cannot activate the replacement");
      server.frame({ type: "face_joined", generation: OTHER });
      assert.deepEqual(it.faces().at(-1), { type: "face_poll", generation: OTHER, request: 1 });
      it.answer(null, null, { generation: OTHER });
      assert.deepEqual(it.state(), [false, undefined, null], "the new participation respects lease drain");
      pass(4000);
      it.answer(OTHER, kind, { generation: OTHER, lease_ms: 15000 });
      assert.deepEqual(it.state(), [true, false, kind]);
      it.say({ type: "face-leave" });
      assert.deepEqual(it.faces().at(-1), { type: "face_leave", generation: OTHER });
    });
  }
}

test("a page that does not ask never joins", async () => {
  const it = await worker();
  pass(60_000);
  assert.deepEqual(it.faces(), []);
  assert.deepEqual(it.state(), []);
});

test("answers that do not fit the poll change nothing", async () => {
  const it = await worker("web");
  joined();
  for (const [winner, kind, extra] of [[ME, "web", { request: 9 }], [ME, "web", { generation: OTHER }],
    [ME, "web", { lease_ms: 0 }], [OTHER, "web", { lease_ms: 15000 }], [OTHER, null, {}]]) it.answer(winner, kind, extra);
  assert.deepEqual(it.state(), [false, undefined, null]);
  it.answer(ME, "web", { revision: 5 });
  pass(4000);
  it.answer(OTHER, "extension", { revision: 4 });
  assert.deepEqual(it.state(), [true, false, "web"]);
});

test("malformed snapshots never answer a poll, change its revision or suppress its winner", async () => {
  const invalid = [
    { revision: "999" }, { revision: 1.5 }, { revision: 0 }, { revision: -1 },
    { revision: Number.MAX_SAFE_INTEGER + 1 }, { revision: null },
    { winner_generation: "invalid" }, { winner_generation: "A".repeat(32) },
    { winner_generation: 123 }, { winner_kind: "unknown" }, { winner_kind: 1 },
    { request: "2" }, { request: 2.5 }, { request: 0 }, { request: Number.MAX_SAFE_INTEGER + 1 },
    { extra: true }, { lease_ms: "0" }, { winner_generation: undefined }, { winner_kind: undefined },
  ];
  for (const extra of invalid) {
    const it = await worker("web"); joined();
    it.answer(ME, "web", { revision: 1 }); pass(4000);
    it.answer(OTHER, "extension", extra);
    assert.deepEqual(it.state(), [true, false, "web"], JSON.stringify(extra));
    it.answer(OTHER, "extension", { revision: 2 });
    assert.deepEqual(it.state(), [false, true, "extension"], "a valid reply still answers the poll");
  }
  const it = await worker("web"); joined();
  const valid = { type: "face_state", generation: ME, request: 1, revision: 2,
    winner_generation: ME, winner_kind: "web", lease_ms: 15000 };
  for (const key of Object.keys(valid).filter(key => key !== "type")) {
    const missing = { ...valid }; delete missing[key]; server.frame(missing);
    assert.deepEqual(it.state(), [false, undefined, null], `missing ${key}`);
  }
  it.answer(OTHER, "extension", { revision: "999", winner_generation: "invalid", winner_kind: "unknown" });
  assert.deepEqual(it.state(), [false, undefined, null]);
  pass(5000);
  assert.equal(ended, 1, "a malformed reply does not cancel the reply deadline");
});

test("without an answer the lease is given up, and the connection with it", async () => {
  const it = await worker("web");
  joined();
  it.answer(ME, "web");
  pass(4000 + 5000);
  assert.equal(ended, 1);
  assert.deepEqual(it.state(), [false, false, null]);
});

test("a lease counts from its poll, and a computer that slept polls no more", async () => {
  const it = await worker("web");
  joined();
  wall += 14_000; // The answer is slow.
  it.answer(ME, "web");
  assert.deepEqual(it.state(), [true, false, "web"]);
  wall += 2000;
  pass(1000);
  assert.equal(it.faces().filter(({ type }) => type === "face_poll").length, 1);
  assert.equal(ended, 1);
  assert.deepEqual(it.state(), [false, false, null]);
});

for (const [name, features, then] of [
  ["an older Cogora", ["page-listener-v1"], () => {}],
  ["a Cogora without features", undefined, () => {}],
  ["a refusal", ["face-arbitration-v1"], () => server.frame({ type: "face_refused", code: "binding_required" })],
  ["signing out", ["face-arbitration-v1"], () => server.closed("signed-out")],
]) {
  test(`after ${name} the page goes by what it knows itself`, async () => {
    const it = await worker("web", features ?? null);
    then();
    assert.deepEqual(it.state(), [false, false, null]);
    const count = it.faces().length;
    it.say({ type: "face-leave" });
    it.say({ type: "face-join", kind: "web" });
    assert.deepEqual(it.state(), [false, false, null], "reappearing preserves fallback without retrying refusal");
    pass(4000);
    assert.equal(it.faces().length, count);
    assert.equal(ended, 0);
  });
}

test("a join that is answered after the page left is left too", async () => {
  const it = await worker("web");
  it.say({ type: "face-leave" });
  joined();
  assert.deepEqual(it.faces().at(-1), { type: "face_leave", generation: ME });
});
