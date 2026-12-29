// The page asks Cogora where the person's own Cogent is: `node --test dev/whose.test.mjs`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { whose } from "../web/js/babybear/whose.js";

const cogora = new URL("https://cogora.example/");
const answers = (routes) => {
  globalThis.fetch = async (url) => {
    const body = routes[url.pathname];
    return { ok: Boolean(body), json: async () => body };
  };
};

test("it is where Cogora says, else at the old address", async () => {
  const own = "/user/alex/cogent/babybear", old = "/user/alex/cogent";
  answers({ "/v1/connect/cogent": { path: own } });
  assert.equal(await whose(cogora, old), own);
  answers({ "/v1/connect": { state: "visitor", cogent: own } });
  assert.equal(await whose(cogora, old), own);
  answers({ "/v1/connect": { state: "nobody" } });
  assert.equal(await whose(cogora, old), old);
  globalThis.fetch = async () => { throw new Error("offline"); };
  assert.equal(await whose(cogora, old), old);
});
