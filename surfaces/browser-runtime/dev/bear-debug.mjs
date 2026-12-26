// The browser runtime in a page of a Chrome extension, in Chromium, against a real
// cogorad: `node dev/extension.test.mjs COGORAD COGORA_ADAPTER`. Run build.sh first.
//
// A proxy stands in for Cloudflare Access: it lets a request through only with its
// cookie, which like Access's names no `SameSite`.
import assert from "node:assert/strict";
import { once } from "node:events";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { serve, USER } from "./server.mjs";
import { demos, store } from "./store.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const [cogorad, adapter] = process.argv.slice(2);
const dir = mkdtempSync(`${tmpdir()}/coglet-extension-`);
const asked = [], answers = []; // What the model was asked, and what it will say.
const provider = createServer(async (from, to) => {
  let body = "";
  for await (const part of from) body += part;
  asked.push(JSON.parse(body).messages);
  to.end(JSON.stringify({ choices: [{ message: { content: answers.shift() } }] }));
});
await once(provider.listen(0, "127.0.0.1"), "listening");
writeFileSync(`${dir}/key`, "test-key\n");
const cogora = await serve({
  cogorad, accounts: "http://127.0.0.1:1", // Nobody signs in at softmax.com here.
  chat: { adapter, key: `${dir}/key`, url: `http://127.0.0.1:${provider.address().port}` },
});
const DEMO = `/user/${USER}/demo`, COGENT = `/user/${USER}/cogent`;
await store(cogora.call, COGENT, demos.cogent, { route_targets: [`/user/${USER}/runtimes`] });
assert.ok((await cogora.call("POST", `/v1/coglets${COGENT}:start`)).status < 300);

const upstream = (from) => request(`${cogora.url}${from.url}`, { method: from.method, headers: from.headers });
let expired = false; // Whether Access has forgotten everybody.
const signedIn = (from) => !expired && /\bCF_Authorization=ok\b/.test(from.headers.cookie);
const went = []; let faceless = false;
let busy = 0; // How many lists of frames to turn away.
const access = createServer((from, to) => {
  if (from.url === "/sign-in") return to.writeHead(200, { "set-cookie": "CF_Authorization=ok; HttpOnly; Path=/" }).end();
  if (!signedIn(from)) return to.writeHead(302, { location: "https://access.invalid/" }).end();
  if (busy && from.url.endsWith("/frames")) return busy--, to.writeHead(503).end();
  if (from.url === "/page") return to.writeHead(200, {"content-type": "text/html"}).end("<title>Form</title><h1>A form</h1>");
  if (from.method === "POST" && !from.url.endsWith("/frames")) went.push(from.url.replace(/coglet-?runtime:[^/]+|\/runtimes\/[0-9a-f-]{12,}/, "/runtimes/ID"));
  if (faceless && from.url.endsWith("/face")) return to.writeHead(404).end();
  const on = upstream(from);
  on.on("response", (answer) => { to.writeHead(answer.statusCode, answer.headers); answer.pipe(to); });
  on.on("error", () => to.destroy());
  to.on("close", () => on.destroy());
  from.pipe(on);
});
const sockets = []; // Whether each was signed in.
access.on("upgrade", (from, socket) => {
  sockets.push(signedIn(from));
  socket.end("HTTP/1.1 302 Found\r\nlocation: https://access.invalid/\r\n\r\n");
});
await once(access.listen(0, "127.0.0.1"), "listening");
const HOST = `http://127.0.0.1:${access.address().port}`;


