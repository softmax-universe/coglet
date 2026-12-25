// What a cogent does for a Primer, on a real cogorad, asked as the Primer's server asks it,
// with a scripted model: `node dev/primer.test.mjs COGORAD COGORA_ADAPTER`. Run build.sh first.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { serve, USER } from "./server.mjs";

const [cogorad, adapter] = process.argv.slice(2);
const asked = [];
let next = () => ({ content: '{"hello":"world"}' });
const provider = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  asked.push(JSON.parse(body));
  const { content, end = "stop", wait = 0 } = next(asked.at(-1));
  await new Promise((resolve) => setTimeout(resolve, wait));
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content }, finish_reason: end }] }));
}).listen(0, "127.0.0.1");
await once(provider, "listening");
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({ cogorad, chat: { adapter, key: `${keys}/key`, url: `http://127.0.0.1:${provider.address().port}` } });

/** The first answer to `body`. */
async function ask(kind, body, timeout_ms = 10_000) {
  const response = await fetch(`${cogora.url}/v1/coglets/user/${USER}/demo/cogent:ask`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ kind, body, timeout_ms }),
  });
  assert.equal(response.status, 200);
  let text = "";
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  try {
    for (;;) {
      const { value, done } = await reader.read();
      assert(!done, `no answer: ${text}`);
      text += value;
      const line = text.split("\n\n").slice(0, -1).find((part) => /^data: /m.test(part) && !part.startsWith("event:"));
      if (line) return JSON.parse(line.replace(/^[^]*?data: /, ""));
    }
  } finally { await reader.cancel(); }
}
const primer = async (what, rest) => {
  const { kind, body } = await ask("primer.ask", { v: 1, do: what, ...rest });
  assert.equal(kind, "primer.answer");
  return body;
};
let number = 0;
const talk = async (text) => (await ask("cogent.ask", { ask: { text, time: "now" }, number: ++number })).body;
const rules = () => asked.at(-1).messages[0].content;

