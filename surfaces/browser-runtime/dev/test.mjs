// End to end in Chromium: `node dev/test.mjs [native_parity]`. Run build.sh first.
// Given the native_parity binary, it also replays one script on native WAMR.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { serve } from "./server.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const COUNTER = `coglet:${"c".repeat(64)}`, SPIN = `coglet:${"d".repeat(64)}`, SLOW = `coglet:${"e".repeat(64)}`,
  FILL = `coglet:${"f".repeat(64)}`;
const build = fileURLToPath(new URL("../build", import.meta.url));
const server = await serve({ build });
const browser = await chromium.launch();

/** A browser profile with one user signed in, and a way to act as that user. */
async function profile(user) {
  const context = await browser.newContext();
  await context.request.post(`${server.url}/sign-in`, { data: { user } });
  return context;
}
const alice = await profile("alice");

/** Resolve with the first report, past or future, that matches. */
let read = 0;
function next(match, what) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      off();
      reject(new Error(`no report: ${what}; got ${server.reports.slice(read).map((r) => [r.type, r.coglet?.slice(7, 9), r.step?.status, r.step?.usage.wall_time_us, r.error].join(" ")).join(", ")}`));
    }, 15_000);
    const check = () => {
      const at = server.reports.findIndex((r, i) => i >= read && match(r));
      if (at < 0) return;
      read = at + 1; clearTimeout(timer); off(); resolve(server.reports[at]);
    };
    const off = server.watch(check);
    check();
  });
}
const until = async (test, what) => {
  for (let i = 0; i < 300; i++) {
    if (await test()) return;
    await new Promise((r) => setTimeout(r, 25));
  }
  throw new Error(`timed out: ${what}`);
};
const connected = (n) => until(() => server.runtimes.size === n, `${n} runtimes connected`);
const launch = async (coglet, { runtime, as = alice } = {}) =>
  (await as.request.post(`${server.url}/launch`, { data: { coglet, runtime } })).json();
async function open(url = server.url, context = alice) {
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("page error:", e.message));
  page.on("console", (m) => m.type() === "error" && !/40[13]/.test(m.text()) && console.error("console:", m.text()));
  await page.goto(url);
  return page;
}
const text = (page) => page.locator("[data-coglet-output]").textContent();
const click = (page) => page.locator("[data-coglet-click]").click();
const ran = (n) => next((r) => r.type === "step" && r.step.logs?.some((l) => l.message === `count=${n}`), `count=${n}`);

