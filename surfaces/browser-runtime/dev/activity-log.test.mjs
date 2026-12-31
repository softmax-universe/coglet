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
const root = new URL("../", import.meta.url);
const accounts = new Map([["ann", { entries: [], future: true }], ["bob", { entries: [] }]]);
let denied = 0, hold = false, held, malformed = false;
const requests = [], failures = [];
const server = createServer(async (req, res) => {
  try {
    const account = /account=(\w+)/.exec(req.headers.cookie ?? "")?.[1];
    const json = (status, value) => res.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(value));
    if (req.url === "/v1/connect") return json(200, account ? { state: "account", cogent: account } : { state: "visitor", cogent: "guest" });
    if (req.url.startsWith("/v1/connect/log?")) {
      requests.push(req.url); assert.equal(req.method, "GET");
      assert.equal(req.headers.accept, "application/json");
      if (!accounts.has(account)) return json(401, {});
      if (denied) return json(denied, {});
      const query = new URL(req.url, "http://localhost").searchParams;
      const rawLimit = query.get("limit") ?? "100";
      if (!/^\d+$/.test(rawLimit) || BigInt(rawLimit) > 18446744073709551615n) return json(400, {});
      const limit = Number(BigInt(rawLimit) < 1n ? 1n : BigInt(rawLimit) > 500n ? 500n : BigInt(rawLimit));
      const kind = query.get("kind"), q = (query.get("q") ?? "").toLowerCase();
      const saved = accounts.get(account);
      const snapshot = structuredClone({ ...saved, entries: saved.entries.filter(entry =>
        (!kind || ["talk", "task", "diary", "log"].includes(kind) && entry.kind === kind) &&
        JSON.stringify(entry).toLowerCase().includes(q)).slice(-limit) });
      if (hold) { hold = false; await new Promise(resolve => { held = resolve; }); }
      return json(200, malformed ? { entries: [null] } : snapshot);
    }
    if (req.url === "/v1/connect/growth") return json(200, []);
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
