import assert from "node:assert/strict";
import { cpSync, mkdtempSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { pathToFileURL } from "node:url";

{
// A WebSocket that has gone silent, without a browser or a Cogora:
//
//   node --test dev/link.test.mjs
//
// web/js/link.js is the real one. The WebSocket, the timers and fetch are stand-ins.

const js = mkdtempSync(`${tmpdir()}/coglet-link-`);
after(() => rmSync(js, { recursive: true, force: true }));
cpSync(new URL("../web/js", import.meta.url), js, { recursive: true });
writeFileSync(`${js}/package.json`, '{"type":"module"}');

const realTimer = globalThis.setTimeout;
/** The timers that are pending, and the time. */
let timers, now;
const fakeSetTimeout = (run, wait) => {
  const timer = { run, at: now + wait };
  timers.push(timer);
  return timer;
};
const fakeClearTimeout = (timer) => { timers = timers.filter((other) => other !== timer); };
const settle = () => new Promise((resolve) => realTimer(resolve, 0));

/** Lets `ms` pass, with what becomes due on the way. */
async function pass(ms) {
  const then = now + ms;
  for (;;) {
    await settle();
    const [next] = timers.filter(({ at }) => at <= then).sort((a, b) => a.at - b.at);
    if (!next) break;
    now = next.at;
    clearTimeout(next);
    next.run();
  }
  now = then;
}

let socket;
const FakeWebSocket = class {
  sent = [];
  closes = 0;
  constructor() { socket = this; }
  send(text) { this.sent.push(JSON.parse(text)); }
  close() { this.closes++; }
  says(message) { this.onmessage({ data: JSON.stringify(message) }); }
};

/** What `GET /v1/runtimes` was asked with, and what it answers. */
let asked, answer;
const fakeFetch = (url, options) => {
  asked.push({ url: String(url), signal: options.signal });
  return answer();
};
const lists = (...ids) => async () => Response.json({ runtimes: ids.map((runtime_id) => ({ runtime_id })) });
const never = () => new Promise(() => {});
const fails = async () => { throw new TypeError("Failed to fetch"); };

const { openSocket } = await import(pathToFileURL(`${js}/link.js`));
const registered = { type: "registered", runtime_id: "r1" };

/** A new socket that is open. */
function open(connect = true) {
  timers = [];
  now = 0;
  asked = [];
  answer = lists();
  const frames = [], closed = [];
  const send = openSocket("https://cogora.invalid", { type: "register" }, {
    frame: (message) => frames.push(message),
    closed: (reason) => closed.push(reason),
  });
  if (connect) socket.onopen();
  return { send, frames, closed };
}

/** Closed once, with nothing left behind, whatever happens later. */
async function over({ send, frames, closed }) {
  const [heard, questions] = [frames.length, asked.length];
  send.end();
  socket.onclose({ code: 1006 });
  socket.says(registered);
  await pass(600_000);
  assert.deepEqual(closed, ["lost"]);
  assert.equal(socket.closes, 1);
  assert.equal(frames.length, heard);
  assert.equal(asked.length, questions);
  assert.equal(timers.length, 0);
}

socketTest("a socket stuck connecting expires once and late callbacks cannot revive it", async () => {
  const it = open(false);
  assert.equal(timers.length, 1);
  await pass(14_999);
  assert.deepEqual(it.closed, []);
  await pass(1);
  assert.deepEqual(it.closed, ["lost"]);
  assert.equal(socket.closes, 1);
  assert.equal(timers.length, 0);
  socket.onopen();
  socket.says(registered);
  it.send({ toJSON() { assert.fail("serialized after end"); } });
  assert.deepEqual(socket.sent, []);
  assert.deepEqual(it.frames, []);
  assert.equal(timers.length, 0);
  await over(it);
});

socketTest("opening replaces the establishment deadline with the silence deadline", async () => {
  const it = open(false);
  await pass(14_000);
  socket.onopen();
  assert.deepEqual(socket.sent, [{ type: "register" }]);
  assert.equal(timers.length, 1);
  await pass(44_999);
  assert.deepEqual(it.closed, []);
  await pass(1);
  assert.deepEqual(it.closed, ["lost"]);
  await over(it);
});

socketTest("a socket that opens and hears nothing closes once after the silence bound", async () => {
  const it = open();
  assert.deepEqual(socket.sent, [{ type: "register" }]);
  await pass(44_999);
  assert.deepEqual(it.closed, []);
  await pass(1);
  assert.deepEqual(it.closed, ["lost"]);
  await over(it);
});

socketTest("a runtime that Cogora no longer knows closes once after the silence bound", async () => {
  const it = open();
  socket.says(registered);
  answer = lists("another");
  await pass(45_000);
  assert.equal(asked[0].url, "https://cogora.invalid/v1/runtimes");
  assert.deepEqual(it.closed, ["lost"]);
  assert.deepEqual(socket.sent, [{ type: "register" }], "nothing is sent again");
  await over(it);
});

socketTest("frames postpone expiry", async () => {
  const it = open();
  socket.says(registered);
  for (let i = 0; i < 3; i++) {
    await pass(44_999);
    socket.says({ type: "call", call: i });
  }
  await pass(44_999);
  assert.equal(asked.length, 0);
  assert.deepEqual(it.closed, []);
  assert.equal(it.frames.length, 4);
});

socketTest("a quiet socket stays while Cogora knows the runtime, or answers with an error", async () => {
  const it = open();
  socket.says(registered);
  answer = lists("r1");
  await pass(90_000);
  answer = async () => new Response("busy", { status: 503 });
  await pass(90_000);
  assert.equal(asked.length, 4);
  assert.deepEqual(it.closed, []);
  assert.equal(timers.length, 1);
});

for (const [what, unanswered] of [["hangs", never], ["fails", fails]]) {
  socketTest(`a question that ${what} closes the socket in time, and is given up`, async () => {
    const it = open();
    socket.says(registered);
    answer = unanswered;
    await pass(59_999);
    assert.deepEqual(it.closed, []);
    await pass(1);
    assert.deepEqual(it.closed, ["lost"]);
    assert.ok(asked[0].signal.aborted);
    await over(it);
  });
}

socketTest("a frame while the question is open keeps the socket", async () => {
  const it = open();
  socket.says(registered);
  answer = never;
  await pass(45_000);
  socket.says({ type: "call", call: 1 });
  await pass(44_999);
  assert.deepEqual(it.closed, []);
});

socketTest("repeated frames abort held probes, leaving at most one live request", async () => {
  const it = open();
  socket.says(registered);
  let live = 0, peak = 0;
  answer = () => {
    live++;
    peak = Math.max(peak, live);
    asked.at(-1).signal.addEventListener("abort", () => live--, { once: true });
    return never();
  };
  for (let n = 0; n < 4; n++) {
    await pass(45_000);
    assert.equal(live, 1);
    await pass(1000);
    socket.says({ type: "call", call: n });
    assert.ok(asked.at(-1).signal.aborted);
    assert.equal(live, 0);
    assert.equal(timers.length, 1);
    assert.deepEqual(it.closed, []);
  }
  assert.equal(peak, 1);
  await pass(45_000);
  it.send.end();
  assert.equal(live, 0, "connection exit also aborts its current probe");
  await over(it);
});

for (const stage of ["fetch", "json"]) {
  for (const result of (stage === "fetch"
    ? ["absent", "present", "unauthorized", "failure"] : ["absent", "present", "failure"])) {
    socketTest(`superseded ${stage} ${result} cannot close or retime a newer probe`, async () => {
      const it = open();
      socket.says(registered);
      let resolve, reject;
      const held = new Promise((yes, no) => { resolve = yes; reject = no; });
      answer = stage === "fetch" ? () => held : async () => ({ ok: true, json: () => held });
      await pass(45_000);
      await pass(1000);
      socket.says({ type: "call", call: 1 });
      assert.ok(asked[0].signal.aborted);
      answer = never;
      await pass(45_000);
      assert.equal(asked.length, 2);
      assert.equal(asked[1].signal.aborted, false);
      const deadline = timers[0];
      if (result === "failure") reject(new Error("late failure"));
      else if (stage === "fetch") resolve(result === "unauthorized"
        ? new Response(null, { status: 401 }) : await lists(...(result === "present" ? ["r1"] : []))());
      else resolve({ runtimes: result === "present" ? [{ runtime_id: "r1" }] : [] });
      await settle();
      assert.deepEqual(it.closed, []);
      assert.deepEqual(timers, [deadline], "obsolete continuation cannot replace the deadline");
      assert.equal(asked[1].signal.aborted, false);
      await pass(15_000);
      assert.deepEqual(it.closed, ["lost"]);
      await over(it);
    });
  }
}

socketTest("a redirect to sign in instead of an answer keeps it", async () => {
  const it = open();
  socket.says(registered);
  answer = async () => ({ ok: false, status: 0, type: "opaqueredirect" });
  await pass(90_000);
  assert.equal(asked.length, 2);
  assert.deepEqual(it.closed, []);
});

socketTest("nobody signed in closes it", async () => {
  const it = open();
  socket.says(registered);
  answer = async () => new Response(null, { status: 401 });
  await pass(45_000);
  await over(it);
});

socketTest("explicit close leaves no timer and no second callback", async () => {
  const it = open();
  socket.says(registered);
  it.send.end();
  assert.equal(timers.length, 0);
  await over(it);
});

socketTest("an answer that comes after the close starts no timer", async () => {
  const it = open();
  socket.says(registered);
  let reply;
  answer = () => new Promise((resolve) => { reply = resolve; });
  await pass(45_000);
  it.send.end();
  reply(await lists("r1")());
  await settle();
  assert.equal(timers.length, 0);
  await over(it);
});

function socketTest(name, run) {
  test(name, async (t) => {
    const originals = { setTimeout, clearTimeout, fetch, WebSocket: globalThis.WebSocket };
    Object.assign(globalThis, {
      setTimeout: fakeSetTimeout, clearTimeout: fakeClearTimeout,
      fetch: fakeFetch, WebSocket: FakeWebSocket,
    });
    t.after(() => Object.assign(globalThis, originals));
    await run();
  });
}

}

{
// Transport only: no browser, runtime core or Cogora required.
// node --test surfaces/browser-runtime/dev/link.test.mjs

const source = readFileSync(new URL("../web/js/link.js", import.meta.url), "utf8");
const { openStream } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
const settle = () => new Promise((resolve) => setImmediate(resolve));
const FRAMES = 1024, BYTES = 4 * 1024 * 1024;

async function connection(t, answer = () => new Response(null, { status: 503 }), headers) {
  const originals = { fetch, setTimeout, clearTimeout };
  t.after(() => Object.assign(globalThis, originals));
  let now = 0, next = 0, input, signal, aborts = 0;
  const timers = new Map(), posts = [], closed = [], received = [];
  globalThis.setTimeout = (fn, delay, ...args) => {
    const id = ++next;
    timers.set(id, { at: now + delay, fn: () => fn(...args) });
    return id;
  };
  globalThis.clearTimeout = (id) => timers.delete(id);
  const stream = new ReadableStream({ start(controller) { input = controller; } });
  globalThis.fetch = async (url, options) => {
    signal = options.signal;
    assert.equal(signal.aborted, false, "no fetch after end");
    if (url.pathname.endsWith("/stream")) {
      signal.addEventListener("abort", () => {
        aborts++;
        input.error(new Error("aborted"));
      }, { once: true });
      return headers ? headers(stream) : new Response(stream);
    }
    posts.push(options.body);
    return answer(posts.length, options);
  };
  const send = openStream("https://cogora.invalid", { type: "register" }, {
    frame: (message) => received.push(message), closed: (reason) => closed.push(reason),
  });
  const raw = async (bytes) => {
    input.enqueue(typeof bytes === "string" ? new TextEncoder().encode(bytes) : bytes);
    await settle();
  };
  const feed = (message) => raw(`data: ${JSON.stringify(message)}\n\n`);
  if (!headers) await feed({ type: "registered", runtime_id: "r1" });
  t.after(() => send.end());
  return {
    send, feed, raw, posts, closed, received, timers,
    get aborted() { return signal.aborted; },
    get aborts() { return aborts; },
    async tick(ms) {
      const stop = now + ms;
      while (true) {
        const due = [...timers].sort((a, b) => a[1].at - b[1].at)[0];
        if (!due || due[1].at > stop) break;
        now = due[1].at;
        timers.delete(due[0]);
        due[1].fn();
        await settle();
      }
      now = stop;
      await settle();
    },
  };
}

async function ended(it) {
  assert.deepEqual(it.closed, ["lost"]);
  assert.equal(it.aborted, true);
  const count = it.posts.length;
  // It must not even serialize messages supplied after end (including re-entry).
  it.send({ toJSON() { assert.fail("serialized after end"); } });
  it.send.end();
  await it.tick(120_000);
  assert.equal(it.posts.length, count);
  assert.equal(it.timers.size, 0);
  assert.deepEqual(it.closed, ["lost"]);
}

for (const late of [200, 401, 503, "failure"]) {
  test(`registration without headers expires automatically; late ${late} cannot revive it`, async (t) => {
    let resolve, reject;
    const it = await connection(t, undefined, () => new Promise((yes, no) => {
      resolve = yes; reject = no;
    }));
    // Observe the actual registration request signal, not an outbound frames POST.
    assert.equal(it.aborted, false);
    assert.equal(it.timers.size, 1);
    await it.tick(14_999);
    assert.deepEqual(it.closed, []);
    await it.tick(1);
    assert.deepEqual(it.closed, ["lost"]);
    assert.equal(it.aborted, true);
    assert.equal(it.aborts, 1);
    assert.equal(it.timers.size, 0);
    const response = { ok: late === 200, status: late,
      get body() { assert.fail("read body after end"); },
      json() { assert.fail("read error after end"); } };
    if (late === "failure") reject(new Error("late failure"));
    else resolve(response);
    await settle();
    assert.deepEqual(it.received, []);
    assert.equal(it.posts.length, 0);
    assert.equal(it.timers.size, 0);
    await ended(it);
    assert.equal(it.aborts, 1);
  });
}

test("successful headers replace establishment with the existing silence deadline", async (t) => {
  let reply, stream;
  const it = await connection(t, undefined, (body) => {
    stream = body;
    return new Promise((resolve) => { reply = resolve; });
  });
  await it.tick(14_000);
  reply(new Response(stream));
  await settle();
  assert.equal(it.timers.size, 1);
  await it.tick(44_999);
  assert.deepEqual(it.closed, []);
  await it.feed({ type: "registered", runtime_id: "r1" });
  await it.tick(44_999);
  assert.deepEqual(it.closed, []);
  await it.tick(1);
  assert.deepEqual(it.received, [{ type: "registered", runtime_id: "r1" }]);
  await ended(it);
});

// The inbound budget counts all wire bytes, including the prefix and delimiter.
const EVENT_BYTES = 4 * 1024 * 1024;
const event = (bytes) => {
  const overhead = Buffer.byteLength('data: {"value":""}\n\n');
  const payload = "é".repeat(Math.floor((bytes - overhead) / 2))
    + "x".repeat((bytes - overhead) % 2);
  return `data: ${JSON.stringify({ value: payload })}\n\n`;
};

test("unfinished inbound events overflow despite traffic and abort held writes once", async (t) => {
  let writeAborted = false;
  const it = await connection(t, (_n, { signal }) => new Promise((_resolve, reject) => {
    signal.addEventListener("abort", () => {
      writeAborted = true;
      reject(new Error("aborted"));
    }, { once: true });
  }));
  it.send({ result: 1 });
  await settle();
  it.send({ result: 2 }); // Queued behind the held write.
  for (let n = 0; n < 4; n++) {
    await it.raw("x".repeat(EVENT_BYTES / 4));
    await it.tick(1000); // Exercise the inbound cap before the write deadline.
    assert.deepEqual(it.closed, []);
  }
  await it.raw("x");
  assert.equal(writeAborted, true);
  assert.equal(it.received.length, 1, "no partial event delivered");
  assert.equal(it.posts.length, 1);
  await ended(it);
});

test("exact-limit UTF-8 event works without imposing a lifetime limit", async (t) => {
  const it = await connection(t);
  const wire = event(EVENT_BYTES);
  assert.equal(Buffer.byteLength(wire), EVENT_BYTES);
  await it.raw(wire);
  await it.raw(wire);
  assert.equal(it.received.length, 3);
  assert.deepEqual(it.received[1], it.received[2]);
  assert.deepEqual(it.closed, []);
});

test("over-limit terminated event fails without delivering truncated data", async (t) => {
  const it = await connection(t);
  await it.raw(event(EVENT_BYTES + 1));
  assert.equal(it.received.length, 1);
  await ended(it);
});

test("large chunks account separately for complete events and trailing partial bytes", async (t) => {
  const it = await connection(t);
  const wire = event(EVENT_BYTES);
  await it.raw(wire + wire + wire.slice(0, 100));
  assert.equal(it.received.length, 3);
  assert.deepEqual(it.closed, []);
  await it.raw(wire.slice(100));
  assert.equal(it.received.length, 4);
  // A complete event must not hide an oversized trailing partial event.
  await it.raw(wire + "x".repeat(EVENT_BYTES + 1));
  assert.equal(it.received.length, 5);
  await ended(it);
});

test("split delimiters and multibyte UTF-8 preserve exact-limit decoding", async (t) => {
  const it = await connection(t);
  const wire = Buffer.from(event(EVENT_BYTES));
  const split = wire.indexOf(Buffer.from("é")) + 1;
  await it.raw(wire.subarray(0, split)); // Inside a UTF-8 sequence.
  await it.raw(wire.subarray(split, wire.length - 1)); // Between delimiter LFs.
  assert.equal(it.received.length, 1);
  await it.raw(wire.subarray(-1));
  assert.deepEqual(it.received[1], JSON.parse(wire.toString().slice(6, -2)));
  await it.feed({ value: "🙂é" });
  assert.deepEqual(it.received[2], { value: "🙂é" });
  assert.deepEqual(it.closed, []);
});

test("pings cannot hide an overflowing frame queue, including its in-flight batch", async (t) => {
  const it = await connection(t);
  it.send({ n: 0 });
  await settle(); // One frame held in the retrying batch.
  for (let n = 1; n < FRAMES; n++) {
    it.send({ n });
    if (n % 100 === 0) {
      await it.feed({ type: "ping" });
      await it.tick(1000);
    }
  }
  assert.deepEqual(it.closed, [], "exact frame limit fits");
  assert.ok(it.posts.every((body) => body === it.posts[0]), "only the refused batch is replayed");
  it.send({ n: FRAMES });
  await ended(it);
});

test("UTF-8 byte budget accepts the exact limit and closes one byte over", async (t) => {
  const it = await connection(t);
  // JSON quotes contribute two bytes; non-ASCII must count as bytes, not characters.
  const payload = "é".repeat((BYTES - 2) / 2);
  it.send(payload);
  await settle();
  assert.equal(it.posts[0].size, BYTES + 2, "array brackets are fixed overhead");
  assert.deepEqual(it.closed, []);
  it.send(0); // Exactly one additional serialized byte.
  await ended(it);
});

test("an oversized single frame ends before any frame POST", async (t) => {
  const it = await connection(t);
  it.send("x".repeat(BYTES - 1)); // Quotes make it one over.
  assert.equal(it.posts.length, 0);
  await ended(it);
});

test("end before the batching microtask releases waiting frames", async (t) => {
  const it = await connection(t);
  for (let n = 0; n <= FRAMES; n++) it.send({ n });
  await settle();
  assert.equal(it.posts.length, 0);
  await ended(it);
});

test("continuous pings cannot extend the bounded overload wait", async (t) => {
  const it = await connection(t);
  it.send({ result: "held" });
  await settle();
  for (let n = 0; n < 14; n++) {
    await it.tick(1000);
    await it.feed({ type: "ping" });
  }
  assert.deepEqual(it.closed, []);
  await it.tick(1000);
  assert.equal(it.posts.length, 15);
  await ended(it);
});

for (const late of [200, 503, 401, "failure"]) {
  test(`held first POST expires despite pings; late ${late} cannot revive it`, async (t) => {
    let resolve, reject, writeSignal, aborts = 0;
    const it = await connection(t, (_n, { signal }) => {
      writeSignal = signal;
      signal.addEventListener("abort", () => aborts++, { once: true });
      // Deliberately ignore abort so the obsolete continuation can be exercised.
      return new Promise((yes, no) => { resolve = yes; reject = no; });
    });
    it.send({ result: 1 });
    await settle();
    it.send({ result: 2 }); // Must be discarded, not sent after the held batch.
    for (let n = 0; n < 14; n++) {
      await it.tick(1000);
      await it.feed({ type: "ping" });
    }
    assert.deepEqual(it.closed, []);
    await it.tick(999);
    assert.deepEqual(it.closed, []);
    await it.tick(1);
    // Check automatic cleanup before any explicit end (including ended()).
    assert.deepEqual(it.closed, ["lost"]);
    assert.equal(writeSignal.aborted, true);
    assert.equal(aborts, 1);
    assert.equal(it.posts.length, 1);
    assert.equal(it.timers.size, 0);
    await it.tick(60_000);
    if (late === "failure") reject(new Error("late fetch failure"));
    else resolve(new Response(null, { status: late }));
    await settle();
    assert.deepEqual(it.closed, ["lost"]);
    assert.equal(it.posts.length, 1);
    assert.equal(it.timers.size, 0);
    await ended(it);
    assert.equal(aborts, 1);
  });
}

test("a held retry shares the deadline started before the first POST", async (t) => {
  let first, writeSignal;
  const it = await connection(t, (n, { signal }) => {
    writeSignal = signal;
    return n === 1 ? new Promise((resolve) => { first = resolve; }) : new Promise(() => {});
  });
  it.send({ result: 1 });
  await settle();
  await it.tick(10_000);
  first(new Response(null, { status: 503 }));
  await settle();
  await it.tick(1000);
  assert.equal(it.posts.length, 2);
  assert.equal(it.posts[0], it.posts[1]);
  await it.feed({ type: "ping" });
  await it.tick(3999);
  assert.deepEqual(it.closed, []);
  await it.tick(1);
  assert.deepEqual(it.closed, ["lost"]);
  assert.equal(writeSignal.aborted, true);
  assert.equal(it.timers.size, 0);
  await ended(it);
});

test("successful batches cancel their deadlines and give the next batch a fresh bound", async (t) => {
  const it = await connection(t, () => new Response(null, { status: 200 }));
  it.send({ result: 1 });
  await settle();
  assert.equal(it.timers.size, 1, "only the inbound silence timer remains");
  await it.tick(14_000);
  it.send({ result: 2 });
  await settle();
  assert.equal(it.timers.size, 1);
  for (let n = 0; n < 4; n++) {
    await it.feed({ type: "ping" });
    await it.tick(10_000);
    assert.deepEqual(it.closed, []);
    assert.equal(it.timers.size, 1);
  }
});

test("transient 503 replays only the refused batch, then delivers exact FIFO once", async (t) => {
  const delivered = [];
  const it = await connection(t, async (n, { body }) => {
    if (n <= 2) return new Response(null, { status: 503 });
    delivered.push(...JSON.parse(await body.text()));
    return new Response(null, { status: 200 });
  });
  const messages = [{ n: 0 }, { n: 1, data: "x".repeat(260_000) }, { n: 2 }, { n: 3 }];
  it.send(messages[0]);
  await settle();
  messages.slice(1).forEach(it.send);
  await it.tick(2000);
  assert.deepEqual(delivered, messages);
  assert.equal(it.posts[0], it.posts[1]);
  assert.equal(it.posts[1], it.posts[2]);
  assert.deepEqual(it.closed, []);
  await it.tick(15_000); // Successful delivery cancelled overload recovery.
  assert.deepEqual(it.closed, []);
  // The full budget is available again after successful delivery.
  for (let n = 0; n < FRAMES; n++) it.send({ n });
  await settle();
  assert.deepEqual(it.closed, []);
});

for (const failure of ["network", 500, 401]) {
  test(`ambiguous/refused write ${failure} is not replayed`, async (t) => {
    const it = await connection(t, () => {
      if (failure === "network") throw new TypeError("failed fetch");
      return new Response(null, { status: failure });
    });
    it.send({ result: 1 });
    await settle();
    assert.equal(it.posts.length, 1);
    assert.deepEqual(it.closed, [failure === 401 ? "signed-out" : "lost"]);
    assert.equal(it.aborted, true);
    await it.tick(120_000);
    assert.equal(it.posts.length, 1);
    assert.equal(it.closed.length, 1);
  });
}

test("end aborts a held POST and never retries its ambiguous outcome", async (t) => {
  const it = await connection(t, (_n, { signal }) => new Promise((_resolve, reject) => {
    signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
  }));
  it.send({ result: 1 });
  await settle();
  it.send({ result: 2 });
  it.send.end();
  await ended(it);
});
}