let failed = false;
async function check(name, body) {
  const began = performance.now();
  try {
    const note = await body();
    console.log(`ok   ${name} (${Math.round(performance.now() - began)} ms)${note ? `: ${note}` : ""}`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.message}`); }
}

let page, second;
await check("a signed-in tab enrolls with the router", async () => {
  page = await open();
  const linked = await next((r) => r.type === "router-connected", "router link");
  assert.equal(linked.user, "alice");
  assert.equal(server.devices.size, 1);
  const device = [...server.devices.keys()][0];
  await page.reload();
  await next((r) => r.type === "router-connected", "link after reload");
  assert.deepEqual([...server.devices.keys()], [device], "the device key was not kept");
  await page.close(); await connected(0);
  return `hub protocol ${linked.version}`;
});
await check("the server launches a coglet and page events reach it", async () => {
  page = await open(); await connected(1);
  assert.equal((await launch("page-counter")).sent, 1);
  const running = await next((r) => r.type === "running", "running");
  assert.equal(running.durable, true);
  const steps = [];
  for (let i = 1; i <= 3; i++) {
    await click(page); steps.push((await ran(i)).step);
    await until(async () => (await text(page)).startsWith(`${i} clicks`), `render ${i}`);
  }
  return `fuel ${steps.map((s) => s.usage.compute).join(", ")}`;
});
await check("a second tab cannot run the same coglet", async () => {
  second = await open(); await connected(2);
  const [, id] = [...server.runtimes.keys()];
  await launch("page-counter", { runtime: id });
  const refused = await next((r) => r.type === "failed" && r.runtime === id, "conflict");
  assert.match(refused.error, /^conflict: .*another tab/);
  await second.close(); await connected(1);
});
await check("state survives a reload", async () => {
  await page.reload();
  await until(() => server.runtimes.size === 1, "reconnect");
  await new Promise((r) => setTimeout(r, 300));
  await launch("page-counter");
  await next((r) => r.type === "running", "running again");
  await click(page); await ran(4);
});
await check("a coglet that never returns is stopped by fuel, others keep running", async () => {
  await launch("spin");
  await next((r) => r.type === "running" && r.coglet === SPIN, "spin running");
  await click(page);
  await ran(5);
  const spun = () => server.reports.find((r) => r.type === "step" && r.coglet === SPIN);
  await until(spun, "spin step");
  assert.equal(spun().step.status, "aborted");
  await click(page); await ran(6);
  return `aborted at fuel ${spun().step.usage.compute}`;
});
await check("nothing runs on a page where nobody is signed in", async () => {
  await page.close(); await connected(0);
  const nobody = await browser.newContext();
  const host = createServer((_, res) => res.writeHead(200, { "content-type": "text/html" }).end(
    `<script type="module">
       import { watch } from "${server.url}/js/coglet-runtime.js";
       watch((e) => { document.title = e.event; });
     </script>`));
  await new Promise((r) => host.listen(0, "127.0.0.1", r));
  try {
    // The include loads on another origin, but Alice's session does not follow.
    const elsewhere = `http://127.0.0.1:${host.address().port}`;
    for (const tab of [await open(elsewhere), await open(server.url, nobody)]) {
      if (tab.url().startsWith(elsewhere)) await until(async () => await tab.title() === "signed-out", "signed out");
      else await until(async () => (await tab.locator("#status").textContent()).startsWith("signed-out"), "signed out");
      await tab.close();
    }
    assert.equal(server.runtimes.size, 0);
    const refused = await nobody.request.post(`${server.url}/enroll`, { data: { device: "00".repeat(32) } });
    assert.equal(refused.status(), 401);
  } finally { host.closeAllConnections(); host.close(); await nobody.close(); }
});
await check("users are kept apart, also in one browser", async () => {
  const bob = await profile("bob");
  const theirs = await open(server.url, bob); await connected(1);
  assert.equal((await launch("page-counter")).sent, 0, "Alice reached Bob's tab");
  await launch("page-counter", { as: bob });
  await next((r) => r.type === "running" && r.user === "bob", "Bob's coglet");
  await click(theirs); await ran(1);
  await theirs.close(); await connected(0);
  // The same browser changes hands.
  await bob.request.post(`${server.url}/sign-in`, { data: { user: "carol" } });
  const later = await open(server.url, bob); await connected(1);
  await launch("page-counter", { as: bob });
  await next((r) => r.type === "running" && r.user === "carol", "Carol's coglet");
  await click(later); await ran(1);
  await bob.close(); await connected(0);
});
await check("a step that overruns its wall time restarts the runtime without it", async () => {
  page = await open(); await connected(1);
  await launch("page-counter");
  await next((r) => r.type === "running" && r.coglet === COUNTER, "counter running");
  const slow = server.launches.spin();
  slow.manifest.id = SLOW; // Its journal is bound to its budgets.
  slow.manifest.budgets.compute = 2 ** 31 - 1; // The most an engine accepts.
  slow.manifest.budgets.wall_time_us = 200_000;
  server.send("alice", { type: "launch", launch: slow });
  await next((r) => r.type === "running" && r.coglet === SLOW, "slow spin running");
  const before = server.reports.length;
  await click(page);
  const back = await next((r) => server.reports.indexOf(r) >= before && r.type === "running", "restart");
  assert.equal(back.coglet, COUNTER);
  assert.equal(await page.evaluate(() => 1 + 1), 2);
  await click(page); await ran(8);
  assert.ok(!server.reports.slice(before).some((r) => r.type === "running" && r.coglet === SLOW));
});
await check("a coglet that abuses memory.fill runs out of fuel", async () => {
  const fill = server.launches.fill();
  fill.manifest.id = FILL;
  server.send("alice", { type: "launch", launch: fill });
  await next((r) => r.type === "running" && r.coglet === FILL, "fill running");
  await click(page);
  const { step } = await next((r) => r.type === "step" && r.coglet === FILL, "fill step");
  assert.equal(step.status, "aborted");
  return `aborted at fuel ${step.usage.compute}`;
});
await check("sign-out revokes the device and stops the tab", async () => {
  const [device] = [...server.devices].find(([, user]) => user === "alice");
  // Keep a copy of the key, as someone who stole it would.
  const stolen = await page.evaluate(() => new Promise((resolve) => {
    const open = indexedDB.open("coglet-device", 1);
    open.onsuccess = () => {
      const get = open.result.transaction("keys").objectStore("keys").get("alice");
      get.onsuccess = () => { open.result.close(); resolve([...get.result.secret]); };
    };
  }));
  await page.evaluate(() => import("/js/coglet-runtime.js").then((m) => m.signOut()));
  await connected(0);
  await until(() => !server.devices.has(device), "revocation");
  const { router, relay } = server.router;
  const refused = await page.evaluate(async ([secret, router, relay]) => {
    const net = await import("/net/coglet_browser_net.js");
    await net.default();
    return net.Link.connect(Uint8Array.from(secret), router, relay).then(() => "accepted", (e) => e.message);
  }, [stolen, router, relay]);
  assert.equal(refused, "hub.enroll: unauthenticated");
  await alice.request.post(`${server.url}/sign-in`, { data: { user: "alice" } });
  // The router would accept a new invite for the old key, so the server must
  // never ask for one.
  const again = await alice.request.post(`${server.url}/enroll`, { data: { device } });
  assert.equal(again.status(), 403);
  await page.reload();
  await next((r) => r.type === "router-connected", "new link");
  assert.ok(![...server.devices.keys()].includes(device));
  await page.close(); await connected(0);
});
if (process.argv[2]) await check("steps match the native WAMR interpreter", async () => {
  const fresh = await profile("dave");
  const tab = await fresh.newPage();
  await tab.goto(server.url); await connected(1);
  await launch("page-counter", { as: fresh });
  await next((r) => r.type === "running", "parity running");
  // Fixed times and ids, so both engines get byte-identical input.
  const { script, steps } = await tab.evaluate(async (id) => {
    const { inspect } = await import("/js/coglet-runtime.js");
    const script = [], steps = [];
    const run = async (op) => (script.push(op), inspect(op.op, id, op));
    let now = 1_800_000_000_000_000;
    for (let i = 0; i < 20; i++) {
      for (let j = 0; j <= i % 3; j++) {
        await run({ op: "deliver", now: (now += 1000), kind: "page.click", payload: { target: "add" },
          correlation_id: String(i * 10 + j).padStart(32, "0") });
      }
      const result = await run({ op: "step", now: (now += 1000) });
      steps.push(result);
      for (const { id, correlation_id } of result.actions) {
        await run({ op: "outcome", now: (now += 1000), outcome: { id, correlation_id, status: "succeeded", result: {} } });
      }
      steps.push(await run({ op: "step", now: (now += 1000) }));
    }
    return { script, steps };
  }, COUNTER);
  await fresh.close();
  const dir = mkdtempSync(`${tmpdir()}/coglet-parity-`);
  try {
    writeFileSync(`${dir}/launch.json`, JSON.stringify(server.launches["page-counter"]()));
    writeFileSync(`${dir}/script.json`, JSON.stringify(script));
    const native = execFileSync(process.argv[2], [`${dir}/launch.json`, `${dir}/script.json`])
      .toString().trim().split("\n").map(JSON.parse);
    const compare = ({ step, actions }) => {
      const { usage, record_hash, ...rest } = step; // The record names the engine and its usage.
      return { ...rest, actions };
    };
    assert.deepEqual(steps.map(compare), native.map(compare));
    const states = new Set(steps.map((s) => s.step.output_hash)).size;
    assert.ok(states >= 20, `only ${states} distinct states`);
    return `${steps.length} steps, ${states} distinct state hashes; fuel ${steps[0].step.usage.compute} browser, ${native[0].step.usage.compute} WAMR`;
  } finally { rmSync(dir, { recursive: true }); }
});
await browser.close(); server.close();
process.exit(failed ? 1 : 0);
