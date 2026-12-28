// Transport only: no browser, runtime core or Cogora required.
// node --test surfaces/browser-runtime/dev/link.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const source = readFileSync(new URL("../web/js/link.js", import.meta.url), "utf8");
const { openStream } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
const settle = () => new Promise((resolve) => setImmediate(resolve));
const FRAMES = 1024, BYTES = 4 * 1024 * 1024;

async function connection(t, answer = () => new Response(null, { status: 503 })) {
  const originals = { fetch, setTimeout, clearTimeout };
  t.after(() => Object.assign(globalThis, originals));
  let now = 0, next = 0, input, signal;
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
      signal.addEventListener("abort", () => input.error(new Error("aborted")), { once: true });
      return new Response(stream);
    }
    posts.push(options.body);
    return answer(posts.length, options);
  };
  const send = openStream("https://cogora.invalid", { type: "register" }, {
    frame: (message) => received.push(message), closed: (reason) => closed.push(reason),
  });
  const feed = async (message) => {
    input.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(message)}\n\n`));
    await settle();
  };
  await feed({ type: "registered", runtime_id: "r1" });
  t.after(() => send.end());
  return {
    send, feed, posts, closed, received, timers,
    get aborted() { return signal.aborted; },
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