const COGLETS = `export const graph = {run: async ({text}, call) => { const page = await call('browser.use_open_tab', {}); return page.error ? 'No page: ' + page.error : 'The title is ' + page.title; }};`;
const { chmod, writeFile } = await import("node:fs/promises");
const X = "/home/user/chromelet/extension", root = `${dir}/extension`, profile = `${dir}/profile`;
cpSync(X, root, { recursive: true, filter: (p) => !p.includes("node_modules") });
const rewrite = (f, change) => writeFileSync(`${root}/${f}`, change(readFileSync(`${root}/${f}`, "utf8")));
const live = "https://cogora.nexus.softmax.com";
rewrite("manifest.json", (t) => JSON.stringify({ ...JSON.parse(t), host_permissions: ["http://127.0.0.1/*"] }));
for (const f of ["companion.js", "voice.html"]) rewrite(f, (t) => t.replace(live, HOST));
writeFileSync(`${root}/graph/index.js`, COGLETS);
mkdirSync(`${profile}/NativeMessagingHosts`, { recursive: true });
const app = `${dir}/host.cjs`; await writeFile(app, `#!${process.execPath}\nprocess.exit(0);\n`); await chmod(app, 0o755);
writeFileSync(`${profile}/NativeMessagingHosts/com.softmax.browser.json`, JSON.stringify({ name: "com.softmax.browser", description: "t", path: app, type: "stdio", allowed_origins: ["chrome-extension://cknfnngnbjjibipdknkkbgiknfnjjkep/"] }));
const context = await chromium.launchPersistentContext(profile, { channel: "chromium", headless: true, args: [`--disable-extensions-except=${root}`, `--load-extension=${root}`] });
const until = async (test, what, n = 600) => { for (let i = 0; i < n; i++) { const v = await test(); if (v) return v; await new Promise((r) => setTimeout(r, 25)); } throw new Error("timed out: " + what); };
const sw = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
const setup = await until(() => context.pages().find((p) => p.url().endsWith('/setup.html')), 'setup');
const page = await context.newPage();
await page.goto(`${HOST}/sign-in`); if (process.env.OUT !== "1") {} await page.goto(`${HOST}/page`); await setup.close();
const bear = () => page.frames().find((f) => f.url().includes("bear.html"));
await until(async () => { try { return await bear()?.locator("#bear").isVisible(); } catch { return false; } }, "the bear");
const text = async () => { try { return await bear().locator("#text").textContent(); } catch { return ""; } };
async function say(what, expect, n) {
  went.length = 0; const t = performance.now();
  if (!await bear().locator("#say").isVisible()) await bear().locator("#bear").click();
  await bear().locator("#say").fill(what); await bear().locator("#say").press("Enter");
  await until(async () => (await text())?.includes(expect), `${expect} (it says: ${await text()})`, n);
  console.log("ok  ", what, "->", (await text()).slice(0, 60), Math.round(performance.now() - t) + " ms", JSON.stringify(went));
}
const kept = async () => console.log("     failures kept:", JSON.stringify((await sw.evaluate(() => chrome.storage.local.get("server_failures"))).server_failures?.map(({ what, status, error }) => [what, status, error])));
try {
  await new Promise((r) => setTimeout(r, 1500));
  answers.push("First."); await say("one", "First.", 120).catch(async (e) => { console.log(e.message); for (const wait of [100, 5000, 10000, 25000]) { await new Promise((r) => setTimeout(r, wait)); console.log(wait, await text(), JSON.stringify(await sw.evaluate(() => chrome.storage.session.get("bear")))); } });
  answers.push("Second."); await say("two", "Second.");
  answers.push("CHROME_TASK: send it"); await sw.evaluate(() => chrome.storage.local.set({ noAppRules: true }));
  await say("do a task", "The title is Form");
  const calls = asked.length; await cogora.stop(); await say("while Cogora is away", "reach"); await kept();
  await cogora.start(); await new Promise((r) => setTimeout(r, 7000)); answers.push("Back."); await say("after it is back", "Back.");
  faceless = true; await cogora.stop(); await cogora.start(); await new Promise((r) => setTimeout(r, 7000));
  answers.push("By request."); await say("a server without the new call", "By request."); answers.push("Again by request."); await say("again", "Again by request."); await kept();
  faceless = false; expired = true; await cogora.stop(); await cogora.start(); await new Promise((r) => setTimeout(r, 5000)); await say("signed out", "Sign in");
  expired = false; answers.push("In again."); await say("signed in again", "In again."); await new Promise((r) => setTimeout(r, 1500)); answers.push("Over it."); await say("and once more", "Over it.");
  // An older answer that is just coming in when the next question goes out.
  let wrong = 0; for (let i = 0; i < 40; i++) {
    answers.push("A" + i + "."); await bear().locator("#say").fill("older"); await bear().locator("#say").press("Enter"); await new Promise((r) => setTimeout(r, 330 + (i * 37) % 160));
    answers.push("B" + i + "."); await bear().locator("#say").fill("newer"); await bear().locator("#say").press("Enter");
    await until(async () => /^[AB]\d+\.$/.test(await text()), "either"); await new Promise((r) => setTimeout(r, 500)); if (await text() !== "B" + i + ".") { wrong++; console.log("     got", await text(), "for B" + i); }
    answers.length = 0; }
  console.log("wrong answers:", wrong, "of 40");
  const n = asked.length; await sw.evaluate(() => chrome.action.onClicked.dispatch()); await new Promise((r) => setTimeout(r, 1500));
  console.log("off: hidden page there:", await sw.evaluate(() => chrome.offscreen.hasDocument()), "runtimes:", (await cogora.call("GET", "/v1/runtimes")).body.runtimes.length);
} catch (e) { console.log("FAIL", e.stack.slice(0, 700)); await kept(); console.log(JSON.stringify(went)); }
await context.close(); await cogora.close(); process.exit(0);
