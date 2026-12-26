// Trial: js-runtime in the hidden (offscreen) page of an extension, with the cogent.
import assert from "node:assert/strict";
import { once } from "node:events";
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { serve, USER } from "./server.mjs";
const { chromium } = createRequire(import.meta.url)("playwright");
const [cogorad, adapter] = process.argv.slice(2);
const provider = createServer(async (req, res) => { for await (const _ of req); res.end(JSON.stringify({ choices: [{ message: { content: "Hello Kim." } }] })); }).listen(0, "127.0.0.1");
await once(provider, "listening");
const dir = mkdtempSync(`${tmpdir()}/hidden-`); writeFileSync(`${dir}/key`, "test-key\n");
const cogora = await serve({ cogorad, chat: { adapter, key: `${dir}/key`, url: `http://127.0.0.1:${provider.address().port}` } });
const KEY = (await import("node:fs")).readFileSync(new URL("./extension.test.mjs", import.meta.url), "utf8").match(/const KEY = "([^"]+)"/)[1];
const root = `${dir}/ext`; mkdirSync(root);
cpSync(fileURLToPath(new URL("../build/web", import.meta.url)), `${root}/runtime`, { recursive: true });
writeFileSync(`${root}/manifest.json`, JSON.stringify({ manifest_version: 3, name: "t", version: "1", key: KEY, permissions: ["offscreen"], host_permissions: ["http://127.0.0.1/*"], background: { service_worker: "background.js" },
  content_security_policy: { extension_pages: "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'" } }));
writeFileSync(`${root}/background.js`, `globalThis.open = () => chrome.offscreen.createDocument({url: "hidden.html", reasons: ["USER_MEDIA", "WORKERS"], justification: "x"});
globalThis.tell = m => chrome.runtime.sendMessage(m);`);
writeFileSync(`${root}/hidden.html`, `<!doctype html><meta name="cogora" content="${cogora.url}"><p data-coglet-output="babybear"></p><script type="module" src="hidden.js"></script>`);
writeFileSync(`${root}/hidden.js`, `import { cogora, emit, watch } from "./runtime/js/coglet-runtime.js";
const began = performance.now(), events = [], out = document.querySelector("p"); let tab, on;
watch(async e => { events.push([Math.round(performance.now() - began), e.event, e.error]); if (e.event === "disconnected") on = false; if (e.event !== "connected") return; tab = e;
  const r = await fetch(new URL("/v1/runtimes/" + e.runtime + "/coglets", cogora), {method: "POST", credentials: "include", headers: {"content-type": "application/json"}, body: JSON.stringify({source: "/user/${USER}/demo/babybear", name: "babybear", route_targets: ["/user/${USER}/demo/cogent"]})});
  events.push([Math.round(performance.now() - began), "coglet", r.status]); on = r.ok; });
const ask = () => new Promise(done => { const t = performance.now(), o = new MutationObserver(() => { let m; try { m = JSON.parse(out.textContent); } catch { return; } if (m.say === undefined && m.trouble === undefined) return; o.disconnect(); done({...m, ms: Math.round(performance.now() - t)}); });
  o.observe(out, {childList: true}); emit("page.submit", {target: "babybear", text: JSON.stringify({text: "I am Kim", voice: false, time: "now", cogent: "/user/${USER}/demo/cogent"})}); });
chrome.runtime.onMessage.addListener((m, _s, reply) => { if (m === "ask") { ask().then(reply); return true; } if (m === "state") reply({on, events, memory: performance.memory?.usedJSHeapSize}); });`);
const context = await chromium.launchPersistentContext(`${dir}/p`, { channel: "chromium", headless: true, args: [`--disable-extensions-except=${root}`, `--load-extension=${root}`] });
const sw = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
const tell = m => sw.evaluate(m => globalThis.tell(m), m);
const until = async f => { for (let i = 0; i < 400; i++) { const v = await f().catch(() => 0); if (v) return v; await new Promise(r => setTimeout(r, 50)); } throw new Error("timeout " + JSON.stringify(await tell("state").catch(String))); };
try {
  await sw.evaluate(() => globalThis.open());
  console.log("ready", JSON.stringify((await until(async () => { const s = await tell("state"); return s.on && s; }))));
  for (let i = 0; i < 4; i++) console.log("runtime", JSON.stringify(await tell("ask")));
  for (let i = 0; i < 4; i++) { const t = performance.now(); const r = await fetch(`${cogora.url}/v1/coglets/user/${USER}/demo/cogent:ask`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ kind: "cogent.ask", body: { ask: { text: "I am Kim", voice: false, time: "now" }, number: 100 + i }, timeout_ms: 10000 }) });
    let s = ""; for await (const c of r.body.pipeThrough(new TextDecoderStream())) { s += c; if (s.includes("Hello Kim")) break; } console.log(":ask", Math.round(performance.now() - t), "ms"); }
  await new Promise(r => setTimeout(r, 55_000)); // Longer than Chrome keeps an idle service worker, and than Cogora allows silence.
  const later = await tell("state"); console.log("after 55 s", later.on, later.events.length, JSON.stringify(await tell("ask")));
  await cogora.stop(); await until(async () => !(await tell("state")).on); await cogora.start(); await until(async () => (await tell("state")).on);
  const again = await tell("state"); console.log("after a restart of Cogora", JSON.stringify(again.events.slice(2)));
} catch (e) { console.log("FAIL", e.stack); }
await context.close(); provider.close(); await cogora.close(); rmSync(dir, { recursive: true, force: true }); process.exit();
