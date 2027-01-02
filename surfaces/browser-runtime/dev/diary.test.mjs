// Synthetic loopback HTTP integration, not service-executable/live qualification.
// Production controller, fetch, composite dispatcher and optional real page_bridge guest.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const root = new URL("../", import.meta.url), cap = { title: 120, mood: 32, body: 6144, owner_note: 1024 };
const accounts = new Map([["ann", { entries: [], future: true }], ["bob", { entries: [] }]]);
let serial = 0, writes = 0, denied = 0, drop = false, conflict = false, malformed = false, hold = false, held;
const failures = [];
const server = createServer(async (req, res) => {
  try {
    const account = /account=(\w+)/.exec(req.headers.cookie ?? "")?.[1];
    const json = (status, value) => res.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(value));
    if (req.url === "/v1/connect") return json(200, account ? { state: "account", cogent: account } : { state: "visitor", cogent: "guest" });
    if (req.url.startsWith("/v1/connect/diary")) {
      if (!accounts.has(account)) return json(401, {});
      assert.equal(req.headers.accept, "application/json");
      if (denied) return json(denied, {});
      const saved = accounts.get(account);
      if (req.method === "GET") {
        const snapshot = structuredClone(saved);
        if (hold) { hold = false; await new Promise(resolve => { held = resolve; }); }
        return json(200, malformed ? { entries: [null] } : snapshot);
      }
      assert.equal(req.headers["content-type"], "application/json");
      let text = ""; for await (const part of req) text += part;
      if (Buffer.byteLength(text) > 16384) return json(413, {});
      const body = JSON.parse(text); writes++;
      if (conflict) { conflict = false; return json(409, {}); }
      const next = structuredClone(saved);
      if (req.method === "POST" && req.url === "/v1/connect/diary") {
        if (Object.keys(body).some(key => !Object.hasOwn(cap, key)) || typeof body.body !== "string" || !body.body) return json(422, {});
        for (const [key, limit] of Object.entries(cap)) if (body[key] !== undefined && (typeof body[key] !== "string" || Buffer.byteLength(body[key]) > limit)) return json(422, {});
        next.entries.push({ title: "", mood: "", owner_note: "", ...body, id: String(++serial).padStart(24, "a"), ts_ms: serial, pinned: false, future: "preserve" });
        while (next.entries.length > 90 || Buffer.byteLength(JSON.stringify(next)) > 131072) {
          const index = next.entries.findIndex(entry => !entry.pinned);
          if (index < 0 || index === next.entries.length - 1) return json(409, {});
          next.entries.splice(index, 1);
        }
      } else if (req.method === "PATCH") {
        const entry = next.entries.find(entry => req.url === `/v1/connect/diary/${entry.id}`);
        if (!entry) return json(404, {});
        if (Object.keys(body).some(key => !["pinned", "owner_note"].includes(key)) ||
          (body.pinned != null && typeof body.pinned !== "boolean") ||
          (body.owner_note != null && (typeof body.owner_note !== "string" || Buffer.byteLength(body.owner_note) > 1024))) return json(422, {});
        for (const [key, value] of Object.entries(body)) if (value !== null) entry[key] = value;
        if (Buffer.byteLength(JSON.stringify(next)) > 131072) return json(409, {});
      } else return json(404, {});
      accounts.set(account, next);
      if (hold) { hold = false; await new Promise(resolve => { held = resolve; }); }
      if (drop) { drop = false; res.writeHead(200, { "Content-Type": "application/json", "Content-Length": "1000" }); res.write("{"); return setTimeout(() => res.destroy(), 20); }
      return json(200, next); // FULL Diary on both writes.
    }
    if (req.url === "/v1/connect/growth") return json(200, []);
    if (req.url === "/v1/connect/appearance") return json(200, { avatar: "classic", colors: "original", outfit: null });
    if (["/", "/diary"].includes(req.url)) return res.writeHead(200, { "Content-Type": "text/html" }).end((await readFile(new URL("pages/playground.html", root), "utf8")).replaceAll('"LOGO"', '"data:,"'));
    if (req.url === "/runtime/js/babybear/expressions.js") return res.writeHead(200, { "Content-Type": "text/javascript" }).end(`export default ${await readFile(new URL("../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", root), "utf8")};`);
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
async function person(account) {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, reducedMotion: "reduce" });
  if (account) await context.addCookies([{ name: "account", value: account, url }]);
  await context.addInitScript(() => {
    window.workers = [];
    window.Worker = class { constructor() { this.sent = []; workers.push(this); } postMessage(m) { this.sent.push(m); } terminate() {} };
    Object.defineProperty(window.chrome ??= {}, "runtime", { value: { connect: () => ({ postMessage() {}, onDisconnect: { addListener() {} },
      onMessage: { addListener(tell) { queueMicrotask(() => tell({ running: true, yours: true })); } } }) } });
  });
  const page = await context.newPage(), errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(url); await page.locator("body.ready").waitFor();
  return { context, page, errors };
}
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
    if (actions[0]?.[0] === "router.send") return JSON.parse(actions[0][1].payload_json);
    assert.equal(actions[0][0], capability); args = actions[0][1];
  }
  await page.evaluate(({ id, capability, args }) => workers[0].onmessage({ data: { type: "action", action: { id, correlation_id: id, capability, args } } }), { id, capability, args });
  await page.waitForFunction(id => workers[0].sent.some(m => m.type === "outcome" && m.outcome.id === id), id);
  const outcome = await page.evaluate(id => workers[0].sent.find(m => m.type === "outcome" && m.outcome.id === id).outcome, id);
  if (!guestBridge) return outcome;
  const replies = await guestCommand({ op: "outcome", outcome });
  assert.equal(replies.length, 1); assert.equal(replies[0][0], "router.send"); assert.equal(replies[0][1].kind, "page.reply");
  return JSON.parse(replies[0][1].payload_json);
}
const act = async (page, lines) => {
  const out = await bridge(page, lines); assert.equal(out.status, "succeeded", JSON.stringify(out));
  assert.ok(Buffer.byteLength(out.result.payload_json) <= 16384); return JSON.parse(out.result.payload_json);
};
const status = page => page.locator("#diary-status").textContent();
const waitStatus = (page, text) => page.waitForFunction(text => document.getElementById("diary-status").textContent.includes(text), text);
const raw = (page, method, path, body) => page.evaluate(async ({ method, path, body }) => {
  const response = await fetch(`/v1/connect/diary${path}`, { method, headers: { Accept: "application/json", "Content-Type": "application/json" }, body: JSON.stringify(body) });
  return { status: response.status, value: await response.json() };
}, { method, path, body });
try {
  const guest = await person();
  assert.equal(await guest.page.locator("#tab-diary").isVisible(), false);
  assert.equal((await act(guest.page, ["navigate diary", "diary-draft body forbidden", "diary-create"])).did, 0);
  assert.equal(writes, 0);
  const { page, context, errors } = await person("ann");
  await page.getByRole("tab", { name: "Diary", exact: true }).click(); await waitStatus(page, "loaded");
  await page.locator("#diary-title").fill("Synthetic title"); await page.locator("#diary-body").fill("<img src=x onerror=alert(1)> private body");
  await page.locator("#diary-mood").fill("calm"); await page.locator("#diary-owner_note").fill("private note");
  await page.locator("#diary-create").click(); await waitStatus(page, "saved");
  let entry = accounts.get("ann").entries[0]; const id = entry.id;
  assert.equal(entry.body, "<img src=x onerror=alert(1)> private body");
  assert.equal(await page.locator("#diary-entries img").count(), 0);
  await page.locator("#diary-entries button").first().click(); await waitStatus(page, "saved");
  assert.equal(accounts.get("ann").entries[0].pinned, true);
  await page.locator("#diary-entries textarea").fill("UI note"); await page.getByRole("button", { name: "Save note", exact: true }).click();
  await waitStatus(page, "saved"); assert.equal(accounts.get("ann").entries[0].owner_note, "UI note");
  await page.reload(); await page.locator("body.ready").waitFor();
  assert.equal((await act(page, ["navigate diary"])).did, 1);
  assert.equal(await page.locator("#diary-entries textarea").inputValue(), "UI note");
  assert.equal((await act(page, [`diary-pin ${id} false`, `diary-note ${id} adapter note`, "diary-draft body From adapter", "diary-create"])).did, 4);
  assert.equal(accounts.get("ann").entries.length, 2); assert.equal(accounts.get("ann").future, true);
  assert.equal(accounts.get("ann").entries[0].future, "preserve");
  const description = (await bridge(page, [], "page.describe")).result.text;
  assert.ok(Buffer.byteLength(description) <= 12288); assert.match(description, new RegExp(id));
  assert.doesNotMatch(description, /private body|adapter note|Synthetic title|From adapter/);
  assert.equal(await page.evaluate(() => [localStorage, sessionStorage].some(store => Object.values(store).some(value => /private body|adapter note|From adapter/.test(value)))), false);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  for (const [key, limit] of Object.entries(cap)) {
    await page.locator(`#diary-${key}`).fill("🐝".repeat(limit / 4));
    assert.equal(await page.locator(`#diary-${key}`).getAttribute("aria-invalid"), "false");
    await page.locator(`#diary-${key}`).fill("🐝".repeat(limit / 4) + "x");
    assert.equal(await page.locator("#diary-create").isDisabled(), true);
    await page.locator(`#diary-${key}`).fill(key === "body" ? "draft retained" : "");
  }
  for (const [key, limit] of Object.entries(cap)) await page.locator(`#diary-${key}`).fill("🐝".repeat(limit / 4));
  assert.equal((await act(page, ["diary-create"])).did, 1); // All exact UTF-8 caps in a real HTTP POST.
  assert.equal(Buffer.byteLength(accounts.get("ann").entries.at(-1).body), 6144);
  await act(page, ["diary-draft body draft retained"]);
  assert.equal((await act(page, [`diary-note ${id} ${"🐝".repeat(257)}`])).did, 0);
  assert.equal((await act(page, ["diary-draft title " + "x".repeat(4097)])).did, 0);
  assert.equal((await act(page, Array(41).fill("diary-draft mood calm"))).did, 40);
  assert.equal((await bridge(page, [], "page.act", JSON.stringify({ lines: ["🐝".repeat(5000)] }))).status, "failed");
  for (const code of [401, 403, 404, 413, 422]) {
    denied = code; assert.equal((await act(page, ["diary-create"])).did, 0);
    assert.doesNotMatch(await status(page), /Diary saved/); assert.equal(await page.locator("#diary-body").inputValue(), "draft retained");
    denied = 0; const before = writes;
    assert.equal((await act(page, ["diary-create"])).did, 0); assert.equal(writes, before);
    await act(page, ["diary-refresh", "diary-reconcile"]);
  }
  conflict = true;
  assert.equal((await act(page, ["diary-create"])).did, 0); assert.match(await status(page), /Current diary fetched/);
  const conflictWrites = writes;
  assert.equal((await act(page, ["diary-create"])).did, 0); assert.equal(writes, conflictWrites);
  await act(page, ["diary-reconcile"]);
  drop = true;
  assert.equal((await act(page, ["diary-create"])).did, 0); assert.match(await status(page), /may have committed/);
  const afterDrop = accounts.get("ann").entries.length, droppedWrites = writes;
  assert.equal((await act(page, ["diary-create"])).did, 0); assert.equal(writes, droppedWrites);
  await act(page, ["diary-refresh"]);
  assert.equal(await page.locator("#diary-entries li").count(), afterDrop);
  assert.equal((await act(page, ["diary-create"])).did, 0); // Fetch alone does not authorize duplicate POST.
  await act(page, ["diary-reconcile", "diary-draft body Intentionally new"]);
  hold = true; const saving = act(page, ["diary-create"]);
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held); assert.equal(await status(page), "Saving diary…");
  assert.equal(await page.locator("#diary-create").isDisabled(), true);
  held(); held = undefined; assert.equal((await saving).did, 1);
  for (const body of [{ body: "" }, { body: "ok", title: "x".repeat(121) }, { body: "x".repeat(6145) }, { body: "ok", unknown: true }]) assert.equal((await raw(page, "POST", "", body)).status, 422);
  assert.equal((await raw(page, "POST", "", { body: "x".repeat(17000) })).status, 413);
  for (const body of [{ title: "no" }, { body: "no" }, { mood: "no" }, { pinned: 1 }, { unknown: true }, { owner_note: "🐝".repeat(257) }]) assert.equal((await raw(page, "PATCH", `/${id}`, body)).status, 422);
  const unchanged = accounts.get("ann").entries[0];
  assert.equal((await raw(page, "PATCH", `/${id}`, { pinned: null, owner_note: null })).status, 200);
  assert.deepEqual(accounts.get("ann").entries[0], unchanged);
  const bob = await person("bob"); await act(bob.page, ["navigate diary"]);
  assert.equal(await bob.page.locator("#diary-entries li").count(), 0);
  assert.equal((await raw(bob.page, "PATCH", `/${id}`, { pinned: true })).status, 404);
  assert.equal((await act(bob.page, [`diary-pin ${id} true`])).did, 0);
  // Full-response replacement, server count/byte retention, and refusal when all are pinned.
  const seed = i => ({ id: String(i).padStart(24, "b"), ts_ms: i, title: "", mood: "", body: "x", owner_note: "", pinned: false });
  accounts.set("ann", { entries: Array.from({ length: 90 }, (_, i) => seed(i)) }); serial = 100;
  accounts.get("ann").entries[0].pinned = true;
  await act(page, ["diary-refresh", "diary-draft body retention", "diary-create"]);
  assert.equal(accounts.get("ann").entries.length, 90); assert.equal(await page.locator("#diary-entries li").count(), 90);
  assert.equal(accounts.get("ann").entries[0].id, seed(0).id); assert.equal(accounts.get("ann").entries[1].id, seed(2).id);
  accounts.set("ann", { entries: Array.from({ length: 20 }, (_, i) => ({ ...seed(i), body: "x".repeat(6144), owner_note: "n".repeat(200) })) });
  assert.equal((await act(page, ["diary-refresh"])).did, 1);
  await page.locator("#diary-body").fill("x".repeat(6144));
  assert.equal((await act(page, ["diary-create"])).did, 1);
  assert.equal(accounts.get("ann").entries.length, 20); // Bytes, not the 90-entry cap, evicted one.
  assert.ok(Buffer.byteLength(JSON.stringify(accounts.get("ann"))) <= 131072);
  assert.equal(await page.locator("#diary-entries li").count(), accounts.get("ann").entries.length);
  accounts.set("ann", { entries: Array.from({ length: 90 }, (_, i) => ({ ...seed(i), pinned: true })) });
  await act(page, ["diary-refresh", "diary-draft body no capacity"]);
  assert.equal((await act(page, ["diary-create"])).did, 0); assert.equal(accounts.get("ann").entries.length, 90);
  malformed = true;
  assert.equal((await act(page, ["diary-refresh"])).did, 0); assert.match(await status(page), /Invalid/); malformed = false;
  await page.locator("#diary-entries .diary-body").first().hover();
  const privatePointer = await page.evaluate(async () => {
    const { Pointer } = await import('/runtime/js/playground/pointer.js');
    const pointer = new Pointer(() => true);
    return pointer.name(document.querySelector('#diary-entries .diary-body'), 0, 0);
  });
  assert.equal(privatePointer, undefined);
  // Cogora says that the diary changed: the shown panel follows, and keeps focus, drafts,
  // newer writes and uncertain saves as they are.
  let reads = 0;
  page.on("request", request => { if (request.method() === "GET" && request.url().endsWith("/v1/connect/diary")) reads++; });
  const changed = () => page.evaluate(() => workers[0].onmessage({ data: { type: "connect_changed", kind: "diary", revision: 1 } }));
  const elsewhere = body => { const entries = accounts.get("ann").entries; entries.push({ ...seed(++serial), body }); };
  const shows = text => page.waitForFunction(text => document.getElementById("diary-entries").textContent.includes(text), text);
  const holds = async () => { for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10); assert.ok(held); };
  const release = async () => { held(); held = undefined; await page.waitForTimeout(100); };
  accounts.set("ann", { entries: [seed(1)] }); serial = 200;
  await act(page, ["diary-refresh", "diary-reconcile"]);
  const idle = await status(page);
  elsewhere("from the Mac"); await changed(); await shows("from the Mac");
  assert.equal(await status(page), idle);
  await page.evaluate(() => { window.first = document.querySelector("#diary-entries li"); });
  await changed(); await page.waitForTimeout(200); // Nothing new, so nothing is redrawn.
  assert.equal(await page.evaluate(() => window.first.isConnected), true);
  await page.locator("#diary-body").fill("half typed");
  elsewhere("while composing"); await changed(); await page.waitForTimeout(200);
  assert.equal(await page.evaluate(() => document.activeElement.id), "diary-body");
  assert.equal(await page.locator("#diary-body").isDisabled(), false);
  await page.locator("#diary-body").blur(); await shows("while composing");
  assert.equal(await page.locator("#diary-body").inputValue(), "half typed");
  const note = page.locator("#diary-entries textarea").first();
  await note.fill("my note");
  elsewhere("while noting"); await changed(); await page.waitForTimeout(200);
  assert.equal(await page.evaluate(() => document.activeElement.value), "my note");
  assert.doesNotMatch(await page.locator("#diary-entries").textContent(), /while noting/);
  // Leaving the field by pressing Save note must not lose the press.
  await page.getByRole("button", { name: "Save note", exact: true }).first().click();
  await waitStatus(page, "saved"); await shows("while noting");
  assert.equal(accounts.get("ann").entries[0].owner_note, "my note");
  // Safari does not focus a pressed button: the press alone has to hold the redraw back.
  await page.evaluate(() => { document.activeElement.blur(); addEventListener("mousedown", event => event.preventDefault(), { once: true }); });
  await page.locator("#diary-entries textarea").first().evaluate(field => { field.value = "pressed note"; field.dispatchEvent(new Event("input")); });
  const button = page.getByRole("button", { name: "Save note", exact: true }).first();
  await button.scrollIntoViewIfNeeded();
  elsewhere("while pressing"); hold = true; await changed(); await holds();
  await button.hover(); await page.mouse.down();
  assert.equal(await page.evaluate(() => document.activeElement === document.body), true);
  await release(); await page.waitForTimeout(100);
  assert.doesNotMatch(await page.locator("#diary-entries").textContent(), /while pressing/);
  await page.mouse.up();
  await waitStatus(page, "saved"); await shows("while pressing");
  assert.equal(accounts.get("ann").entries[0].owner_note, "pressed note");
  elsewhere("older snapshot"); hold = true; await changed(); await holds();
  await act(page, ["diary-draft body newer write", "diary-create"]);
  await release();
  await shows("newer write");
  assert.equal(await status(page), "Diary saved.");
  drop = true;
  assert.equal((await act(page, ["diary-draft body doubtful", "diary-create"])).did, 1); // The draft, not the create.
  const before = reads; elsewhere("after the doubt");
  await changed(); await page.waitForTimeout(100);
  assert.equal(reads, before);
  await act(page, ["diary-refresh", "diary-reconcile", "diary-draft body "]);
  await act(page, ["navigate talk"]);
  const unshown = reads; await changed(); await page.waitForTimeout(100);
  assert.equal(reads, unshown);
  assert.doesNotMatch((await bridge(page, [], "page.describe")).result.text, /no capacity|Held write|adapter note/);
  assert.equal((await act(page, ["diary-create", `diary-pin ${id} true`])).did, 0);
  assert.equal((await act(page, ["weather snow"])).did, 1);
  await page.evaluate(() => Object.defineProperty(document, "hidden", { configurable: true, value: true }));
  assert.equal((await bridge(page, ["navigate diary"])).status, "failed");
  await page.evaluate(() => delete document.hidden);
  hold = true; const pending = act(page, ["navigate diary"]);
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held); await context.addCookies([{ name: "account", value: "bob", url }]);
  held(); held = undefined; await pending;
  assert.equal(await page.locator("#tab-diary").isVisible(), false); assert.equal(await page.locator("#diary-entries li").count(), 0);
  assert.equal(await page.locator("#diary-body").inputValue(), "");
  await page.reload(); await page.locator("body.ready").waitFor(); await act(page, ["navigate diary"]);
  hold = true; const stale = bridge(page, ["diary-draft body Held write", "diary-create"]);
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held); await page.evaluate(() => workers[0].onmessage({ data: { type: "status", event: "signed-out" } }));
  held(); held = undefined; await stale;
  assert.equal(await page.locator("#diary-entries li").count(), 0); assert.equal(await page.locator("#tab-diary").isVisible(), false);
  assert.deepEqual(errors, []); assert.deepEqual(failures, []);
  await context.close(); await guest.context.close(); await bob.context.close();
  console.log(`Synthetic Diary HTTP/controller/composite ${guestBridge ? "+ real guest roundtrip" : "(no guest)"}: passed`);
} finally { guestBridge?.stdin.end(); held?.(); await browser.close(); server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }
