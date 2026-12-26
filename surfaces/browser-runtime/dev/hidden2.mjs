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
writeFileSync(`${root}/manifest.json`, JSON.stringify({ manifest_version: 3, name: "t", version: "1", key: KEY, permissions: ["offscreen"], host_permissions: ["http://127.0.0.1/*"], background: { service_worker: "background.js", type: "module" },
  content_security_policy: { extension_pages: "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'" } }));

for (const f of ["link.js", "hidden.js"]) cpSync(`/home/user/chromelet/extension/${f}`, `${root}/${f}`);
writeFileSync(`${root}/background.js`, `import { askOverRuntime } from "./link.js";
globalThis.ask = (body, cogent, ms) => { const t = performance.now(); return askOverRuntime(chrome, body, cogent, AbortSignal.timeout(ms ?? 20000)).then(r => ({r, ms: Math.round(performance.now() - t)})); };`);
writeFileSync(`${root}/voice.html`, `<!doctype html><meta name="cogora" content="${cogora.url}"><p data-coglet-output="babybear"></p><script type="module" src="face.js"></script>`);
writeFileSync(`${root}/face.js`, `import * as runtime from "./runtime/js/coglet-runtime.js"; import { serveCogent } from "./link.js";
serveCogent(chrome, runtime, async id => { const r = await fetch(new URL("/v1/runtimes/" + id + "/coglets", runtime.cogora), {method: "POST", credentials: "include", headers: {"content-type": "application/json"}, body: JSON.stringify({source: "/user/${USER}/demo/babybear", name: "babybear", route_targets: ["/user/${USER}/demo/cogent"]})}); return r.ok ? (await r.json()).coglet_id : null; }, document.querySelector("p"));`);
const context = await chromium.launchPersistentContext(`${dir}/p`, { channel: "chromium", headless: true, args: [`--disable-extensions-except=${root}`, `--load-extension=${root}`] });
const sw = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");

const ME = `/user/${USER}/demo/cogent`, q = {ask: {text: "I am Kim", voice: false, time: "now"}};
const ask = (b = q, c = ME, ms) => sw.evaluate(([b, c, ms]) => globalThis.ask(b, c, ms), [b, c, ms]);
try {
  console.log("cold", JSON.stringify(await ask()));
  for (let i = 0; i < 3; i++) console.log("warm", JSON.stringify(await ask()));
  console.log("other person", JSON.stringify(await ask(q, "/user/sam/cogent")));
  console.log("no such cogent", JSON.stringify(await ask(q, `/user/${USER}/demo/nobody`)));
  const under = ask({ask: {text: "slow", voice: false, time: "now"}}); await new Promise(r => setTimeout(r, 150)); await cogora.stop(); console.log("Cogora ends meanwhile", JSON.stringify(await under));
  console.log("while it is away", JSON.stringify(await ask()));
  await cogora.start(); await new Promise(r => setTimeout(r, 6000)); console.log("back", JSON.stringify(await ask()));
} catch (e) { console.log("FAIL", e.stack); }
await context.close(); provider.close(); await cogora.close(); rmSync(dir, { recursive: true, force: true }); process.exit();
