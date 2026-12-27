// Talking to Babybear with Cogora hearing it, in Chromium with a real microphone path. The
// browser's own recognition and voice are there and must stay unused:
//
//   node dev/hear.test.mjs COGORAD COGORA_ADAPTER
//
// Run build.sh first. What turns the sound into text is a stand-in (ears.mjs), and so is the voice.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { ears } from "./ears.mjs";
import { serve, USER } from "./server.mjs";
import { demos, store } from "./store.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const [cogorad, adapter] = process.argv.slice(2);
const asked = [];
let thinks = 0; // Milliseconds that an answer takes.
const model = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  asked.push(JSON.parse(body).messages.at(-1).content);
  await new Promise((resolve) => setTimeout(resolve, thinks));
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content: "Done." } }] }));
}).listen(0, "127.0.0.1");
await once(model, "listening");
const heard = await ears();
/** The voice: three seconds of a tone for each text. */
const mouth = createServer((request, response) => {
  const sound = Buffer.alloc(2 * 72_000);
  for (let i = 0; i < sound.length / 2; i++) sound.writeInt16LE(9000 * Math.sin(2 * Math.PI * 440 * i / 24_000), 2 * i);
  response.writeHead(200, { "content-type": "audio/pcm;rate=24000" }).end(sound);
}).listen(0, "127.0.0.1");
await once(mouth, "listening");
const dir = mkdtempSync(`${tmpdir()}/coglet-hear-`);
writeFileSync(`${dir}/key`, "test-key\n");

/** What the microphone hears: a tone of 440 Hz, at 48 kHz. */
const TONE = 440, tone = Buffer.alloc(44 + 2 * 48_000);
tone.write("RIFF"); tone.writeUInt32LE(tone.length - 8, 4); tone.write("WAVEfmt ", 8);
[[16, 4, 16], [1, 2, 20], [1, 2, 22], [48_000, 4, 24], [96_000, 4, 28], [2, 2, 32], [16, 2, 34]]
  .forEach(([value, size, at]) => tone.writeUIntLE(value, at, size));
tone.write("data", 36); tone.writeUInt32LE(tone.length - 44, 40);
for (let i = 0; i < 48_000; i++) tone.writeInt16LE(9000 * Math.sin(2 * Math.PI * TONE * i / 48_000), 44 + 2 * i);
writeFileSync(`${dir}/tone.wav`, tone);

const cogora = await serve({ cogorad, chat: {
  adapter, key: `${dir}/key`, url: `http://127.0.0.1:${model.address().port}`, hear: heard.url,
  speak: `http://127.0.0.1:${mouth.address().port}`,
} });
await store(cogora.call, `/user/${USER}/cogent`, demos.cogent, { route_targets: [`/user/${USER}/runtimes`] });
await cogora.call("POST", `/v1/coglets/user/${USER}/cogent:start`);
const browser = await chromium.launch({ args: [
  "--autoplay-policy=document-user-activation-required", // As Chrome has it, and not Playwright.
  "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", `--use-file-for-fake-audio-capture=${dir}/tone.wav`,
] });

async function until(test, what) {
  for (let i = 0; i < 600; i++) {
    const value = await test();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`timed out: ${what}`);
}
const NO_HEARING = "Voice input is not available. You can type to me.";
/** A page whose browser recognizes speech too, and writes down when it is asked to. It must
 *  not be. */