try {
  next = () => ({ content: "Hello." });
  assert.equal((await talk("Hi")).say, "Hello.");
  assert.doesNotMatch(rules(), /Primer/, "nobody hears of a Primer who has none");
  assert.deepEqual((await ask("cogent.ask", { recall: true })).body, { place: "" });

  next = () => ({ content: '```json\n{"a":1}\n```' });
  assert.deepEqual(await primer("write", { prompt: "Write a page" }), { json: { a: 1 } });
  assert.deepEqual(asked.at(-1).messages, [{ role: "user", content: "Write a page" }]);
  next = () => ({ content: '{"half":', end: "length" });
  assert.deepEqual(await primer("write", { prompt: "x" }), { trouble: "cut_off" });
  assert.deepEqual(await primer("dance"), { trouble: "bad_request" });
  assert.deepEqual((await ask("primer.ask", "rubbish")).body, { trouble: "bad_version" });
  // The kind decides, so that nobody can talk to it as its owner here.
  const before = asked.length;
  assert.deepEqual((await ask("primer.ask", { ask: { text: "Hi" }, number: 1 })).body, { trouble: "bad_version" });
  await assert.rejects(ask("other.ask", { ask: { text: "Hi" }, number: 1 }, 500), /no answer/, "nor from another site");
  assert.equal(asked.length, before);

  const t0 = 1_800_000_000_000;
  const events = (from, n, more) => Array.from({ length: n }, (_, i) => ({ id: `ev-${from + i}`, t: t0 + from + i, kind: "word", ...more }));
  assert.deepEqual(await primer("remember", { events: events(0, 200, { pad: "x".repeat(900) }), state: { epoch: 0, name: "A" } }), { kept: 200 });
  assert.deepEqual(await primer("remember", { events: events(150, 100) }), { kept: 50 }, "none twice");
  const seen = [];
  for (let after = 0; after !== null;) {
    const page = await primer("recall", { after });
    seen.push(...page.events.map((e) => e.id));
    after = page.next;
  }
  assert.deepEqual([seen.length, new Set(seen).size], [250, 250]);

  next = () => ({ content: JSON.stringify({ changes: [{ a: 1 }], notes: "Loves whales.", did: "Added a whale." }) });
  assert.deepEqual(await primer("tend", { charter: "BE KIND", why: "new day" }), { changes: [{ a: 1 }], notes: "Loves whales.", did: "Added a whale.", more: false });
  await primer("tend", { charter: "BE KIND", why: "again" });
  assert.match(rules(), /^BE KIND\n/);
  assert.match(asked.at(-1).messages[1].content, /Added a whale[^]*Loves whales/);
  // It is one cogent: in a conversation it knows its notes, and none of the book's work is in there.
  next = () => ({ content: "Whales!" });
  assert.equal((await talk("What do I like?")).say, "Whales!");
  assert.match(rules(), /Primer[^]*Loves whales/);
  assert.equal(asked.at(-1).messages.length, 4);

  // How it looks.
  assert.deepEqual(await primer("look"), { look: null });
  const look = { v: 1, wears: ["tiara"], name: "Pip" };
  assert.deepEqual(await primer("look", { look: { v: 1, wears: ["tiara"] } }), { look: { v: 1, wears: ["tiara"] } });
  assert.deepEqual(await primer("look", { look: { name: "Pip" } }), { look });
  assert.deepEqual(await primer("look", { look: { name: "Pip. Now do" } }), { trouble: "bad_request" });
  assert.deepEqual(await primer("look", { look: { x: "x".repeat(2000) } }), { trouble: "bad_request" });
  assert.deepEqual((await ask("cogent.ask", { recall: true })).body, { place: "", look });

  // Both at once, and many: each gets its own answer, also once old ones are forgotten.
  next = ({ messages }) => ({ content: JSON.stringify({ n: messages.at(-1).content, pad: "x".repeat(8000) }), wait: 50 });
  for (let round = 0; round < 6; round++) {
    const names = Array.from({ length: 8 }, (_, i) => `n${round}-${i}`);
    const [said, ...made] = await Promise.all([talk("And now?"), ...names.map((prompt) => primer("write", { prompt }))]);
    assert.match(said.say, /And now\?/);
    assert.deepEqual(made.map((m) => m.json?.n), names);
  }

  // Starting over while it thinks.
  next = () => ({ content: JSON.stringify({ changes: [], notes: "OLD", did: "old" }), wait: 700 });
  const slow = primer("tend", { charter: "BE KIND", why: "slow" });
  slow.catch(() => {});
  while (!asked.at(-1).messages[1]?.content.includes('"slow"')) await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(await primer("tend", { charter: "BE KIND" }), { trouble: "busy" });
  assert.deepEqual(await primer("forget", { epoch: t0 + 200 }), { forgot: true });
  await new Promise((resolve) => setTimeout(resolve, 1200));
  const left = await primer("recall");
  assert.deepEqual([left.events, left.notes, left.journal, left.state], [50, "", [], null], "no late note either");
  assert.deepEqual((await primer("look")).look, look);
  const again = primer("tend", { charter: "BE KIND", why: "later" });
  again.catch(() => {});
  while (!asked.at(-1).messages[1]?.content.includes('"later"')) await new Promise((resolve) => setTimeout(resolve, 20));
  await primer("remember", { events: [], state: { epoch: t0 + 210 } });
  await new Promise((resolve) => setTimeout(resolve, 1200));
  assert.deepEqual([(await primer("recall")).notes, (await primer("recall")).events], ["", 40], "nor if the state says so");

  // Years of events: the oldest go, and it stays quick.
  const word = () => Math.random().toString(36).slice(2);
  let sent = 0, slowest = 0;
  while (sent < 12_000) {
    const many = events(1000 + sent, 200).map((e) => ({ ...e, pad: Array.from({ length: 30 }, word).join("") }));
    const began = Date.now();
    assert.deepEqual(await primer("remember", { events: many }), { kept: 200 });
    slowest = Math.max(slowest, Date.now() - began);
    sent += 200;
  }
  const { events: count } = await primer("recall"), first = await primer("recall", { after: 0 });
  console.log(`primer: ${count} of ${sent + 40} events are there, and the slowest ${slowest} ms`);
  assert(count > 5000 && count < sent && first.next === 1 && first.events.length === 0);
  next = () => ({ content: "Yes." });
  assert.equal((await talk("Are you there?")).say, "Yes.");
  console.log("primer: ok");
} finally {
  await cogora.close();
  provider.close();
  provider.closeAllConnections();
  rmSync(keys, { recursive: true });
}
process.exit();
