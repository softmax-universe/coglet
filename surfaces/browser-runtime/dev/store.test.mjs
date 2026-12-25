// Storing the templates of Softmax Connect again, against a real cogorad:
//
//   node dev/store.test.mjs COGORAD COGORA_ADAPTER
//
// Run build.sh first.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { serve, USER } from "./server.mjs";
import { storeConnect } from "./store.mjs";

const [cogorad, adapter] = process.argv.slice(2);
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({ cogorad, accounts: "http://localhost:1", chat: { adapter, key: `${keys}/key`, url: "http://127.0.0.1:1" } });
const { call } = cogora, home = `/user/${USER}/connect`, NAMES = ["visitor", "adopted", "face"];

const said = [], log = console.log;
/** Stores them as the command does, and keeps what it prints. */
const again = async (only, { chat = "chat-model", at = home, through = call } = {}) => {
  said.length = 0;
  console.log = (line) => said.push(line);
  try { return await storeConnect(through, at, chat, "chat-model", only); } finally { console.log = log; }
};
const read = async (name) => {
  const { status, body } = await call("GET", `/v1/coglets${home}/${name}`);
  assert.equal(status, 200);
  return body;
};
const patch = async (name, change) => {
  const { status, body } = await call("PATCH", `/v1/coglets${home}/${name}`, change);
  assert.equal(status, 200, JSON.stringify(body));
};
const code = async () => Object.fromEntries(await Promise.all(NAMES.map(async (name) => {
  const { revision, adapter_bindings } = await read(name);
  return [name, { revision, adapter_bindings }];
})));

try {
  const fresh = await code();
  // Each has older code, and nothing to ask a model with.
  const { body: { revision } } = await call("GET", `/v1/coglets/user/${USER}/demo/echo`);
  const older = { revision, adapter_bindings: {} };
  for (const name of NAMES) await patch(name, older);

  await again("adopted");
  assert.deepEqual(await code(), { visitor: older, adopted: fresh.adopted, face: older }, "only that one is stored");
  assert.equal(said.length, 1);
  const [, route, body] = /PATCH (\S+) (.+)$/.exec(said[0]);
  assert.ok(said[0].includes(revision));
  assert.equal((await call("PATCH", route, JSON.parse(body))).status, 200);
  assert.deepEqual((await code()).adopted, older, "what it prints puts the old one back");

  // `root` is only told, and cannot be set.
  const { limits, management: { root, ...management } } = await read("adopted");
  const without = ({ "chat.step": _, ...rest }) => rest;
  for (const [change, where] of [
    [{ limits: without(limits) }, "limits"],
    [{ management: { ...management, limits: without(management.limits) } }, "management.limits"],
  ]) {
    await patch("adopted", change);
    for (const only of ["adopted", undefined]) {
      await assert.rejects(again(only), (e) => e.message.includes(`no limit on chat.step in ${where}, `));
      assert.deepEqual(await code(), { visitor: older, adopted: older, face: older }, "nothing is stored, not even another one");
      assert.deepEqual(said, []);
    }
    await again("visitor");
    await patch("visitor", older);
    await patch("adopted", { limits, management });
  }

  const slow = async (method, path, sent) => {
    if (method === "PATCH") await patch("adopted", { revision: fresh.face.revision });
    return call(method, path, sent);
  };
  await assert.rejects(again("adopted", { through: slow }), /409/);
  assert.equal((await read("adopted")).revision, fresh.face.revision, "what somebody else stores in the meantime stays");
  await patch("adopted", older);

  // It was not there when it looked.
  const blind = (method, path, sent) => method === "GET" && path.includes("/coglets/") ? { status: 404 } : call(method, path, sent);
  await assert.rejects(again("adopted", { through: blind }), /409/);
  assert.deepEqual((await code()).adopted, older);

  await again();
  assert.deepEqual(await code(), fresh);
  assert.equal(said.length, 3);
  await assert.rejects(again("nobody"), /no template 'nobody'/);

  for (const only of ["adopted", undefined]) {
    await assert.rejects(again(only, { chat: "chat-modle" }), /no adapter 'chat-modle'.*Nothing was stored/);
    assert.deepEqual(await code(), fresh, "none loses an adapter");
  }
  const at = `/user/${USER}/other`;
  assert.deepEqual(await again("visitor", { chat: "chat-modle", at }), ["chat-modle"]);
  assert.deepEqual(said, [`${at}/visitor is not there. It is made new.`]);

  const command = (...args) => spawnSync(process.execPath, [fileURLToPath(new URL("store.mjs", import.meta.url)), ...args], {
    encoding: "utf8", env: { ...process.env, COGORA_URL: "http://127.0.0.1:1", COGORA_TOKEN: "none" },
  });
  for (const args of [["connect", home, "--only", "nobody"], ["cogent", home, "--only", "adopted"], ["connect", "--only", "adopted"], ["connect", home, "adopted"]]) {
    const { status, stderr } = command(...args);
    assert.equal(status, 2, stderr);
    assert.match(stderr, /--only visitor\|adopted\|face/);
  }
  log("store: ok");
} finally {
  await cogora.close();
  rmSync(keys, { recursive: true });
}
