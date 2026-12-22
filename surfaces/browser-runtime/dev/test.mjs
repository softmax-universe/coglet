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
const COUNTER = `coglet:${"c".repeat(64)}`, SPIN = `coglet:${"d".repeat(64)}`, SLOW = `coglet:${"e".repeat(64)}`;
const build = fileURLToPath(new URL("../build", import.meta.url));
const server = await serve({ build });
const browser = await chromium.launch();
const context = await browser.newContext();

/** Resolve with the first report, past or future, that matches. */
let read = 0;
function next(match, what) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      off();
      reject(new Error(`no report: ${what}; got ${JSON.stringify(server.reports.slice(read)).slice(0, 2000)}`));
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
const launch = (coglet, runtime) => fetch(`${server.url}/launch`, {
  method: "POST", body: JSON.stringify({ coglet, runtime }) }).then((r) => r.json());
async function open(url = server.url) {
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error("page error:", e.message));
  page.on("console", (m) => m.type() === "error" && console.error("console:", m.text()));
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
  await launch("page-counter", id);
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
await check("a page on another origin can include the runtime", async () => {
  await page.close(); await connected(0);
  const host = createServer((_, res) => res.writeHead(200, { "content-type": "text/html" }).end(
    `<button data-coglet-click="add">x</button><p data-coglet-output="output"></p>
     <script type="module" src="${server.url}/js/coglet-runtime.js"></script>`));
  await new Promise((r) => host.listen(0, "127.0.0.1", r));
  try {
    page = await open(`http://127.0.0.1:${host.address().port}`); await connected(1);
    await launch("page-counter");
    await next((r) => r.type === "running", "running cross-origin");
    await click(page); await ran(1); // Its own origin, so its own storage.
    await page.close(); await connected(0);
  } finally { host.closeAllConnections(); host.close(); }
});
await check("a step that overruns its wall time ends the Worker, not the page", async () => {
  page = await open(); await connected(1);
  const slow = server.launches.fill();
  slow.manifest.id = SLOW; // Its journal is bound to its budgets.
  slow.manifest.budgets.compute = 2 ** 31 - 1; // The most an engine accepts.
  slow.manifest.budgets.wall_time_us = 200_000;
  server.send(null, { type: "launch", launch: slow });
  await next((r) => r.type === "running" && r.coglet === SLOW, "fill running");
  await click(page);
  await connected(0); // Ending the Worker drops its link.
  assert.equal(await page.evaluate(() => 1 + 1), 2);
  await page.close();
});
if (process.argv[2]) await check("steps match the native WAMR interpreter", async () => {
  const fresh = await browser.newContext();
  const tab = await fresh.newPage();
  await tab.goto(server.url); await connected(1);
  await launch("page-counter");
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