function prepare() {
  window.recognized = 0;
  window.opened = window.nodes = 0;
  window.AudioWorkletNode = class extends AudioWorkletNode { constructor(...all) { super(...all); window.nodes++; } };
  window.SpeechRecognition = window.webkitSpeechRecognition = class {
    static available = async () => { window.recognized++; return "available"; };
    start() { window.recognized++; }
  };
  Object.defineProperty(navigator.permissions, "query", { value: async () => ({ state: "granted" }) });
  const media = navigator.mediaDevices, open = media.getUserMedia.bind(media);
  media.getUserMedia = async (how) => {
    window.opened++;
    await new Promise((resolve) => setTimeout(resolve, window.delays?.shift() ?? 0));
    if (window.broken) throw new Error("odd");
    return open(how);
  };
  window.hushed = 0; // How often Cogora's sound was stopped.
  const stop = AudioBufferSourceNode.prototype.stop;
  AudioBufferSourceNode.prototype.stop = function (...when) { window.hushed++; return stop.apply(this, when); };
  Object.defineProperty(window, "speechSynthesis", { value: {
    speak() { window.recognized++; }, cancel() {},
  } });
}
async function open(attributes = "", also) {
  const page = await browser.newPage();
  await page.addInitScript(prepare);
  if (also) await page.addInitScript(also);
  page.on("pageerror", (e) => console.error("page error:", e.message));
  const offers = [], bear = page.locator("coglet-babybear");
  page.on("response", (response) => { if (response.url().endsWith("/v1/runtimes/hear")) offers.push(response.status()); });
  await page.route("**/runtime/bear.html", (route) => route.fulfill({ contentType: "text/html", body: `<!doctype html><p>A page</p>
    <coglet-babybear always cogent="cogent" ${attributes}></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>` }));
  await page.goto(`${cogora.url}/runtime/bear.html`);
  await until(() => bear.isVisible(), "the bear shows");
  const bubble = bear.locator("#bubble"), face = bear.locator("#bear");
  return Object.assign(page, {
    offers, bear,
    says: async (text) => {
      try { return await until(async () => await bubble.textContent() === text, `it says "${text}"`); }
      catch (error) { throw new Error(`${error.message}, and not "${await bubble.textContent()}"`); }
    },
    looks: (name) => until(async () => await face.getAttribute("aria-label") === `Babybear, ${name}`, name),
    /** Waits for the line about the voice to read `text`. */
    notice: (text) => until(async () => await bear.locator("#voice").textContent() === text, `the voice line reads "${text}"`),
    count: (what) => page.evaluate((what) => window[what], what),
    down: () => page.keyboard.down("Alt"), up: () => page.keyboard.up("Alt"),
  });
}
/** The page has asked whether Cogora hears, and got `status`. */
const offered = async (page, status) => {
  await until(() => page.offers.length, "it asks who hears");
  assert.deepEqual(page.offers, [status]);
  await page.waitForTimeout(50);
};

let failed = false;
async function check(name, body) {
  const began = performance.now();
  heard.said = (pieces, over) => over ? "Make it cozy." : "Make it cozy".slice(0, 4 * pieces);
  try {
    const note = await body();
    console.log(`ok   ${name} (${Math.round(performance.now() - began)} ms)${note ? `: ${note}` : ""}`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
}

await check("the sound is with Cogora while Option is held, and the text soon after", async () => {
  const page = await open();
  await offered(page, 204);
  await page.down(); await page.looks("listening");
  await page.says("Make it cozy"); // Before the key is let go.
  const { sound } = heard.talks.at(-1);
  await until(() => sound.length > 8, "sound comes");
  await page.evaluate(() => {
    addEventListener("keyup", () => { window.letGo = performance.now(); }, true);
    document.querySelector("coglet-babybear").addEventListener("cogent-asked", () => { window.took = performance.now() - window.letGo; });
  });
  await page.up();
  await until(() => asked.at(-1)?.includes("Make it cozy."), "the cogent is asked");
  const took = Math.round(await page.count("took"));
  await page.says("Done.");
  assert.equal(heard.talks.length, 1);
  assert.equal(heard.talks[0].key, "Bearer test-key");
  assert.equal(await page.count("recognized"), 0, "the browser recognizes nothing");
  // It is the microphone's sound, whole and at the right speed.
  const all = Buffer.concat(sound), samples = new Int16Array(all.buffer.slice(all.byteOffset, all.byteOffset + all.length));
  const middle = samples.subarray(samples.length >> 2);
  let ups = 0;
  for (let i = 1; i < middle.length; i++) ups += middle[i - 1] < 0 && middle[i] >= 0;
  const pitch = ups / (middle.length / 16_000);
  assert.ok(Math.abs(pitch - TONE) < 15, `${pitch} Hz`);
  await until(() => heard.talks[0].closed, "the connection ends");
  await page.close();
  return `the text was there ${took} ms after the key was let go`;
});
await check("a slip sends nothing, and another key ends a talk", async () => {
  const page = await open(), talks = heard.talks.length, questions = asked.length;
  await offered(page, 204);
  let sent = 0;
  page.on("request", (request) => { sent += request.url().includes("/hear/"); });
  await page.evaluate(() => { window.delays = [200, 200]; });
  await page.down(); await page.waitForTimeout(170); await page.up();
  await page.down(); await page.waitForTimeout(170); await page.keyboard.press("e"); await page.up();
  await page.waitForTimeout(600);
  assert.equal(await page.count("opened"), 2, "the microphone was on its way");
  assert.equal(await page.count("nodes"), 0, "and is not used");
  assert.equal(sent, 0, "nothing left the page");
  assert.equal(await page.bear.locator("#bubble").textContent(), "");
  await page.down(); await page.says("Make it cozy"); await page.keyboard.press("e");
  await page.says("I stopped listening, because the key e was pressed."); await page.up();
  await until(() => heard.talks.at(-1).closed, "the connection ends");
  assert.equal(heard.talks.length, talks + 1);
  assert.equal(asked.length, questions, "nothing was asked");
  await page.close();
});
const seconds = (talk) => talk.sound.reduce((sum, piece) => sum + piece.length, 0) / 32_000;
await check("a talk right after another one, or after a slip, is heard whole", async () => {
  heard.said = (pieces, over) => over ? "" : pieces ? "so far" : "";
  const page = await open();
  await offered(page, 204);
  for (const gap of [10, 20, 30, 40, 100]) {
    await page.down(); await page.says("so far"); await page.up();
    await page.waitForTimeout(gap);
    const before = heard.talks.length;
    await page.down(); await page.waitForTimeout(1900);
    assert.equal(heard.talks.length, before + 1, `${gap} ms later it listens again`);
    assert.ok(seconds(heard.talks.at(-1)) > 0.8, `${gap} ms later: ${seconds(heard.talks.at(-1))} s of sound`);
    await page.up(); await page.waitForTimeout(500);
  }
  for (const second of [50, 250, 450]) {
    await page.evaluate((second) => { window.delays = [700, second]; }, second);
    await page.down(); await page.waitForTimeout(170); await page.up();
    const before = heard.talks.length;
    await page.down(); await page.waitForTimeout(second + 1500);
    assert.equal(heard.talks.length, before + 1, "only the hold is heard");
    assert.ok(seconds(heard.talks.at(-1)) > 0.8, `opened after ${second} ms: ${seconds(heard.talks.at(-1))} s of sound`);
    await page.up(); await page.waitForTimeout(500);
  }
  assert.equal(await page.count("recognized"), 0);
  await page.close();
});
await check("a slip does not interrupt an answer, and a hold does", async () => {
  const page = await open();
  await offered(page, 204);
  await page.down(); await page.says("Make it cozy"); await page.up();
  await page.says("Done."); await page.looks("speaking");
  const before = await page.count("hushed");
  await page.down(); await page.waitForTimeout(170); await page.up(); await page.waitForTimeout(300);
  await page.looks("speaking"); await page.says("Done.");
  assert.equal(await page.count("hushed"), before);
  await page.down(); await page.looks("listening"); await page.waitForTimeout(300);
  assert.ok(await page.count("hushed") > before);
  await page.keyboard.press("e"); await page.up();
  await page.close();
});
const slip = async (page) => { await page.down(); await page.waitForTimeout(170); await page.up(); };
await check("a slip loses nothing that was said, and no answer", async () => {
  const page = await open(), questions = asked.length;
  await offered(page, 204);
  await page.route(/then=end/, async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 600));
    await route.continue();
  });
  thinks = 1000;
  try {
    // While the last text is on its way.
    await page.down(); await page.says("Make it cozy"); await page.up();
    await page.waitForTimeout(150); await slip(page);
    await until(() => asked.length === questions + 1, "the cogent is asked");
    // While the answer is. It comes when the key is down.
    await page.waitForTimeout(860); await page.down(); await page.waitForTimeout(170); await page.up();
    await page.says("Done."); await page.waitForTimeout(300); await page.says("Done.");
    await page.looks("speaking");
    // While the microphone button listens.
    await page.bear.locator("#bear").click();
    await page.bear.locator("#mic").click(); await page.says("Make it cozy"); await slip(page);
    await until(() => asked.length === questions + 2, "the cogent is asked again");
  } finally { thinks = 0; }
  await page.close();
});
await check("a slip does not start the browser's recognition either", async () => {
  const page = await open();
  await offered(page, 204);
  await page.evaluate(() => { window.broken = true; });
  await page.evaluate(async () => { // As long as a slip can be.
    const key = (type) => dispatchEvent(new KeyboardEvent(type, { key: "Alt" }));
    key("keydown");
    const since = performance.now();
    while (performance.now() - since < 235) await new Promise((resolve) => setTimeout(resolve, 2));
    key("keyup");
  });
  await page.waitForTimeout(400);
  assert.equal(await page.count("opened"), 1);
  assert.equal(await page.count("recognized"), 0);
  await page.close();
});
await check("the microphone button is there without the browser's recognition", async () => {
  const page = await open("early", () => { delete window.SpeechRecognition; delete window.webkitSpeechRecognition; });
  await offered(page, 204);
  await until(() => page.bear.locator("#mic").isVisible(), "the button shows");
  await page.close();
});
await check("the microphone button ends by itself after a pause", async () => {
  const page = await open(), questions = asked.length;
  await offered(page, 204);
  await page.bear.locator("#bear").click();
  await page.bear.locator("#mic").click(); await page.looks("listening");
  await page.says("Done.");
  assert.equal(asked.length, questions + 1);
  assert.match(asked.at(-1), /Make it cozy\./);
  await page.close();
});
await check("when the provider breaks off, what was said is sent again", async () => {
  heard.said = (pieces, over) => over ? "Make it cozy." : pieces ? "Make it" : "";
  for (const [atEnd, breaks] of [[false, 1], [false, 2], [true, 1], [true, 2]]) {
    const page = await open(), questions = asked.length, talks = heard.talks.length;
    await offered(page, 204);
    Object.assign(heard, { atEnd, breaks });
    await page.down(); await page.looks("listening"); await page.waitForTimeout(2500); await page.up();
    await page.says("Done.");
    const tries = heard.talks.slice(talks);
    assert.equal(tries.length, breaks + 1);
    assert.ok(seconds(tries.at(-1)) > 2, `the last one has all: ${seconds(tries.at(-1))} s`);
    assert.equal(asked.length, questions + 1, "the cogent is asked once");
    assert.match(asked.at(-1), /Make it cozy\./);
    assert.equal(await page.count("recognized"), 0);
    await page.close();
  }
});
/** Requests with sound, or the last ones, of which `lose` says which get lost on their way. */
const losing = (page, lose) => page.route(/\/hear\/.*part=/, (route) => {
  const about = new URL(route.request().url()).searchParams;
  return lose(Number(about.get("part")), about.get("then")) ? route.abort() : route.continue();
});
await check("a cancel while it is sent again ends it", async () => {
  heard.said = () => "Make it";
  const page = await open(), questions = asked.length;
  await offered(page, 204);
  let sent = 0;
  page.on("request", (request) => { sent += request.url().includes("/hear/"); });
  await losing(page, (part, then) => then === "end");
  await page.down(); await page.looks("listening"); await page.waitForTimeout(4000); await page.up();
  await page.waitForTimeout(250);
  await page.bear.evaluate((bear) => bear.shadowRoot.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
  await page.waitForTimeout(500);
  sent = 0;
  await page.waitForTimeout(2500);
  assert.equal(sent, 0);
  assert.equal(asked.length, questions);
  await page.close();
});
await check("a part that gets lost at the end is no gap, and lost tries do not add up", async () => {
  heard.said = (pieces, over) => over ? "Make it cozy." : "Make it";
  const page = await open();
  await offered(page, 204);
  let last, lost = 0;
  await losing(page, (part, then) => {
    if (then === "more" && lost < 2 && part > 12) return ++lost;
    return false;
  });
  for (let n = 0; n < 3; n++) {
    lost = 0;
    const questions = asked.length;
    await page.down(); await page.looks("listening"); await page.waitForTimeout(2500); await page.up();
    await until(() => asked.length === questions + 1, "the cogent is asked");
    assert.ok(seconds(heard.talks.at(-1)) > 2, `${seconds(heard.talks.at(-1))} s`);
  }
  await page.unroute(/\/hear\/.*part=/);
  // The last part before the end fails when the key is up already.
  await page.route(/then=more/, async (route) => {
    const mine = last = route;
    await new Promise((resolve) => setTimeout(resolve, 150));
    return mine === last && !lost++ ? route.abort() : route.continue().catch(() => {});
  });
  lost = 0;
  const talks = heard.talks.length;
  await page.down(); await page.looks("listening"); await page.waitForTimeout(1500); await page.up();
  await page.says("Done.");
  await until(() => heard.talks.length > talks + 1 || lost === 0, "it is sent again");
  await page.close();
});
await check("the microphone button does not take a break for a pause", async () => {
  const page = await open(), questions = asked.length;
  await offered(page, 204);
  heard.said = (pieces, over) => over ? "Make it cozy." : "Make it cozy now please".slice(0, pieces);
  let lost = 0;
  await losing(page, (part, then) => then === "more" && part > 8 && lost < 1 && ++lost);
  await page.route(/part=0&/, async (route) => { // The next try takes a while.
    if (lost) await new Promise((resolve) => setTimeout(resolve, 2000));
    await route.continue();
  });
  await page.bear.locator("#bear").click();
  await page.bear.locator("#mic").click();
  await until(() => lost, "a part gets lost");
  await page.waitForTimeout(1700);
  assert.equal(asked.length, questions, "it still listens");
  assert.equal(await page.bear.locator("#mic").getAttribute("aria-pressed"), "true");
  await until(() => asked.length === questions + 1, "the cogent is asked");
  await page.close();
});
await check("Cogora is asked again only while somebody uses the page", async () => {
  const page = await open();
  await offered(page, 204);
  const later = (minutes) => page.evaluate((minutes) => {
    const now = performance.now.bind(performance);
    performance.now = () => now() + minutes * 60_000;
  }, minutes);
  await page.mouse.move(5, 5); await later(9); await page.mouse.move(9, 9); await page.waitForTimeout(200);
  assert.equal(page.offers.length, 1, "it was asked just now");
  await later(2); await page.waitForTimeout(200);
  assert.equal(page.offers.length, 1, "nobody is there");
  await page.mouse.move(5, 5); await page.mouse.move(9, 9);
  await until(() => page.offers.length === 2, "it is asked again");
  await page.bear.evaluate((bear) => bear.setAttribute("on-device", ""));
  await later(11); await page.mouse.move(5, 5); await page.waitForTimeout(200);
  assert.equal(page.offers.length, 2, "nobody wants it");
  // One that gets lost changes nothing, and the next one comes soon.
  await page.bear.evaluate((bear) => bear.removeAttribute("on-device"));
  let lost = 0;
  await page.route("**/v1/runtimes/hear", (route) => lost++ ? route.continue() : route.abort());
  await page.mouse.move(9, 9);
  await until(() => lost === 1, "it is asked again");
  heard.said = () => "Make it cozy.";
  const talks = heard.talks.length;
  await page.down(); await page.says("Make it cozy."); await page.up(); await page.says("Done.");
  assert.equal(heard.talks.length, talks + 1);
  await later(3); await page.mouse.move(5, 5);
  await until(() => page.offers.length === 3, "it is asked soon");
  await page.close();
});
await check("without words it says so", async () => {
  heard.said = () => "";
  const page = await open(), questions = asked.length;
  await offered(page, 204);
  await page.down(); await page.looks("listening"); await page.waitForTimeout(300); await page.up();
  await page.says("I heard you, but could not make out any words.");
  assert.equal(asked.length, questions);
  await page.close();
});
await check("a microphone that does not work says so, and leaves nothing to the browser", async () => {
  const page = await open(), questions = asked.length, talks = heard.talks.length;
  await offered(page, 204);
  await page.evaluate(() => { window.broken = true; });
  await page.down(); await page.says("The microphone did not work. You can type to me."); await page.up();
  await page.notice("");
  assert.deepEqual([asked.length, heard.talks.length, await page.count("recognized")], [questions, talks, 0]);
  await page.close();
});
await check("with `on-device` nothing listens, and nothing goes to Cogora", async () => {
  const page = await open("on-device"), talks = heard.talks.length;
  await page.bear.locator("#bear").click();
  await page.notice(NO_HEARING);
  assert.ok(!await page.bear.locator("#mic").isVisible());
  await page.down(); await page.waitForTimeout(600); await page.up();
  assert.deepEqual([page.offers.length, heard.talks.length, await page.count("recognized"), await page.count("opened")], [0, talks, 0, 0]);
  await page.close();
});
await check("when Cogora does not answer, the page says that it cannot hear, until it can", async () => {
  const page = await open();
  await offered(page, 204);
  await page.route("**/v1/runtimes/hear/**", () => {});
  await page.down(); await page.looks("listening"); await page.waitForTimeout(300); await page.up();
  await page.says("I cannot reach the service that turns speech into text.");
  await page.bear.locator("#bear").click();
  await page.notice(NO_HEARING);
  assert.ok(!await page.bear.locator("#mic").isVisible());
  const questions = asked.length;
  await page.bear.locator("input").fill("Typed"); await page.bear.locator("input").press("Enter");
  await page.says("Done.");
  assert.equal(asked.length, questions + 1);
  await page.evaluate(() => { const now = performance.now.bind(performance); performance.now = () => now() + 121_000; });
  await page.mouse.move(5, 5); await page.mouse.move(9, 9);
  await page.notice("");
  assert.ok(await page.bear.locator("#mic").isVisible());
  assert.equal(await page.count("recognized"), 0);
  await page.close();
});
await check("when the provider refuses, one talk is lost and the page says that it cannot hear", async () => {
  heard.refuse = 403;
  heard.drop(); // Those that the adapter keeps ready.
  const page = await open();
  await offered(page, 204);
  await page.down(); await page.says("I lost what you said. Please type it."); await page.up();
  await page.bear.locator("#bear").click();
  await page.notice(NO_HEARING);
  assert.equal(await page.count("recognized"), 0);
  await page.close();
  const next = await open();
  await offered(next, 404);
  await next.close();
});

await browser.close();
await cogora.close();
heard.close();
model.close();
mouth.close();
rmSync(dir, { recursive: true, force: true });
process.exit(failed ? 1 : 0);
