// The coglets that do tasks in Chrome, in Chromium, with a scripted model and browser:
//
//   node dev/graph.test.mjs
//
// Run build.sh first. The app runs the same Wasm on WAMR (crates/coglet-hub).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { once } from "node:events";

const { chromium } = createRequire(import.meta.url)("playwright");
const web = new URL("../build/web/", import.meta.url);
const chrome = new URL("../../../crates/coglet-hub/src/app_presence/chrome/", import.meta.url);
const types = { js: "text/javascript", wasm: "application/wasm", html: "text/html" };
const server = createServer(({ url }, response) => {
  if (url === "/") return response.writeHead(200, { "content-type": types.html }).end("<!doctype html>");
  const file = url === "/coglets.wasm" ? new URL("coglets.wasm", chrome) : new URL(`.${url}`, web);
  response.writeHead(200, {
    "content-type": types[url.split(".").at(-1)],
    // As in an extension's page.
    "content-security-policy": "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'",
  }).end(readFileSync(file));
}).listen(0, "127.0.0.1");
await once(server, "listening");
const browser = await chromium.launch();
const page = await browser.newPage();
page.on("console", (m) => console.log(`  page: ${m.text()}`));
await page.goto(`http://127.0.0.1:${server.address().port}/`);

const skills = JSON.parse(readFileSync(new URL("../../../crates/coglet-llm/src/computer/browser.pack.json", import.meta.url)));
const members = JSON.parse(readFileSync(new URL("graph.json", chrome))).map(({ role, path, may, knows }) => ({
  path, may, knows, files: { "role.json": role, ...(role === "library" && { "skills.json": skills }) },
}));

/** Runs one task in the page. `replies` are the model's, `pages` the browser's. */
const task = (options) => page.evaluate(async ({ members, replies, results, abort }) => {
  const { openGraph, CallFailure } = await import("/js/graph.js");
  const wasm = await (await fetch("/coglets.wasm")).arrayBuffer();
  const calls = [];
  const stop = new AbortController();
  const began = performance.now();
  const body = { text: "What is the first heading on example.com?", offered: ["browser.open", "browser.close"],
    until_us: (Date.now() + 60_000) * 1000 };
  const run = openGraph({ wasm, members }).run({ to: "/front", kind: "ask", body }, async (capability, request, from) => {
    calls.push({ capability, from, request });
    if (abort) { stop.abort(new Error("stopped")); await new Promise(() => {}); }
    const next = (capability === "model.chat" ? replies : results).shift();
    if (next.failure) throw new CallFailure(next.failure);
    return next;
  }, stop.signal);
  const end = await run.then((message) => ({ message }), (error) => ({ error: error.message }));
  return { ...end, calls, ms: Math.round(performance.now() - began) };
}, { members, ...options });

const says = (message) => ({ choices: [{ message: { role: "assistant", ...message } }] });
const use = (name, args) => says({ content: null, tool_calls: [
  { id: "c1", type: "function", function: { name, arguments: JSON.stringify(args) } }] });

try {
  const done = await task({
    replies: [use("open", { url: "https://example.com/" }), says({ content: "Example Domain" }),
      says({ content: '{"ok": true}' }), says({ content: "Example Domain" })],
    results: [{ tab_id: 1, nav_seq: 1, url: "https://example.com/", title: "Example Domain", truncated: false,
      nodes: [{ ref: "e1", role: "heading", name: "Example Domain", interactive: false, disabled: false }] }, {}, {}],
  });
  assert.equal(done.message?.kind, "answer");
  assert.match(done.message.body.text, /Example Domain/);
  assert(done.calls.some((c) => c.capability === "browser.open"));

  const stopped = await task({ replies: [], results: [], abort: true });
  assert.equal(stopped.error, "stopped");
  assert.equal(stopped.calls.length, 1);

  // An answer that a member can't use, and a call that fails, are the member's to handle.
  const failed = await task({ replies: [{ failure: "invalid_argument" }], results: [] });
  assert.equal(failed.message?.kind, "failed", JSON.stringify(failed));
  console.log(`graph: ok, a task of ${done.calls.length} calls took ${done.ms} ms`);
} finally {
  await browser.close();
  server.close();
}
