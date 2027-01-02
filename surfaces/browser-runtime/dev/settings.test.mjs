// Local HTTP integration: production page/controller/fetch/adapter, synthetic cookie accounts.
// NODE_PATH=/tmp/browser-tests/node_modules node surfaces/browser-runtime/dev/settings.test.mjs
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const root = new URL("../", import.meta.url);
const fresh = () => ({ name: "Pip", about: "", pronouns: "", voice: "", standing_instructions: "", memory_paused: false,
  personality: { warmth: .5, curiosity: .5, energy: .5, humor: .5 }, auto_diary: false, diary_time: "", revision: 0 });
const accounts = new Map([["ann", fresh()], ["bob", { ...fresh(), name: "Mo" }]]);
const limits = { name: 24, about: 280, pronouns: 32, voice: 32, standing_instructions: 2000 };
let drop = false, holdWrite = false;
let denied = 0, uncertain = false, malformed = false, held, holding = false, puts = [], gets = 0;
const failures = [];
const server = createServer(async (req, res) => {
  try {
    const account = /account=(\w+)/.exec(req.headers.cookie ?? "")?.[1];
    const json = (status, value) => res.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(value));
    if (req.url === "/v1/connect") return json(200, account ? { state: "account", cogent: account } : { state: "visitor", cogent: "guest" });
    if (req.url === "/v1/connect/settings") {
      if (!account) return json(401, {});
      assert.equal(req.headers.accept, "application/json");
      if (denied) return json(denied, {});
      const saved = accounts.get(account);
      if (req.method === "PUT") {
        assert.equal(req.headers["content-type"], "application/json");
        let text = ""; for await (const part of req) text += part;
        if (Buffer.byteLength(text) > 16384) return json(422, {});
        const patch = JSON.parse(text); puts.push(patch);
        const keys = Object.keys(patch);
        if (keys.some(k => ![...Object.keys(limits), "memory_paused", "if_revision"].includes(k)) ||
            !Number.isSafeInteger(patch.if_revision)) return json(422, {});
        for (const [k, v] of Object.entries(patch)) {
          if (k in limits && (typeof v !== "string" || [...v].length > limits[k])) return json(422, {});
          if (k === "memory_paused" && typeof v !== "boolean") return json(422, {});
        }
        if (patch.if_revision !== saved.revision) return json(409, saved);
        const { if_revision, ...changes } = patch;
        const next = { ...saved, ...changes };
        if (Buffer.byteLength(JSON.stringify(next)) > 8192) return json(422, {});
        if (Object.keys(changes).some(k => changes[k] !== saved[k])) next.revision++;
        accounts.set(account, next);
        if (holdWrite) { holdWrite = false; await new Promise(resolve => { held = resolve; }); }
        if (drop) { drop = false; res.writeHead(200, { "Content-Type": "application/json", "Content-Length": "1000" }); res.write("{"); return setTimeout(() => res.destroy(), 20); }
        if (uncertain) { uncertain = false; return json(503, {}); } // Canonical commit, failed mirror.
        if (malformed) { malformed = false; return res.writeHead(200).end("not JSON"); }
        return json(200, next);
      }
      gets++;
      const snapshot = structuredClone(saved);
      if (holding) { holding = false; await new Promise(resolve => { held = resolve; }); }
      return json(200, snapshot);
    }
    if (req.url === "/v1/connect/growth") return json(200, []);
    if (req.url === "/v1/connect/appearance") return json(200, { avatar: "classic", colors: "original", outfit: null });
    if (req.url === "/v1/connect/sign-out") return json(200, {});
    if (["/", "/settings"].includes(req.url)) {
      const html = (await readFile(new URL("pages/playground.html", root), "utf8")).replaceAll('"LOGO"', '"data:,"');
      return res.writeHead(200, { "Content-Type": "text/html" }).end(html);
    }
    if (req.url === "/runtime/js/babybear/expressions.js") {
      const expressions = await readFile(new URL("../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", root), "utf8");
      return res.writeHead(200, { "Content-Type": "text/javascript" }).end(`export default ${expressions};`);
    }
    if (req.url.startsWith("/runtime/js/") && !req.url.includes("..")) {
      const data = await readFile(new URL(`web/${req.url.slice(9)}`, root)).catch(() => undefined);
      return res.writeHead(data ? 200 : 404, { "Content-Type": "text/javascript" }).end(data);
    }
    res.writeHead(404).end();
  } catch (error) { failures.push(error.stack); res.writeHead(500).end(); }
}).listen(0, "127.0.0.1");
await once(server, "listening");
const url = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
async function person(account, width = 390) {
  const context = await browser.newContext({ viewport: { width, height: 844 }, reducedMotion: "reduce" });
  if (account) await context.addCookies([{ name: "account", value: account, url }]);
  await context.addInitScript(() => {
    // No Wasm/model/backend connection: use the actual runtime action/outcome handler.
    window.workers = [];
    window.Worker = class {
      constructor() { this.sent = []; workers.push(this); }
      postMessage(m) { this.sent.push(m); } terminate() {}
    };
    Object.defineProperty(window.chrome ??= {}, "runtime", { value: { connect: () => ({
      postMessage() {}, onDisconnect: { addListener() {} }, onMessage: { addListener(tell) { queueMicrotask(() => tell({ running: true, yours: true })); } },
    }) } });
  });
  const page = await context.newPage(), errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(url); await page.locator("body.ready").waitFor();
  return { context, page, errors };
}
// Optional compiled, real page_bridge guest: router.message -> page capability ->
// production browser adapter -> runtime.inbox -> correlated router.send page.reply.
let guestBridge, bridgeLines;
if (process.env.PAGE_BRIDGE_GUEST) {
  guestBridge = spawn(process.env.PAGE_BRIDGE_GUEST, ["--ignored", "--exact", "page_bridge::tests::browser_roundtrip_fixture", "--nocapture"], { stdio: ["pipe", "pipe", "inherit"] });
  bridgeLines = createInterface({ input: guestBridge.stdout })[Symbol.asyncIterator]();
}
async function guestCommand(command) {
  guestBridge.stdin.write(JSON.stringify(command) + "\n");
  for (;;) {
    const { value, done } = await bridgeLines.next();
    if (done) throw new Error("Guest bridge ended without an answer");
    if (value.startsWith("BRIDGE:")) return JSON.parse(value.slice(7));
  }
}
let next = 0;
async function bridge(page, lines, capability = "page.act", raw) {
  const id = String(++next);
  let args = capability === "page.act" ? { payload_json: raw ?? JSON.stringify({ lines }) } : {};
  if (guestBridge) {
    const actions = await guestCommand(capability === "page.act" ? { op: "act", payload_json: args.payload_json } : { op: "describe" });
    // The guest itself refuses oversized requests before reaching the page.
    if (actions[0]?.[0] === "router.send") return JSON.parse(actions[0][1].payload_json);
    assert.equal(actions[0][0], capability); args = actions[0][1];
  }
  await page.evaluate(({ id, capability, args }) => {
    workers[0].onmessage({ data: { type: "action", action: { id, correlation_id: id, capability,
      args } } });
  }, { id, capability, args });
  await page.waitForFunction(id => workers[0].sent.some(m => m.type === "outcome" && m.outcome.id === id), id);
  const outcome = await page.evaluate(id => workers[0].sent.find(m => m.type === "outcome" && m.outcome.id === id).outcome, id);
  if (!guestBridge) return outcome;
  const replies = await guestCommand({ op: "outcome", outcome });
  assert.equal(replies.length, 1); assert.equal(replies[0][0], "router.send");
  assert.equal(replies[0][1].kind, "page.reply");
  return JSON.parse(replies[0][1].payload_json);
}
const act = async (page, lines) => {
  const out = await bridge(page, lines);
  assert.equal(out.status, "succeeded", JSON.stringify(out));
  return JSON.parse(out.result.payload_json);
};
const status = page => page.locator("#settings-status").textContent();
const waitStatus = (page, text) => page.waitForFunction(text => document.getElementById("settings-status").textContent.includes(text), text);
try {
  const guest = await person();
  assert.equal(await guest.page.locator("#tab-settings").isVisible(), false);
  assert.equal((await act(guest.page, ["navigate settings", "setting about leak", "settings-save"])).did, 0);
  assert.equal(gets, 0);
  const { page, context, errors } = await person("ann");
  await page.getByRole("tab", { name: "Settings", exact: true }).click();
  await waitStatus(page, "loaded");
  assert.equal(await page.locator("#setting-name").inputValue(), "Pip");
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.locator("#setting-about").fill("Synthetic private draft");
  await page.locator("#setting-memory_paused").check();
  const before = accounts.get("ann").revision;
  await page.locator("#settings-save").click(); await waitStatus(page, "saved");
  assert.deepEqual(puts.at(-1), { about: "Synthetic private draft", memory_paused: true, if_revision: before });
  assert.equal(accounts.get("ann").revision, before + 1);
  await page.reload(); await page.locator("body.ready").waitFor();
  assert.deepEqual(await act(page, ["navigate settings"]), { did: 1, missed: [] });
  assert.equal(await page.locator("#setting-about").inputValue(), "Synthetic private draft");
  assert.equal(await page.locator("#setting-memory_paused").isChecked(), true);
  const description = await bridge(page, [], "page.describe");
  assert.ok(Buffer.byteLength(description.result.text) <= 12288);
  assert.doesNotMatch(description.result.text, /Synthetic private draft/);
  let result = await act(page, ["setting name Juniper", "setting about Only synthetic", "setting pronouns they/them", "setting voice calm", "setting instructions Be concise", "settings-save"]);
  assert.equal(result.did, 6);
  assert.equal(await page.locator("#title h1.owner").textContent(), "Juniper");
  assert.equal(accounts.get("ann").standing_instructions, "Be concise");
  const count = puts.length;
  assert.equal((await act(page, ["settings-save"])).did, 0);
  assert.equal(puts.length, count);
  // Every cap is Unicode characters rather than UTF-16 units.
  for (const [field, cap] of Object.entries(limits)) {
    const word = field === "name" ? "𐐀" : "🐝";
    const command = field === "standing_instructions" ? "instructions" : field;
    assert.equal((await act(page, [`setting ${command} ${word.repeat(cap)}`])).did, 1);
    assert.equal((await act(page, [`setting ${command} ${word.repeat(cap + 1)}`])).did, 0);
    assert.equal((await act(page, [`setting ${command} ${field === "name" ? "Pip" : ""}`])).did, 1);
  }
  // Four-byte instructions fit their character cap but not a complete settings object.
  await act(page, ["setting instructions " + "🐝".repeat(2000)]);
  // One action line is bounded to 4096 JS units; the settings object is bounded separately.
  await page.locator("#setting-standing_instructions").fill("🐝".repeat(2000));
  await page.locator("#settings-save").click();
  await waitStatus(page, "too large");
  await page.locator("#setting-standing_instructions").fill("Local instructions");
  assert.equal((await act(page, ["settings-save"])).did, 1);
  await act(page, ["setting instructions My retained edit"]);
  // A stale revision gets full current settings, not an error envelope.
  accounts.get("ann").voice = "elsewhere"; accounts.get("ann").revision++;
  result = await act(page, ["settings-save"]); assert.equal(result.did, 0);
  await waitStatus(page, "changed elsewhere");
  assert.equal(await page.locator("#setting-standing_instructions").inputValue(), "My retained edit");
  const writes = puts.length;
  assert.equal((await act(page, ["settings-save"])).did, 0); assert.equal(puts.length, writes);
  await page.locator("#settings-reconcile").click();
  assert.equal(await page.locator("#setting-voice").inputValue(), "elsewhere");
  assert.equal((await act(page, ["settings-save"])).did, 1);
  // Honest errors, retained drafts, mandatory refetch before any retry.
  for (const code of [401, 403, 404, 422, 503]) {
    await act(page, [`setting about denied-${code}`]); denied = code;
    assert.equal((await act(page, ["settings-save"])).did, 0);
    assert.doesNotMatch(await status(page), /Settings saved/);
    assert.equal(await page.locator("#setting-about").inputValue(), `denied-${code}`);
    denied = 0; const n = puts.length;
    assert.equal((await act(page, ["settings-save"])).did, 0); assert.equal(puts.length, n);
    await act(page, ["settings-refresh", "settings-reconcile"]);
  }
  uncertain = true;
  assert.equal((await act(page, ["settings-save"])).did, 0);
  assert.equal(accounts.get("ann").about, "denied-503");
  assert.match(await status(page), /may have committed/);
  await act(page, ["settings-refresh", "settings-reconcile"]);
  assert.equal((await act(page, ["settings-save"])).did, 0); // Already committed: no redundant write.
  malformed = true;
  assert.equal((await act(page, ["setting about malformed response", "settings-save"])).did, 1);
  assert.doesNotMatch(await status(page), /Settings saved/);
  await act(page, ["settings-refresh", "settings-reconcile"]);
  drop = true;
  assert.equal((await act(page, ["setting about disconnected save", "settings-save"])).did, 1);
  assert.match(await status(page), /may have committed/);
  const droppedWrites = puts.length;
  assert.equal((await act(page, ["settings-save"])).did, 0); assert.equal(puts.length, droppedWrites);
  await act(page, ["settings-refresh", "settings-reconcile"]);
  holdWrite = true;
  const saving = act(page, ["setting about held acknowledgement", "settings-save"]);
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held); assert.equal(await status(page), "Saving…");
  assert.equal(await page.locator("#settings-save").isDisabled(), true);
  held(); held = undefined;
  assert.equal((await saving).did, 2); assert.equal(await status(page), "Settings saved.");
  assert.equal((await act(page, Array(41).fill("setting voice calm"))).did, 40);
  assert.equal((await act(page, ["setting instructions " + "x".repeat(4097)])).did, 0);
  await page.evaluate(() => Object.defineProperty(document, 'hidden', { configurable: true, value: true }));
  assert.equal((await bridge(page, ["settings-save"])).status, "failed");
  await page.evaluate(() => delete document.hidden);
  // Strict fixture itself rejects unknown keys, malformed types and denied writes.
  for (const patch of [{ revision: 2, if_revision: 0 }, { personality: {}, if_revision: 0 }, { memory_paused: "yes", if_revision: 0 }]) {
    assert.equal(await page.evaluate(async patch => (await fetch('/v1/connect/settings', { method: 'PUT',
      headers: { Accept: 'application/json', 'Content-Type': 'application/json' }, body: JSON.stringify(patch) })).status, patch), 422);
  }
  const same = accounts.get("ann").revision;
  const noOp = await page.evaluate(async revision => (await fetch('/v1/connect/settings', { method: 'PUT',
    headers: { Accept: 'application/json', 'Content-Type': 'application/json' }, body: JSON.stringify({ if_revision: revision }) })).json(), same);
  assert.equal(noOp.revision, same);
  assert.equal((await bridge(page, [], "page.act", '{"lines":')).status, "failed");
  assert.equal((await bridge(page, [], "page.act", JSON.stringify({ lines: ["🐝".repeat(5000)] }))).status, "failed");
  // Cogora says that the settings changed elsewhere: the shown panel follows, and keeps
  // focus, drafts, newer writes and uncertain saves as they are.
  const changed = (kind = "settings") => page.evaluate(({ kind, revision }) =>
    workers[0].onmessage({ data: { type: "connect_changed", kind, revision } }), { kind, revision: accounts.get("ann").revision });
  const elsewhere = changes => { const saved = accounts.get("ann"); Object.assign(saved, changes); saved.revision++; };
  const settled = async before => {
    for (let i = 0; gets === before && i < 100; i++) await page.waitForTimeout(10);
    assert.ok(gets > before); await page.waitForTimeout(100);
  };
  const holds = async () => { for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10); assert.ok(held); };
  const release = async () => { held(); held = undefined; await page.waitForTimeout(100); };
  await act(page, ["settings-refresh", "settings-reconcile", "settings-save"]); // No draft is left.
  await page.locator("#setting-about").focus();
  const shown = await status(page);
  elsewhere({ about: "Changed on the Mac" });
  await changed();
  await page.waitForFunction(() => document.getElementById("setting-about").value === "Changed on the Mac");
  assert.equal(await page.evaluate(() => document.activeElement.id), "setting-about");
  assert.equal(await status(page), shown);
  let read = gets;
  await changed(); await page.waitForTimeout(100); // A revision that is here already.
  assert.equal(gets, read);
  elsewhere({ voice: "while typing" }); holding = true;
  await changed(); await holds();
  assert.equal(await page.locator("#setting-about").isDisabled(), false);
  await page.locator("#setting-about").fill("Typed during the read");
  await release(); await waitStatus(page, "draft is still here");
  assert.equal(await page.locator("#setting-about").inputValue(), "Typed during the read");
  assert.equal(await page.evaluate(() => document.activeElement.id), "setting-about");
  await page.locator("#settings-reconcile").click();
  elsewhere({ voice: "older snapshot" }); holding = true;
  await changed(); await holds();
  await page.locator("#settings-refresh").click(); await waitStatus(page, "draft is still here");
  await page.locator("#settings-reconcile").click();
  assert.equal((await act(page, ["settings-save"])).did, 1);
  await release();
  assert.equal(await status(page), "Settings saved.");
  assert.equal(await page.locator("#setting-about").inputValue(), "Typed during the read");
  await page.locator("#setting-about").fill("Not yet saved");
  read = gets; denied = 503;
  elsewhere({ voice: "unreachable" }); await changed(); await page.waitForTimeout(200); denied = 0;
  assert.equal(await page.locator("#setting-about").inputValue(), "Not yet saved");
  uncertain = true;
  assert.equal((await act(page, ["settings-refresh", "settings-reconcile", "settings-save"])).did, 2);
  await waitStatus(page, "may have committed");
  read = gets; elsewhere({ voice: "after the doubt" });
  await changed(); await page.waitForTimeout(100);
  assert.equal(gets, read);
  await act(page, ["settings-refresh", "settings-reconcile"]);
  read = gets; elsewhere({ voice: "unshown" });
  await changed("diary"); await page.waitForTimeout(100);
  assert.equal(gets, read);
  await act(page, ["navigate talk"]);
  read = gets; await changed(); await page.waitForTimeout(100);
  assert.equal(gets, read);
  assert.equal((await act(page, ["setting about hidden", "settings-save"])).did, 0);
  assert.equal((await act(page, ["weather snow"])).did, 1);
  assert.equal(await page.locator("#world").getAttribute("data-weather"), "snow");
  // Held GET from one cookie account cannot paint into another account's page.
  holding = true;
  await page.locator("#tab-settings").click();
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held);
  await context.addCookies([{ name: "account", value: "bob", url }]);
  held(); held = undefined;
  await page.waitForFunction(() => document.getElementById('tab-settings').hidden);
  assert.equal(await page.locator("#setting-about").inputValue(), "");
  await page.reload(); await page.locator("body.ready").waitFor();
  await act(page, ["navigate settings"]);
  assert.equal(await page.locator("#setting-name").inputValue(), "Mo");
  assert.equal(await page.locator("#setting-about").inputValue(), "");
  holding = true;
  const pending = bridge(page, ["settings-refresh"]);
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  await page.evaluate(() => workers[0].onmessage({ data: { type: 'status', event: 'signed-out' } }));
  held(); held = undefined; await pending;
  assert.equal(await page.locator("#setting-name").inputValue(), "");
  assert.equal(await page.locator("#tab-settings").isVisible(), false);
  await context.clearCookies();
  await page.reload(); await page.locator("body.ready").waitFor();
  assert.equal(await page.locator("#tab-settings").isVisible(), false);
  assert.equal(await page.locator("#setting-about").inputValue(), "");
  assert.ok(await page.locator("#papers").isVisible());
  assert.deepEqual(errors, []); assert.deepEqual(failures, []);
  await context.close(); await guest.context.close();
  console.log("Settings HTTP/page action integration: passed");
} finally { guestBridge?.stdin.end(); held?.(); await browser.close(); server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }
