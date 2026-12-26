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
  const q = JSON.parse(body); asked.push(q.messages); const content = (process.env.ECHO ? "Re " + (/(typed \d+|What do you say)/.exec(JSON.stringify(q.messages.at(-1)))?.[0] ?? "nothing") + "." : answers.shift() ?? "None.");
  if (!q.stream) return to.end(JSON.stringify({ choices: [{ message: { content } }] }));
  to.writeHead(200, { "content-type": "text/event-stream" });
  to.end(`data: ${JSON.stringify({ choices: [{ delta: { content } }] })}\n\ndata: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`);
});
await once(provider.listen(0, "127.0.0.1"), "listening");
writeFileSync(`${dir}/key`, "test-key\n");
// The voice: a second of a tone for each text, in ten pieces.
const RATE = 24000, spoken = []; let voice = { status: 200, slow: 20 };
const mouth = createServer(async (q, r) => {
  let body = ""; for await (const part of q) body += part;
  const about = { input: JSON.parse(body).input, ended: false }; spoken.push(about); r.on("close", () => { about.ended = true; });
  if (voice.hangs) return;
  if (voice.status !== 200 || voice.after === spoken.length - 1) return r.writeHead(voice.status === 200 ? 500 : voice.status).end();
  r.writeHead(200, { "content-type": `audio/pcm;rate=${RATE}` });
  for (let n = 0; n < 10; n++) {
    const piece = Buffer.alloc(RATE / 5); for (let i = 0; i < piece.length / 2; i++) piece.writeInt16LE(9000 * Math.sin(2 * Math.PI * 440 * (n * piece.length / 2 + i) / RATE), 2 * i);
    if (voice.breaks && n === 3) return r.destroy();
    r.write(piece); await new Promise((d) => setTimeout(d, voice.slow));
  }
  r.end();
}); await once(mouth.listen(0, "127.0.0.1"), "listening");
const cogora = await serve({
  cogorad, accounts: "http://127.0.0.1:1", // Nobody signs in at softmax.com here.
  chat: { adapter, key: `${dir}/key`, url: `http://127.0.0.1:${provider.address().port}`, ...(process.env.MUTE ? {} : { speak: `http://127.0.0.1:${mouth.address().port}` }) },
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
  on.on("response", (answer) => { to.writeHead(answer.statusCode, answer.headers); answer.pipe(to); answer.on("error", () => to.destroy()); });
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
writeFileSync(`${root}/speech.js`, `export const recognizer = async () => ({state: 'available', make: () => { const r = {start() { setTimeout(() => r.onresult?.({results: [[{transcript: 'What do you say?'}]]}), 50); }, stop() { setTimeout(() => r.onend?.(), 50); }, abort() { r.onend?.(); }}; return r; }});`);
mkdirSync(`${profile}/NativeMessagingHosts`, { recursive: true });
const app = `${dir}/host.cjs`; await writeFile(app, `#!${process.execPath}\nprocess.exit(0);\n`); await chmod(app, 0o755);
writeFileSync(`${profile}/NativeMessagingHosts/com.softmax.browser.json`, JSON.stringify({ name: "com.softmax.browser", description: "t", path: app, type: "stdio", allowed_origins: ["chrome-extension://cknfnngnbjjibipdknkkbgiknfnjjkep/"] }));
const context = await chromium.launchPersistentContext(profile, { channel: "chromium", headless: true, args: ["--autoplay-policy=document-user-activation-required", "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", `--disable-extensions-except=${root}`, `--load-extension=${root}`] });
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

// What Chrome's own voice is given. Chromium has none here, so one is pretended.
await sw.evaluate(() => { globalThis.local = []; chrome.tts.getVoices = async () => [{ voiceName: "Near", lang: navigator.language, remote: false }];
  chrome.tts.speak = async (text, { onEvent }) => { local.push(text); setTimeout(() => onEvent({ type: "end" }), 200); }; });
const cdp = async () => { const hidden = context.backgroundPages; return hidden; };
const views = []; await sw.evaluate(() => 0);
const looks = () => bear().evaluate(() => document.body.dataset.show ?? document.querySelector("#bear")?.getAttribute("aria-label") ?? "");
// A spoken question: the hidden page's part (speech.js) is replaced by one with fixed words.
const holds = async (answer) => {
  spoken.length = 0; await sw.evaluate(() => { local.length = 0; });
  answers.push(answer); await page.bringToFront(); await page.locator("body").click({ position: { x: 5, y: 5 } });
  await page.keyboard.down("AltRight"); await new Promise((r) => setTimeout(r, 900)); await page.keyboard.up("AltRight");
  await until(async () => (await text())?.includes(answer.slice(0, 10)), `${answer} (it says: ${await text()})`);
  return performance.now();
};
const state = () => sw.evaluate(async () => { const [c] = await chrome.runtime.getContexts({ contextTypes: ["OFFSCREEN_DOCUMENT"] }); return { hidden: Boolean(c), local }; });
const out = async (what, t) => { await until(async () => !/speak/i.test(await looks()), "silent again", 1200); console.log("ok  ", what, Math.round(performance.now() - t) + " ms", "Cogora:", JSON.stringify(spoken.map((s) => [s.input, s.ended])), "this computer:", JSON.stringify((await state()).local)); };
const only = process.env.ONLY;
try {
  if (process.env.ECHO) await new Promise((r) => setTimeout(r, 2500));
  if (!process.env.ECHO) {
  await new Promise((r) => setTimeout(r, 2000));
  let t = await holds("Hello there. I am a bear. And I like honey."); console.log("looks", await looks()); await out("all of it", t); await kept();
  if (!process.env.MUTE) {
  voice.after = 1; t = await holds("First sentence. Second sentence. Third one."); await out("the second piece fails", t); await kept();
  t = await holds("Right after a failure."); await out("soon after", t);
  // A new hidden page asks again at once.
  const anew = async () => { delete voice.after; Object.assign(voice, { status: 200, breaks: false, hangs: false, slow: 20 }); await sw.evaluate(() => chrome.offscreen.closeDocument()); answers.push("Typed."); await say("typed", "Typed."); await new Promise((r) => setTimeout(r, 1500)); };
  await anew(); voice.breaks = true; t = await holds("It breaks off."); await out("the sound breaks off", t);
  await anew(); voice.status = 500; t = await holds("Refused by it."); await out("the voice answers 500", t);
  await anew(); voice.hangs = true; t = await holds("It hangs now."); await out("the voice hangs", t); await kept();
  await cogora.stop(); await cogora.start(); await new Promise((r) => setTimeout(r, 7000));
  await anew(); voice.slow = 300; t = await holds("A long answer that somebody stops. Then more. And more."); await new Promise((r) => setTimeout(r, 1200)); const before = spoken.length; t = performance.now();
  await page.keyboard.down("AltRight"); await until(async () => !/speak/i.test(await looks()), "stopped"); console.log("ok   holding Option stops it", Math.round(performance.now() - t) + " ms"); await new Promise((r) => setTimeout(r, 1500)); console.log("     Cogora:", JSON.stringify(spoken.map((s) => [s.input, s.ended])), "this computer:", JSON.stringify((await state()).local)); answers.push("Later."); await page.keyboard.up("AltRight");
  }
  }
  for (let i = 0; i < 6; i++) {
    const wait = [2500, 0, 50, 100, 200, 400][i % 6]; answers.length = 0; spoken.length = 0; const n = asked.length;
    await page.bringToFront(); await page.keyboard.down("AltRight"); await new Promise((r) => setTimeout(r, 900)); answers.push("Spoken " + i + "."); await page.keyboard.up("AltRight");
    await new Promise((r) => setTimeout(r, wait)); answers.push("Typed " + i + ".");
    await bear().locator("#say").isVisible() || await bear().locator("#bear").click(); await bear().locator("#say").fill("typed " + i); await bear().locator("#say").press("Enter");
    const t0 = performance.now(); let last = ""; const seen = []; while (performance.now() - t0 < 14000) { const now = await text(); if (now !== last) seen.push([Math.round(performance.now() - t0), last = now]); if (now === `Re typed ${i}.` && performance.now() - t0 > 2500) break; await new Promise((r) => setTimeout(r, 20)); }
    console.log("wait", wait, "model asked", asked.length - n, JSON.stringify(seen), "spoken", spoken.length);
  }
  await kept();
  const hid = await context.newCDPSession(page).catch(() => null);
  for (let i = 0; i < 40; i++) {
    const word = i % 2 ? "typed" : "typed " + (100 + i), want = i % 2 ? "Re nothing." : `Re typed ${100 + i}.`;
    const n = asked.length, t0 = performance.now(); await bear().locator("#say").fill(word); await bear().locator("#say").press("Enter");
    await new Promise((r) => setTimeout(r, 30)); let ok = false;
    while (performance.now() - t0 < 45000) { const now = await text(); if (now === want) { ok = true; break; } if (now !== "Thinking…" && now !== "" ) { console.log("  says", now); await new Promise((r) => setTimeout(r, 500)); } await new Promise((r) => setTimeout(r, 20)); if (/reach|again/.test(now)) break; }
    if (!ok || performance.now() - t0 > 1500) { console.log(i, word, ok, Math.round(performance.now() - t0), "model asked", asked.length - n, JSON.stringify(asked.slice(n).map((m) => m.at(-1).content.slice(-200)))); await kept(); }
  }
  console.log("quick typing done");
} catch (e) { console.log("FAIL", e.stack.slice(0, 700)); await kept(); console.log(JSON.stringify(went)); }
await context.close(); await cogora.close(); process.exit(0);
