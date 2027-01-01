// The spending cap of dev/character.mjs against a made-up provider on this computer:
//
//   node --test dev/budget.test.mjs
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { after, test } from "node:test";
import { budget, PRICE } from "./budget.mjs";

const asked = [];
let cost; // what the provider charges for a request, or undefined if it does not say
const server = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  asked.push(JSON.parse(body));
  const charged = cost?.(body, asked.at(-1));
  await new Promise((resolve) => setTimeout(resolve, 20)); // So that requests overlap.
  response.end(JSON.stringify(charged === undefined ? {} : { usage: { cost: charged } }));
}).listen(0, "127.0.0.1");
await once(server, "listening");
after(() => { server.closeAllConnections(); server.close(); });
const url = `http://127.0.0.1:${server.address().port}/`;
/** All that the limits allow: a token for each byte and the longest answer, at the top price. */
const most = (body, { max_tokens }) => (Buffer.byteLength(body) * PRICE.prompt + max_tokens * PRICE.completion) / 1e6;
const request = { messages: [{ role: "user", content: "x".repeat(20_000) }], max_completion_tokens: 100_000,
  n: 8, plugins: [{ id: "web" }] };

for (const [how, together] of [["one after another", false], ["at once", true]]) {
  test(`the cap holds for the dearest answers ${how}`, async () => {
    cost = most;
    asked.length = 0;
    const made = budget({ dollars: 1, model: "made/up", key: "test-key", url });
    const all = [];
    for (let i = 0; i < 20; i++) {
      const one = made.ask(request);
      all.push(together ? one : await one);
    }
    const statuses = (await Promise.all(all)).map(({ status }) => status);
    assert.ok(made.spent() <= 1 && made.spent() > 0.5, `spent ${made.spent()}`);
    assert.equal(statuses.filter((status) => status === 200).length, asked.length);
    assert.ok(asked.length < 20 && statuses.includes(429));
    const [sent] = asked;
    assert.deepEqual([sent.max_tokens, sent.n, sent.plugins, sent.max_completion_tokens], [3000, undefined, undefined, undefined]);
    assert.deepEqual(sent.provider.max_price, { ...PRICE, request: 0 });
  });
}

test("an answer that does not say its cost counts as the dearest", async () => {
  cost = () => undefined;
  const made = budget({ dollars: 1, model: "made/up", key: "test-key", url });
  await made.ask(request);
  assert.ok(made.spent() > 0.17, `spent ${made.spent()}`);
});
