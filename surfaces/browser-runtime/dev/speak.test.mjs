// Babybear answering aloud with Cogora's voice, and what happens to a question when the
// connection breaks, in Chromium:
//
//   node dev/speak.test.mjs COGORAD COGORA_ADAPTER [WORDS OF ONE TEST]
//
// Run build.sh first. The model and the voice are stand-ins.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { connect, createServer as createTcp } from "node:net";
import { tmpdir } from "node:os";
import { ears } from "./ears.mjs";
import { serve, USER } from "./server.mjs";
import { demos, store } from "./store.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const [cogorad, adapter, only] = process.argv.slice(2);
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The model. `answers` writes the next ones: it gets `say`, which sends a piece. */
const asked = [];
let answers = async (say) => say("Done.");
const model = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  asked.push(JSON.parse(body).messages.at(-1).content);
  response.writeHead(200, { "content-type": "text/event-stream" });
  await answers((content) => response.write(`data: ${JSON.stringify({ choices: [{ delta: { content } }] })}\n\n`));
  response.end(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`);
}).listen(0, "127.0.0.1");
await once(model, "listening");

/** The voice: half a second of a tone for each text, in ten pieces. `later` changes it for
 *  the texts after the first one. */
const RATE = 24_000, spoken = [];
let voice = { status: 200, slow: 0, breaks: false };
const mouth = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  const about = { ...JSON.parse(body), key: request.headers.authorization, at: performance.now(), ended: false };
  spoken.push(about);
  const { status, slow, breaks, silent, begins = 0, pieces = 10 } = { ...voice, ...(spoken.length > 1 && voice.later) };
  response.on("close", () => { about.ended = true; });
  if (silent) return;
  if (status !== 200) return response.writeHead(status).end();
  await wait(begins);
  response.writeHead(200, { "content-type": `audio/pcm;rate=${voice.rate ?? RATE}` });
  for (let n = 0; n < pieces; n++) {
    const piece = Buffer.alloc(RATE / 10);
    for (let i = 0; i < piece.length / 2; i++) piece.writeInt16LE(9000 * Math.sin(2 * Math.PI * 440 * (n * piece.length / 2 + i) / RATE), 2 * i);
    if (breaks && n === 3) return response.destroy();
    response.write(piece);
    await wait(slow);
  }
  response.end();
}).listen(0, "127.0.0.1");
await once(mouth, "listening");
const heard = await ears();
const dir = mkdtempSync(`${tmpdir()}/coglet-speak-`);
writeFileSync(`${dir}/key`, "test-key\n");
const at = (server) => `http://127.0.0.1:${server.address().port}`;
const cogora = await serve({ cogorad, chat: { adapter, key: `${dir}/key`, url: at(model), hear: heard.url, speak: at(mouth) } });
await store(cogora.call, `/user/${USER}/cogent`, demos.cogent, { route_targets: [`/user/${USER}/runtimes`] });
await cogora.call("POST", `/v1/coglets/user/${USER}/cogent:start`);
const browser = await chromium.launch({ args: [
  "--autoplay-policy=document-user-activation-required", "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
] });

async function until(test, what, ms = 15_000) {
  for (const end = performance.now() + ms; performance.now() < end;) {
    const value = await test();
    if (value) return value;
    await wait(20);
  }
  throw new Error(`timed out: ${what}`);
}
const NO_SPEECH = "I cannot speak right now. You can type, and read my answers.";
/** Notes what is heard, from Cogora in `heard`, `{at, seconds}` with when it begins, and in
 *  `system` whatever the browser's own voice or recognition is asked to do. */
function prepare() {
  window.heard = []; window.system = []; window.looks = [];
  const start = AudioBufferSourceNode.prototype.start;
  AudioBufferSourceNode.prototype.start = function (at) {
    window.heard.push({ at, seconds: this.buffer.duration, loud: Math.max(...this.buffer.getChannelData(0)), now: performance.now() });
    return start.call(this, at);
  };
  const synthesis = { speak(utterance) { window.system.push(utterance.text); }, cancel() {} };
  window.SpeechRecognition = window.webkitSpeechRecognition = class {
    static available = async () => { window.system.push("available"); return "available"; };
    start() { window.system.push("recognition"); }
  };
  Object.defineProperty(window, "speechSynthesis", { value: synthesis });
  Object.defineProperty(navigator.permissions, "query", { value: async () => ({ state: "granted" }) });
}
/** `checks` answers the page's checks whether Cogora speaks, the first one with the first of
 *  them: a status, "lost", "never", or a promise until which Cogora does not get it. Without
 *  one left, Cogora answers. With `early` the page is used before the first check is back,
 *  and with `unused` nobody touches it. */
async function open(attributes = 'cogent="cogent"', also, url = cogora.url, { checks = [], early, unused } = {}) {
  const page = await browser.newPage();
  await page.addInitScript(prepare);
  if (also) await page.addInitScript(also);
  page.on("pageerror", (e) => console.error("page error:", e.message));
  const bear = page.locator("coglet-babybear"), offers = [];
  page.on("response", (response) => { if (response.url().endsWith("/speak") && response.request().method() === "GET") offers.push(response.status()); });
  await page.route("**/runtime/bear.html", (route) => route.fulfill({ contentType: "text/html", body: `<!doctype html><p>A page</p>
    <coglet-babybear always ${attributes}></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>` }));
  let checked = 0;
  const warned = [];
  page.on("console", (message) => { if (message.type() === "warning") warned.push(message.text()); });
  await page.route("**/v1/runtimes/speak", async (route) => {
    if (route.request().method() !== "GET") return route.continue();
    const how = checks[checked++];
    if (how === "never") return;
    if (how === "lost") return route.abort();
    if (typeof how === "number") return route.fulfill({ status: how });
    await how;
    await route.continue();
  });
  await page.goto(`${url}/runtime/bear.html`);
  await until(() => bear.isVisible(), "the bear shows");
  await until(() => early ? checked : offers.length || checks[0] === "lost" && checked, "it asks who speaks");
  await wait(50);
  const bubble = bear.locator("#bubble");
  if (!unused) await bear.locator("#bear").click();
  return Object.assign(page, {
    bear, offers, warned,
    checked: () => checked,
    ask: async (text) => {
      if (unused) return bear.evaluate((bear, text) => bear.ask(text), text);
      await bear.locator("input").fill(text); await bear.locator("input").press("Enter");
    },
    bubble: () => bubble.textContent(),
    /** Waits for the line about the voice to read `text`. */
    notice: async (text, ms) => {
      const line = () => bear.locator("#voice").textContent();
      try { return await until(async () => await line() === text, `the voice line reads "${text}"`, ms); }
      catch (error) { throw new Error(`${error.message}, and not "${await line()}"`); }
    },
    says: async (text, ms) => {
      try { return await until(async () => await bubble.textContent() === text, `it says "${text}"`, ms); }
      catch (error) { throw new Error(`${error.message}, and not "${await bubble.textContent()}"`); }
    },
    looks: (name) => until(async () => await bear.locator("#bear").getAttribute("aria-label") === `Babybear, ${name}`, name),
    get: (what) => page.evaluate((what) => window[what], what),
  });
}

let failed = false;
async function check(name, body) {
  if (only && !name.includes(only)) return;
  const began = performance.now();
  voice = { status: 200, slow: 0, breaks: false };
  answers = async (say) => say("Done.");
  spoken.length = 0;
  try {
    const note = await body();
    console.log(`ok   ${name} (${Math.round(performance.now() - began)} ms)${note ? `: ${note}` : ""}`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
}

await check("the first sentence shows and is heard while the model writes the rest", async () => {
  const page = await open();
  assert.deepEqual(page.offers, [204]);
  let on;
  const more = new Promise((resolve) => { on = resolve; });
  answers = async (say) => {
    say("🐻\nHello"); await wait(50); say(" there. I am"); await more;
    say(" a bear. And I like honey.\n> hop"); say(" ball\nDo you?");
  };
  await page.ask("Who are you?");
  await page.says("🐻\nHello there. I am");
  await until(async () => (await page.get("heard")).length, "it is heard");
  await page.looks("speaking");
  assert.deepEqual(spoken.map(({ input }) => input), ["Hello there."]);
  assert.equal(spoken[0].key, "Bearer test-key");
  on();
  await page.says("🐻\nHello there. I am a bear. And I like honey.\nDo you?");
  await page.looks("idle");
  assert.equal(spoken.map(({ input }) => input.replace(/\s+/g, " ")).join(" "), "Hello there. I am a bear. And I like honey. Do you?");
  const heard = await page.get("heard");
  const seconds = heard.reduce((sum, { seconds }) => sum + seconds, 0);
  assert.ok(Math.abs(seconds - spoken.length / 2) < 0.001, `all of the sound: ${seconds} s`);
  assert.ok(heard.every(({ loud }) => loud > 0.2 && loud < 0.35), "as loud as it was");
  for (const [n, { at, seconds }] of heard.entries()) if (n) assert.ok(at >= heard[n - 1].at + heard[n - 1].seconds - 1e-6, "one after the other");
  assert.deepEqual(await page.get("system"), [], "the browser says nothing");
  await page.close();
});
await check("a line's end that comes alone does not make it say everything again", async () => {
  const page = await open();
  for (const [pieces, last] of [[["One. ", "Two.", "\n", "> hop"], "One. Two."], [["Three. ", "Four.\n"], "Three. Four."]]) {
    answers = async (say) => { for (const piece of pieces) { say(piece); await wait(250); } };
    await page.ask("Count");
    await page.looks("speaking");
    await page.says(last);
    await page.looks("idle");
  }
  assert.deepEqual(spoken.map(({ input }) => input), ["One.", "Two.", "Three.", "Four."]);
  await page.close();
});
await check("without a gap between the pieces of a sentence", async () => {
  const page = await open();
  voice.slow = 20;
  await page.ask("Hi"); await page.looks("speaking"); await page.looks("idle");
  const heard = await page.get("heard");
  assert.ok(heard.length > 2, "it did not wait for all of it");
  for (const [n, { at }] of heard.entries()) if (n) assert.ok(Math.abs(at - heard[n - 1].at - heard[n - 1].seconds) < 1e-6, `piece ${n}`);
  await page.close();
});
await check("Escape, the speaker button and the next question end what is said", async () => {
  const page = await open();
  voice.slow = 200;
  for (const end of ["Escape", "sound", "ask"]) {
    answers = async (say) => { say("One. "); await wait(700); say("Two."); };
    const before = spoken.length;
    await page.ask("Count"); await page.looks("speaking");
    if (end === "Escape") await page.bear.locator("input").press("Escape");
    if (end === "sound") await page.bear.locator("#sound").click();
    if (end === "ask") { answers = async (say) => say("Three."); await page.ask("Go on"); }
    await until(() => spoken[before].ended, "the voice ends");
    if (end !== "ask") {
      const heard = (await page.get("heard")).length;
      await wait(300);
      assert.equal((await page.get("heard")).length, heard, "nothing more is heard");
    }
    if (end === "ask") { await page.says("Three."); await page.looks("speaking"); await page.looks("idle"); break; }
    await page.says("One. Two.");
    await wait(300); await page.looks("idle");
    assert.equal(spoken.length, before + 1, "the rest is not said");
    if (end === "sound") {
      await page.ask("Count"); await page.says("One. Two.");
      assert.equal(spoken.length, before + 1, "nothing is said while it is off");
      await page.bear.locator("#sound").click();
    }
  }
  assert.deepEqual(await page.get("system"), []);
  await page.close();
});
await check("Option ends it too, and what comes later does not hide what somebody says", async () => {
  heard.said = () => "Wait";
  const page = await open();
  voice.slow = 100;
  answers = async (say) => { say("One. "); await wait(1200); say("Two. "); await wait(5000); say("Three."); };
  await page.ask("Count"); await page.looks("speaking");
  await page.keyboard.down("Alt"); await page.says("Wait");
  await wait(1500);
  assert.equal(await page.bubble(), "Wait");
  answers = async (say) => say("Yes?");
  await page.keyboard.up("Alt");
  await page.says("Yes?");
  assert.match(asked.at(-1), /Wait/);
  await page.close();
});
await check("somebody who only ever held Option hears the answer, at whatever rate it is", async () => {
  heard.said = (pieces, over) => over ? "Make it cozy." : "Make it";
  for (const [rate, ends] of [[24_000, 24_000], [48_000, 24_000], [48_000, 48_000]]) {
    voice.rate = rate;
    // The page must not learn of a click, and Playwright's `evaluate` counts as one.
    const page = await browser.newPage(), said = [];
    page.on("console", (message) => { if (message.text().startsWith("heard ")) said.push(message.text().split(" ").slice(1).map(Number)); });
    await page.addInitScript(prepare);
    await page.addInitScript((last) => {
      if (last !== 24_000) localStorage.setItem("babybear-rate", last);
      const start = AudioBufferSourceNode.prototype.start;
      AudioBufferSourceNode.prototype.start = function (at) { console.log("heard", this.buffer.sampleRate, this.context.sampleRate, this.context.state === "running" ? 1 : 0); return start.call(this, at); };
    }, ends);
    let offers = 0;
    page.on("response", (response) => { if (/\/(speak|hear)$/.test(response.url())) offers++; });
    await page.route("**/runtime/bear.html", (route) => route.fulfill({ contentType: "text/html", body: `<!doctype html>
      <coglet-babybear always cogent="cogent"></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>` }));
    await page.goto(`${cogora.url}/runtime/bear.html`);
    await until(() => offers === 2, "it asks who hears and speaks");
    await wait(300);
    await page.keyboard.down("Alt"); await wait(1500); await page.keyboard.up("Alt");
    await until(() => said.length, `it is heard, ${rate}`);
    assert.deepEqual(said[0], [rate, ends, 1]);
    await page.close();
  }
});
await check("nobody waits long for a voice that takes the text and says nothing", async () => {
  const page = await open();
  voice.silent = true;
  await page.ask("Count");
  await until(() => spoken.length, "it is asked");
  const began = performance.now();
  await page.notice(NO_SPEECH);
  const ms = performance.now() - began;
  assert.ok(ms < 7500, `it took ${ms} ms`); // It tries twice.
  await page.says("Done."); await page.looks("idle");
  assert.deepEqual(await page.get("system"), []);
  await page.close();
});
await check("an answer that comes while somebody holds Option and says nothing stays", async () => {
  const page = await open();
  let on;
  const more = new Promise((resolve) => { on = resolve; });
  answers = async (say) => { say("One. "); await more; say("Two."); };
  await page.ask("Count"); await page.says("One.");
  await page.keyboard.down("Alt"); await page.looks("listening");
  on();
  await page.says("One. Two."); // The page has it, and somebody still holds the key.
  await page.keyboard.up("Alt");
  await page.looks("idle");
  await page.says("One. Two.");
  const next = new Promise((resolve) => { on = resolve; });
  answers = async (say) => { say("Three. "); await next; say("Four."); };
  await page.ask("Go on"); await page.says("Three.");
  await page.keyboard.down("Alt"); await page.looks("listening");
  on();
  await page.says("Three. Four.");
  await page.keyboard.press("a"); // Option was not meant for the bear.
  await page.looks("idle");
  await page.says("Three. Four.");
  await page.keyboard.up("Alt");
  await page.close();
});
await check("a later sentence may take as long as the one before is heard", async () => {
  const page = await open();
  Object.assign(voice, { pieces: 80, later: { pieces: 10, begins: 3500 } });
  answers = async (say) => { say("One. "); await wait(200); say("Two."); };
  await page.ask("Count"); await page.looks("speaking");
  await page.looks("idle");
  assert.deepEqual(spoken.map(({ input }) => input), ["One.", "Two."]);
  assert.deepEqual(await page.get("system"), []);
  const seconds = (await page.get("heard")).reduce((all, { seconds }) => all + seconds, 0);
  assert.ok(Math.abs(seconds - 4.5) < 0.01, `${seconds} s are heard`);
  await page.close();
});
const later = (page) => page.evaluate(() => { const now = performance.now.bind(performance); performance.now = () => now() + 121_000; });
await check("a voice that fails is left alone until Cogora says again that it speaks", async () => {
  const page = await open();
  voice.status = 500;
  await page.ask("One"); await page.notice(NO_SPEECH); await page.says("Done.");
  const before = spoken.length;
  await page.ask("Two"); await page.says("Done."); await page.looks("idle");
  assert.equal(spoken.length, before, "it does not try again at once");
  // Using the page is enough to learn that the voice is back.
  voice.status = 200;
  await later(page);
  await page.mouse.move(5, 5); await page.mouse.move(9, 9);
  await page.notice("");
  await page.ask("Three"); await page.looks("speaking"); await page.looks("idle");
  assert.deepEqual(await page.get("system"), []);
  await page.close();
});
await check("when Cogora's voice fails or is missing, the answer is text and the browser says nothing", async () => {
  // A refused key comes last: after it Cogora says that it has no voice.
  for (const how of [{ status: 500 }, { breaks: true, slow: 150 }, { status: 401 }]) {
    const page = await open();
    Object.assign(voice, { status: 200, breaks: false }, how);
    answers = async (say) => { say("One. "); await wait(200); say("Two."); };
    assert.deepEqual(page.offers, [204]);
    await page.ask("Count"); await page.says("One. Two.");
    await page.notice(NO_SPEECH);
    await page.looks("idle");
    if (how.breaks) assert.ok((await page.get("heard")).length, "it failed after some sound");
    assert.deepEqual(await page.get("system"), []);
    await page.close();
  }
  const page = await open(); // Its key was refused.
  assert.deepEqual(page.offers, [404]);
  await page.notice(NO_SPEECH);
  await page.ask("Count"); await page.says("One. Two."); await page.looks("idle");
  assert.deepEqual(await page.get("system"), []);
  await page.close();
  await cogora.stop(); await cogora.start(); // It forgets that.
  await until(async () => (await cogora.call("GET", "/v1/runtimes/speak")).status === 204, "the adapter is back", 40_000);
});
/** Cogora's sound goes wrong on its way to the page. `faults` has what happens to the next
 *  requests for sound: after a 200 the body "breaks" off, stays "empty", or "stalls" after
 *  its first part. `posts` notes what was asked for. */
function faulty() {
  window.faults = []; window.posts = [];
  const real = fetch;
  window.fetch = async (url, how) => {
    if (how?.method !== "POST" || !String(url).endsWith("/speak")) return real(url, how);
    window.posts.push(JSON.parse(how.body).text);
    const fault = window.faults.shift();
    if (!fault) return real(url, how);
    const body = new ReadableStream({
      start(to) {
        how.signal.addEventListener("abort", () => to.error(how.signal.reason));
        if (fault === "stalls") to.enqueue(new Uint8Array(9600));
        if (fault === "breaks") setTimeout(() => to.error(new TypeError("network error")), 50);
      },
    });
    return new Response(body, { headers: { "content-type": "audio/pcm;rate=24000" } });
  };
}
/** Asks, and waits until the answer was heard. */
async function hears(page, text = "Count") {
  const before = (await page.get("heard")).length;
  await page.ask(text);
  await until(async () => (await page.get("heard")).length > before, `an answer to "${text}" is heard`, 8000);
  await page.looks("idle");
}
await check("after a first check that fails, the next answer has Cogora's voice", async () => {
  const page = await open(undefined, undefined, undefined, { checks: ["lost"], unused: true });
  await page.notice(NO_SPEECH);
  await hears(page);
  await page.notice("");
  assert.equal(page.checked(), 2);
  assert.deepEqual(page.warned.filter((line) => line.includes("voice is off")), ["Babybear's voice is off: the check got no answer"]);
  await page.close();
});
await check("an answer that begins before the first check is back still has the voice", async () => {
  let release;
  const checks = [new Promise((resolve) => { release = resolve; })];
  const page = await open(undefined, undefined, undefined, { checks, early: true });
  answers = async (say) => say("Here.");
  await page.ask("Hi");
  await page.says("Here.", 1000); // The text does not wait.
  assert.deepEqual(page.offers, []);
  release();
  await until(async () => (await page.get("heard")).length, "it is heard", 5000);
  await page.close();
});
await check("a check that never returns holds back no text, and is given up", async () => {
  const page = await open(undefined, undefined, undefined, { checks: ["never"], early: true });
  await page.ask("Hi");
  await page.says("Done.", 1000);
  await page.looks("idle");
  await page.notice(NO_SPEECH, 12_000);
  assert.ok(page.warned.includes("Babybear's voice is off: the check got no answer"), `${page.warned}`);
  await hears(page);
  await page.notice("");
  await page.close();
});
await check("after a 503 an idle page asks nothing, and using it brings the voice", async () => {
  const page = await open(undefined, undefined, undefined, { checks: [503], unused: true });
  await page.notice(NO_SPEECH);
  await wait(4000);
  assert.equal(page.checked(), 1, "an idle page does not ask");
  await page.mouse.move(5, 5);
  await page.notice("", 3000);
  assert.equal(page.checked(), 2);
  await page.close();
});
await check("after a 503 the voice comes back with the network", async () => {
  const page = await open(undefined, undefined, undefined, { checks: [503], unused: true });
  await page.notice(NO_SPEECH);
  // The network's return also starts the bear anew, which asks again. Here that never ends.
  await page.route(/\/v1\/runtimes\/[^/]+\/coglets/, () => {});
  await page.evaluate(() => dispatchEvent(new Event("online")));
  await page.notice("", 3000);
  await page.close();
});
await check("after a 404 using the page brings the voice, without an answer in between", async () => {
  const page = await open(undefined, undefined, undefined, { checks: [404] });
  await page.notice(NO_SPEECH);
  await later(page);
  await page.mouse.move(5, 5);
  await page.notice("", 3000);
  await hears(page);
  await page.close();
});
for (const [fault, reason] of [["breaks", "the response broke off"], ["empty", "no sound in time"], ["stalls", "the sound stopped"]]) {
  await check(`sound that ${fault === "empty" ? "stays away" : fault} after a 200 is asked for once more`, async () => {
    const page = await open(undefined, faulty);
    answers = async (say) => say("One secret. Two.");
    await page.evaluate((fault) => window.faults.push(fault), fault);
    await page.ask("Count");
    await until(async () => (await page.get("posts")).length === 3, "it asks again", 9000);
    await until(() => spoken.length === 2, "both pieces come from Cogora");
    await page.looks("idle");
    assert.deepEqual((await page.get("posts")).sort(), ["One secret.", "One secret.", "Two."]);
    const seconds = (await page.get("heard")).reduce((all, { seconds }) => all + seconds, 0);
    assert.ok(seconds >= 0.99, `${seconds} s are heard`);
    await page.notice("");
    await hears(page);
    assert.ok(page.warned.some((line) => line.startsWith(`Babybear cannot speak through Cogora: ${reason} (`)), `${page.warned}`);
    assert.ok(!page.warned.some((line) => /secret|Count/.test(line)), "no text is logged");
    await page.close();
  });
}
await check("two failures in a row rest shortly, and using the page brings the voice back", async () => {
  const page = await open(undefined, faulty);
  await page.evaluate(() => window.faults.push("breaks", "breaks"));
  await page.ask("One"); await page.notice(NO_SPEECH); await page.says("Done.");
  await page.ask("Two"); await page.says("Done."); await page.looks("idle");
  assert.equal((await page.get("posts")).length, 2, "it rests");
  await wait(5500);
  await page.mouse.move(5, 5);
  await page.notice("", 3000);
  await hears(page);
  await page.close();
});
/** The browser lets no sound start until a click once `window.clicks` is true. */
function silent() {
  let allowed = false;
  addEventListener("pointerdown", () => { allowed ||= Boolean(window.clicks); }, true);
  const { resume } = AudioContext.prototype, state = Object.getOwnPropertyDescriptor(BaseAudioContext.prototype, "state");
  AudioContext.prototype.resume = function () { return allowed ? resume.call(this) : new Promise(() => {}); };
  Object.defineProperty(AudioContext.prototype, "state", { get() { return allowed ? state.get.call(this) : "suspended"; } });
}
await check("sound that the browser does not allow yet asks for a click", async () => {
  const page = await open(undefined, silent);
  await page.ask("One");
  await page.notice("Click the page to turn the sound on.", 5000);
  assert.deepEqual(await page.get("heard"), []);
  await page.evaluate(() => { window.clicks = true; });
  await page.mouse.click(5, 5);
  await page.notice("", 3000);
  await hears(page, "Two");
  assert.deepEqual(page.warned.filter((line) => line.includes("voice is off")), ["Babybear's voice is off: the browser does not allow sound yet"]);
  await page.close();
});
await check("a question under way while Cogora restarts is asked again", async () => {
  const page = await open();
  const before = asked.length;
  answers = async (say) => { await wait(60_000); say("Never."); };
  await page.ask("Are you there?");
  // A debug build of Cogora compiles the Cogent again after the last restart.
  await until(() => asked.length === before + 1, "it is asked", 45_000);
  answers = async (say) => say("Here I am.");
  await cogora.stop();
  await page.says("I lost the connection for a moment. I will ask again.");
  await page.looks("thinking");
  await cogora.start();
  await page.says("Here I am.", 45_000);
  await page.close();
});
await check("a question while there is no connection waits for it", async () => {
  const page = await open();
  await cogora.stop();
  await until(async () => !await page.bear.isVisible(), "the bear goes");
  await page.bear.evaluate((bear) => bear.ask("Can you hear me?"));
  await page.looks("thinking");
  await cogora.start();
  answers = async (say) => say("Yes.");
  await page.says("Yes.", 45_000);
  assert.equal(asked.at(-1), "Can you hear me?");
  await page.close();
});
await check("a dead connection is found when somebody asks, or the network changes", async () => {
  // Between the page and Cogora, and can keep from the page that a socket has ended.
  const sockets = [], port = new URL(cogora.url).port;
  const between = createTcp((page) => {
    const server = connect(port, "127.0.0.1");
    page.once("data", (first) => { if (String(first).includes("/v1/runtimes/ws")) sockets.push(mine); });
    const mine = { dead: false, cut() { this.dead = true; server.destroy(); } };
    page.on("data", (data) => { if (!mine.dead) server.write(data); });
    server.on("data", (data) => page.write(data));
    page.on("close", () => server.destroy());
    server.on("close", () => { if (!mine.dead) page.destroy(); });
    for (const end of [page, server]) end.on("error", () => {});
  }).listen(0, "127.0.0.1");
  await once(between, "listening");
  const page = await open('cogent="cogent"', undefined, at(between));
  assert.equal(sockets.length, 1);
  sockets[0].cut(); await wait(500);
  assert.ok(await page.bear.isVisible(), "the page does not know");
  answers = async (say) => say("Back again.");
  await page.ask("Hello?"); await page.says("Back again.");
  assert.equal(sockets.length, 2);
  await wait(500);
  sockets[1].cut();
  await page.evaluate(() => dispatchEvent(new Event("online")));
  await until(() => sockets.length === 3, "it connects again");
  await page.ask("Hello?"); await page.says("Back again.");
  await page.close();
  between.close();
});
await check("a bear that could not start tries again", async () => {
  let refused = 0;
  const context = await browser.newContext(), page = await context.newPage();
  await page.route(/\/v1\/runtimes\/[^/]+\/coglets$/, (route) => refused++ < 2 ? route.fulfill({ status: 502, body: "no" }) : route.continue());
  await page.route("**/runtime/bear.html", (route) => route.fulfill({ contentType: "text/html", body: `<!doctype html>
    <coglet-babybear always cogent="cogent"></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>` }));
  await page.goto(`${cogora.url}/runtime/bear.html`);
  await until(() => page.locator("coglet-babybear").isVisible(), "the bear shows");
  assert.equal(refused, 3);
  await context.close();
});
await check("without any answer it says so", async () => {
  const page = await open('cogent="cogent"', () => {
    const later = setTimeout; // A minute takes a second.
    window.setTimeout = (what, ms, ...rest) => later(what, ms === 60_000 ? 1000 : ms, ...rest);
  });
  answers = () => wait(4000);
  await page.ask("Hello?");
  await page.says("I got no answer. Please ask me again.");
  await page.looks("oops");
  await page.close();
});

await browser.close();
await cogora.close();
for (const server of [model, mouth]) { heard.close(); server.closeAllConnections(); server.close(); }
rmSync(dir, { recursive: true, force: true });
process.exit(failed ? 1 : 0);
