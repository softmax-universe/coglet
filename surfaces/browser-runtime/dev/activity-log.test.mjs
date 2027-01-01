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
    if (["/", "/activity"].includes(req.url)) return res.writeHead(200, { "Content-Type": "text/html" }).end((await readFile(new URL("pages/playground.html", root), "utf8")).replaceAll('"LOGO"', '"data:,"'));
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
const status = page => page.locator('#log-status').textContent();
async function heldRequest(page, lines, change) {
  hold = true; let finished = false;
  const pending = act(page, lines).then(result => { finished = true; return result; });
  for (let i = 0; !held && i < 100; i++) await page.waitForTimeout(10);
  assert.ok(held); assert.equal(finished, false); assert.equal(await status(page), 'Loading activity…');
  await change(); held(); held = undefined; return pending;
}
try {
  const guest = await person();
  assert.equal(await guest.page.locator('#tab-log').isVisible(), false);
  assert.equal((await act(guest.page, ['navigate log', 'log-refresh'])).did, 0);
  assert.equal(requests.length, 0);
  const { page, context, errors } = await person('ann');
  const entries = [
    { id: 'untimed', kind: 'log', future: true },
    { id: 'older', kind: 'talk', ts_ms: 1, summary: 'private older' },
    { id: 'new', kind: 'diary', ts_ms: 100, title: '<img src=x onerror=alert(1)> Discovery', detail: 'private detail', status: 'private status' },
    { id: 'text', kind: 'task', ts_ms: 10, text: 'Discovery body' },
  ];
  accounts.get('ann').entries = entries;
  await page.getByRole('tab', { name: 'Activity', exact: true }).click();
  await page.waitForFunction(() => document.getElementById('log-status').textContent.includes('loaded'));
  assert.equal(await page.locator('#log-entries li').count(), 4);
  assert.match(await page.locator('#log-entries li').first().textContent(), /Discovery/);
  assert.match(await page.locator('#log-entries li').last().textContent(), /Time unavailable.*Status unavailable.*Summary unavailable.*Detail unavailable/s);
  assert.equal(await page.locator('#log-entries img').count(), 0);
  await page.locator('#log-kind').fill('diary'); await page.locator('#log-q').fill('discovery');
  await page.locator('#log-refresh').click();
  await page.waitForFunction(() => document.getElementById('log-entries').children.length === 1);
  assert.ok(requests.at(-1).includes('kind=diary&q=discovery&limit=100'));
  assert.equal((await act(page, ['log-filter kind task', 'log-filter q DISCOVERY', 'log-refresh'])).did, 3);
  assert.equal(await page.locator('#log-entries li').count(), 1);
  assert.match(await page.locator('#log-entries').textContent(), /Discovery body/);
  for (const kind of ['talk', 'task', 'diary', 'log']) {
    await act(page, [`log-filter kind ${kind}`, 'log-filter q', 'log-refresh']);
    assert.equal(await page.locator('#log-entries li').count(), 1);
  }
  await act(page, ['log-filter kind DIARY', 'log-refresh']);
  assert.equal(await page.locator('#log-entries li').count(), 0);
  assert.match(await status(page), /does not mean.*past conversation/);
  await act(page, ['log-filter kind', 'log-filter q']);
  for (const [input, expected] of [['0', '1'], ['1', '1'], ['500', '500'], ['501', '500'], ['18446744073709551615', '500']]) {
    assert.equal((await act(page, [`log-filter limit ${input}`, 'log-refresh'])).did, 2);
    assert.equal(new URL(requests.at(-1), url).searchParams.get('limit'), expected);
    assert.ok(await page.locator('#log-entries li').count() <= Number(expected));
  }
  for (const input of ['', '-1', '+1', '1.5', '1e2', '18446744073709551616', 'bad']) {
    await act(page, [`log-filter limit ${input}`]); const before = requests.length;
    assert.equal((await act(page, ['log-refresh'])).did, 0); assert.equal(requests.length, before);
    assert.match(await status(page), /Invalid unsigned/);
  }
  accounts.get('ann').entries = Array.from({ length: 510 }, (_, i) => ({ id: `tail-${i}`, kind: 'log', ts_ms: i, summary: `row ${i}` }));
  await act(page, ['log-filter limit 500', 'log-refresh']);
  assert.equal(await page.locator('#log-entries li').count(), 500);
  assert.match(await page.locator('#log-entries li').first().textContent(), /row 509/);
  assert.match(await page.locator('#log-entries li').last().textContent(), /row 10/);
  accounts.get('ann').entries = entries;
  await act(page, ['log-filter limit 100', 'log-refresh']);
  const description = (await bridge(page, [], 'page.describe')).result.text;
  assert.ok(Buffer.byteLength(description) <= 12288);
  assert.doesNotMatch(description, /private|Discovery|untimed|older/);
  // Selection and pointer descriptions cannot retain private text even after navigation.
  await page.evaluate(() => { const range = document.createRange(); range.selectNodeContents(document.querySelector('#log-entries')); getSelection().removeAllRanges(); getSelection().addRange(range); });
  const privatePointer = await page.evaluate(async () => {
    const { Pointer } = await import('/runtime/js/playground/pointer.js');
    return new Pointer(() => true).name(document.querySelector('#log-entries p'), 0, 0);
  });
  assert.equal(privatePointer, undefined);
  await act(page, ['navigate talk']);
  assert.doesNotMatch((await bridge(page, [], 'page.describe')).result.text, /Discovery|private detail|private older/);
  assert.equal((await act(page, ['log-refresh', 'log-filter q hidden'])).did, 0);
  assert.equal((await act(page, ['weather snow'])).did, 1);
  await act(page, ['navigate log']);
  const before = requests.length;
  assert.equal((await act(page, ['log-filter q ' + 'x'.repeat(4097)])).did, 0);
  assert.equal((await act(page, Array(41).fill('log-filter q bounded'))).did, 40);
  assert.equal(requests.length, before);
  assert.equal((await bridge(page, [], 'page.act', JSON.stringify({ lines: ['🐝'.repeat(5000)] }))).status, 'failed');
  await act(page, ['log-filter q']);
  accounts.get('ann').entries = [{ id: 'replacement', kind: 'log', body: 'x'.repeat(300) }];
  await act(page, ['log-refresh']); await act(page, ['log-refresh']);
  assert.equal(await page.locator('#log-entries li').count(), 1);
  assert.equal((await page.locator('#log-entries li p').nth(1).textContent()).length, 280);
  assert.equal(accounts.get('ann').future, true); assert.equal(entries[0].future, true);
  for (const code of [401, 403, 404, 500]) {
    denied = code;
    assert.equal((await act(page, ['log-refresh'])).did, 0);
    assert.match(await status(page), /unavailable/); assert.equal(await page.locator('#log-entries li').count(), 0);
  }
  denied = 403;
  assert.equal((await act(page, ['navigate talk', 'navigate log'])).did, 1); // no success for failed fetch on navigation
  denied = 0; malformed = true;
  assert.equal((await act(page, ['log-refresh'])).did, 0); assert.match(await status(page), /Invalid/); malformed = false;
  let done = false;
  await heldRequest(page, ['log-refresh'], async () => { assert.equal(done, false); assert.equal(await page.locator('#log-refresh').isDisabled(), true); }); done = true;
  await page.evaluate(() => Object.defineProperty(document, 'hidden', { configurable: true, value: true }));
  assert.equal((await bridge(page, ['log-refresh'])).status, 'failed');
  await page.evaluate(() => delete document.hidden);
  await act(page, ['log-filter q private filter']);
  assert.equal(await page.evaluate(() => [localStorage, sessionStorage].some(store => Object.values(store).some(value => /private filter|private detail|replacement/.test(value)))), false);
  await page.reload(); await page.locator('body.ready').waitFor();
  await act(page, ['navigate log']); assert.equal(await page.locator('#log-q').inputValue(), '');
  await heldRequest(page, ['log-refresh'], () => context.addCookies([{ name: 'account', value: 'bob', url }]));
  assert.equal(await page.locator('#tab-log').isVisible(), false);
  assert.equal(await page.locator('#log-entries li').count(), 0);
  await page.reload(); await page.locator('body.ready').waitFor();
  await act(page, ['navigate log']); assert.equal(await page.locator('#log-entries li').count(), 0);
  await context.addCookies([{ name: 'account', value: 'ann', url }]);
  const noFetch = requests.length; assert.equal((await act(page, ['log-refresh'])).did, 0); assert.equal(requests.length, noFetch); // pre-cookie fence
  await page.reload(); await page.locator('body.ready').waitFor(); await act(page, ['navigate log']);
  await heldRequest(page, ['log-refresh'], () => page.evaluate(() => workers[0].onmessage({ data: { type: 'status', event: 'signed-out' } })));
  assert.equal(await page.locator('#log-entries li').count(), 0);
  assert.deepEqual(errors, []); assert.deepEqual(failures, []);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await context.close(); await guest.context.close();
  console.log(`Synthetic activity HTTP/controller/composite ${guestBridge ? '+ real guest roundtrip' : '(no guest)'}: passed`);
} finally { guestBridge?.stdin.end(); held?.(); await browser.close(); server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }

