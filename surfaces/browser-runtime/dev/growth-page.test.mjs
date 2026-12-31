// Synthetic loopback HTTP integration, not service-executable/live qualification.
// Production page, controller, fetch, composite dispatcher and optional real page_bridge guest.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const root = new URL("../", import.meta.url);
const full = {
  entries: [
    { kind: "patch_applied", summary: "private older", ts_ms: 1000, future: true },
    { kind: "digest", summary: "<img src=x onerror=alert(1)> private newer", ts_ms: 2000, metrics: { success_pct: 90 } },
  ],
  adoption: { created_at_ms: 1000, day_count: 3 },
  counts: { talk_turns: 7, diary_entries: 0, journal_entries: 1 },
  memory: { notes: "private notes", journal: [{ t: 5000, did: "private deed" }] },
  milestones: [{ kind: "talk_turns", count: 7 }],
};
const bob = { entries: [], memory: { notes: "bob notes", journal: [] } };
let answer = full, denied = 0, hold = false, held;
const requests = [], failures = [];
const server = createServer(async (req, res) => {
  try {
    const account = /account=(\w+)/.exec(req.headers.cookie ?? "")?.[1];
    const json = (status, value) => res.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(value));
    if (req.url === "/v1/connect") return json(200, account ? { state: "account", cogent: account } : { state: "visitor", cogent: "guest" });
    if (req.url === "/v1/connect/growth") {
      requests.push(account); assert.equal(req.method, "GET");
      if (denied) return json(denied, { error: "private server body" });
      const body = structuredClone(account === "bob" ? bob : answer);
      if (hold) { hold = false; await new Promise(resolve => { held = resolve; }); }
      return json(200, body);
    }
    if (req.url === "/v1/connect/appearance") return json(200, { avatar: "classic", colors: "original", outfit: null });
    if (req.url === "/") return res.writeHead(200, { "Content-Type": "text/html" }).end((await readFile(new URL("pages/playground.html", root), "utf8")).replaceAll('"LOGO"', '"data:,"'));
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
async function bridge(page, lines, capability = "page.act") {
  const id = String(++next);
  let args = capability === "page.act" ? { payload_json: JSON.stringify({ lines }) } : {};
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
const did = async (page, lines) => {
  const out = await bridge(page, lines); assert.equal(out.status, "succeeded", JSON.stringify(out));
  assert.ok(Buffer.byteLength(out.result.payload_json) <= 16384); return JSON.parse(out.result.payload_json).did;
};
const description = async page => {
  const { text } = (await bridge(page, [], "page.describe")).result;
  assert.ok(Buffer.byteLength(text) <= 12288);
  assert.doesNotMatch(text, /private (older|newer|notes|deed|rejected|server)|bob notes|onerror/);
  return text;
};
const body = page => page.locator("#growth-body").textContent();
const loaded = page => page.waitForFunction(() => document.getElementById("growth-status").textContent === "Growth snapshot loaded.");
async function heldRequest(page, change) {
  hold = true; let finished = false;
  const pending = did(page, ["growth-refresh"]).then(result => { finished = true; return result; });
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held); assert.equal(finished, false);
  assert.equal(await page.locator("#growth-refresh").isDisabled(), true);
  await change(); held(); held = undefined; return pending;
}
try {
  const guest = await person();
  assert.equal(await guest.page.locator("#growth").isVisible(), false);
  assert.equal(await did(guest.page, ["navigate growth", "growth-refresh"]), 0);
  assert.doesNotMatch(await description(guest.page), /growth/);
  assert.equal(requests.length, 0);

  const { page, context, errors } = await person("ann");
  await loaded(page);
  assert.match(await body(page), /Day 3.*Talk turns7.*talk_turns · count 7.*private newer.*private older.*private notes.*private deed/s);
  assert.equal(await page.locator("#growth-body img").count(), 0);
  assert.match(await description(page), /navigate growth.*growth-refresh/);
  // Neither a selection nor the pointer carries private text into a description.
  await page.evaluate(() => { const range = document.createRange(); range.selectNodeContents(document.querySelector("#growth-body")); getSelection().removeAllRanges(); getSelection().addRange(range); });
  await description(page);
  await page.evaluate(() => { const range = document.createRange(); range.selectNode(document.querySelector("#growth")); getSelection().removeAllRanges(); getSelection().addRange(range); });
  await description(page);
  await page.locator(".growth-summary").first().click();
  assert.equal(await page.evaluate(async () => {
    const { Pointer } = await import("/runtime/js/playground/pointer.js");
    return new Pointer(() => true).name(document.querySelector(".growth-memory"), 0, 0);
  }), undefined);
  await description(page);

  // The other private panels stay usable, and growth is reached from them.
  await did(page, ["navigate settings"]);
  assert.match(await description(page), /navigate growth\./);
  const before = requests.length;
  assert.equal(await did(page, ["growth-refresh"]), 0);
  assert.equal(requests.length, before);
  answer = { entries: [] };
  assert.equal(await did(page, ["navigate growth"]), 1);
  assert.equal(await page.locator("#growth").isVisible(), true);
  assert.match(await body(page), /Day count unavailable.*Unavailable.*Milestones unavailable.*No events returned.*Memory unavailable/s);
  answer = { entries: [], memory: { notes: "still here", journal: [] }, adoption: { day_count: 9 } };
  await page.locator("#growth-refresh").click(); await loaded(page);
  assert.match(await body(page), /Day 9.*No events returned.*still here/s);

  for (const code of [401, 403, 404, 500]) {
    denied = code;
    assert.equal(await did(page, ["growth-refresh"]), 0);
    assert.equal(await page.locator("#growth-status").textContent(), `Growth unavailable (${code}).`);
    assert.equal(await body(page), "");
  }
  denied = 0; answer = { entries: [null], memory: { notes: "private rejected" } };
  assert.equal(await did(page, ["growth-refresh"]), 0);
  assert.equal(await body(page), "");
  answer = full;
  await page.evaluate(() => Object.defineProperty(document, "hidden", { configurable: true, value: true }));
  assert.equal((await bridge(page, ["growth-refresh"])).status, "failed");
  await page.evaluate(() => delete document.hidden);
  assert.equal(await heldRequest(page, async () => {}), 1);
  assert.equal(await page.evaluate(() => [localStorage, sessionStorage].some(store => Object.values(store).some(value => /private/.test(value)))), false);
  await page.reload(); await page.locator("body.ready").waitFor(); await loaded(page);
  assert.match(await body(page), /private notes/);

  // Another account's cookie: the held answer is dropped and nothing more is fetched.
  assert.equal(await heldRequest(page, () => context.addCookies([{ name: "account", value: "bob", url }])), 0);
  assert.equal(await page.locator("#growth").isVisible(), false);
  assert.equal(await body(page), "");
  await page.reload(); await page.locator("body.ready").waitFor(); await loaded(page);
  assert.match(await body(page), /bob notes/); assert.doesNotMatch(await body(page), /private/);
  await context.addCookies([{ name: "account", value: "ann", url }]);
  const noFetch = requests.length;
  assert.equal(await did(page, ["growth-refresh"]), 0); // checked before the request
  assert.equal(requests.length, noFetch);
  await page.reload(); await page.locator("body.ready").waitFor(); await loaded(page);
  assert.equal(await heldRequest(page, () => page.evaluate(() => workers[0].onmessage({ data: { type: "status", event: "signed-out" } }))), 0);
  assert.equal(await body(page), "");

  assert.deepEqual(errors, []); assert.deepEqual(failures, []);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await context.close(); await guest.context.close();
  console.log(`Synthetic growth HTTP/controller/composite ${guestBridge ? "+ real guest roundtrip" : "(no guest)"}: passed`);
} finally { guestBridge?.stdin.end(); held?.(); await browser.close(); server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }
