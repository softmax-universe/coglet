// End to end in Chromium, against a real cogorad:
//
//   node dev/test.mjs COGORAD COGORA_ADAPTER [native_parity]
//
// Run build.sh first. Given the native_parity binary, it also replays one script
// on native WAMR.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { serve, USER } from "./server.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const [cogorad, adapter, parity] = process.argv.slice(2);
/** Stands in for the model. `answer` gets each request, and may take its time. */
const model = { asked: [], answer: () => "Hello!" };
const provider = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  assert.equal(request.headers.authorization, "Bearer test-key");
  model.asked.push(JSON.parse(body));
  const content = await model.answer(model.asked.at(-1).messages.at(-1).content);
  if (content === null) return response.writeHead(401).end("{}");
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content } }] }));
}).listen(0, "127.0.0.1");
await once(provider, "listening");
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({
  cogorad, chat: { adapter, key: `${keys}/key`, url: `http://127.0.0.1:${provider.address().port}` },
});
const browser = await chromium.launch({ args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"] });
const DEMO = `/user/${USER}/demo`;
const HOSTILE = { subscriptions: ["page.click"], required_capabilities: ["page.click", "page.render"] };

async function until(test, what) {
  for (let i = 0; i < 400; i++) {
    const value = await test();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`timed out: ${what}`);
}
const runtimes = async () => (await cogora.call("GET", "/v1/runtimes")).body.runtimes;

/** What a page has whose Softmax extension says that the app is running, so that no
 *  Babybear starts unless a check calls `softmaxApp(false)`. */
function extension() {
  const ports = [], ends = [];
  let running = true, gone = false;
  // Headless Chromium has neither a voice nor on-device recognition.
  window.spoken = [];
  Object.defineProperty(window, "speechSynthesis", { value: {
    speak(utterance) { window.spoken.push(utterance); utterance.onstart(); },
    cancel() { window.spoken.splice(0).forEach((u) => u.onend()); },
  } });
  window.SpeechRecognition = class {
    static async available({ processLocally }) { return processLocally ? "available" : "unavailable"; }
    start() { window.heard = this; setTimeout(() => this.onaudiostart()); }
    stop() { if (!window.stuck) this.onend(); }
    abort() { this.onend(); }
  };
  window.softmaxApp = (now) => { running = now; for (const tell of ports) tell({ running }); };
  /** Chrome ends the extension's worker, which starts again if the extension is still there. */
  window.endWorker = (forGood) => {
    gone = forGood;
    ports.length = 0;
    for (const end of ends.splice(0)) end();
  };
  (window.chrome ??= {}).runtime = {
    connect: () => ({
      onMessage: { addListener(tell) { if (!gone) { ports.push(tell); setTimeout(() => tell({ running })); } } },
      onDisconnect: { addListener(end) { if (gone) setTimeout(end); else ends.push(end); } },
    }),
  };
}
async function newPage(from = browser) {
  const page = await from.newPage();
  await page.addInitScript(extension);
  return page;
}
/** A page with the include, once Cogora lists its runtime. */
async function open(prepare = () => {}, from = browser) {
  const known = new Set((await runtimes()).map((r) => r.runtime_id));
  const page = await newPage(from);
  await prepare(page);
  page.on("pageerror", (e) => console.error("page error:", e.message));
  page.on("console", (m) => m.type() === "error" && console.error("console:", m.text()));
  page.events = [];
  await page.exposeFunction("seen", (event) => { page.events.push(event); });
  await page.goto(`${cogora.url}/runtime/`);
  await page.evaluate(() => import("/runtime/js/coglet-runtime.js").then((m) => m.watch(window.seen)));
  const { runtime_id, path } = await until(async () => (await runtimes()).find((r) => !known.has(r.runtime_id)), "register");
  Object.assign(page, { runtime: runtime_id, path });
  return page;
}
async function launch(page, source, name) {
  const { status, body } = await cogora.call("POST", `/v1/runtimes/${page.runtime}/coglets`, {
    source, name, route_targets: [`/user/${USER}`],
  });
  assert.equal(status, 201, JSON.stringify(body));
  return body;
}
const on = async (page) => (await runtimes()).find((r) => r.runtime_id === page.runtime)?.coglets;
const click = (page) => page.locator("[data-coglet-click=add]").click();
const shows = (page, output, text) => until(async () =>
  (await page.locator(`[data-coglet-output=${output}]`).textContent()).startsWith(text), `"${text}"`);
async function say(page, to, line) {
  await page.locator("[data-coglet-submit] input").fill(`${to} ${line}`);
  await page.locator("[data-coglet-submit] button").click();
}
const seen = (page, event, coglet) =>
  until(() => page.events.find((e) => e.event === event && (!coglet || e.coglet === coglet)), event);

let failed = false;
async function check(name, body) {
  const began = performance.now();
  try {
    const note = await body();
    console.log(`ok   ${name} (${Math.round(performance.now() - began)} ms)${note ? `: ${note}` : ""}`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
}

let a, b;
await check("a page with the include registers as a runtime of its user", async () => {
  a = await open();
  const [runtime] = await runtimes();
  assert.ok(runtime.path.startsWith(`/user/${USER}/runtimes/`));
  const late = await a.evaluate(() => import("/runtime/js/coglet-runtime.js")
    .then((m) => new Promise((resolve) => { m.watch(resolve); })));
  assert.equal(late.path, runtime.path, "who watches later is told as well");
  assert.equal(runtime.compute_mode, "browser-block-fuel-v1");
  assert.match(await a.locator("#where").textContent(), new RegExp(runtime.path));
  return runtime.path;
});
await check("Cogora launches a stored coglet in the tab and page events reach it", async () => {
  const { path, coglet_id } = await launch(a, `${DEMO}/page-counter`);
  assert.equal(path, `${a.path}/page-counter`);
  for (let i = 1; i <= 3; i++) { await click(a); await shows(a, "count", `${i} clicks`); }
  // Three clicks, and the outcome of each drawing.
  await until(async () => (await on(a))[0].steps === 6, "Cogora counts the steps");
  const times = a.events.filter((e) => e.event === "step" && e.coglet === coglet_id).map((e) => e.step.usage.wall_time_us);
  return `step wall times ${times.map((t) => Math.round(t / 1000)).join(", ")} ms`;
});
await check("the page's own launch button works", async () => {
  await a.locator("#launch input[name=source]").fill(`${DEMO}/page-chat`);
  await a.locator("#launch button").click();
  await until(async () => (await on(a)).length === 2, "second coglet");
});
await check("coglets in two tabs exchange messages through Cogora", async () => {
  b = await open();
  await launch(b, `${DEMO}/page-chat`);
  await say(a, `${b.path}/page-chat`, "hello from a");
  await shows(b, "chat", `${a.path}/page-chat: hello from a`);
  await say(b, `${a.path}/page-chat`, "hello from b");
  await shows(a, "chat", `${b.path}/page-chat: hello from b`);
});
await check("a coglet in a tab talks to one that Cogora runs", async () => {
  await say(a, `${DEMO}/echo`, "anyone there?");
  await shows(a, "chat", `${DEMO}/echo: echo: anyone there?`);
});
await check("one stored coglet runs in both tabs with separate state", async () => {
  await launch(b, `${DEMO}/page-counter`);
  await click(b); await shows(b, "count", "1 clicks");
  await click(a); await shows(a, "count", "4 clicks");
});
await check("closing a tab ends its runtime, and senders hear of it", async () => {
  const gone = `${b.path}/page-chat`;
  await b.close();
  await until(async () => (await runtimes()).length === 1, "b is gone");
  await say(a, gone, "still there?");
  await shows(a, "chat", "not delivered");
  return a.locator("[data-coglet-output=chat]").textContent();
});
await check("Cogora stops a coglet in the tab", async () => {
  const { status } = await cogora.call("DELETE", `/v1/runtimes/${a.runtime}/coglets/page-chat`);
  assert.equal(status, 204);
  assert.deepEqual((await on(a)).map((c) => c.path), [`${a.path}/page-counter`]);
});
await check("Babybear runs and shows only while the Softmax app does not run", async () => {
  const bear = a.locator("coglet-babybear"), face = bear.locator("#bear");
  const names = async () => (await on(a)).map((c) => c.path.split("/").at(-1));
  const app = (running) => a.evaluate((running) => window.softmaxApp(running), running);
  const looks = (name) => until(async () => await face.getAttribute("aria-label") === `Babybear, ${name}`, name);
  const others = await names();
  assert.equal(await bear.isVisible(), false);
  await app(false);
  await until(() => bear.isVisible(), "shown when the app closes");
  assert.deepEqual((await names()).sort(), ["babybear", ...others].sort());
  await looks("idle");
  const picture = () => face.locator("canvas").evaluate((canvas) => canvas.toDataURL());
  const before = await picture();
  await until(async () => await picture() !== before, "it moves");
  const count = await a.locator("[data-coglet-output=count]").textContent();
  await face.click(); await looks("poke"); await looks("idle");
  assert.equal(await a.locator("[data-coglet-output=count]").textContent(), count, "only Babybear was clicked");
  await app(true);
  await until(async () => !(await bear.isVisible()), "hidden when the app starts");
  await until(async () => (await names()).length === others.length, "its coglet stopped");
  await app(null);
  await until(() => bear.isVisible(), "shown when nobody can tell");
  await app(true);
  await until(async () => (await names()).length === others.length, "stopped again");
});
await check("Babybear stays away while the extension starts again, and comes back without it", async () => {
  const page = await open(), bear = page.locator("coglet-babybear");
  await page.evaluate(() => {
    const bear = document.querySelector("coglet-babybear");
    window.shows = 0;
    new MutationObserver(() => { window.shows += !bear.hidden; }).observe(bear, { attributes: true, attributeFilter: ["hidden"] });
    window.endWorker(false);
  });
  await page.waitForTimeout(2500);
  assert.equal(await page.evaluate(() => window.shows), 0, "no flash");
  await page.evaluate(() => window.endWorker(true));
  await until(() => bear.isVisible(), "shown without the extension");
  await page.close();
  await until(async () => (await runtimes()).length === 1, "the page is gone");
});
await check("another coglet changes Babybear's expression through Cogora", async () => {
  const page = await open();
  await page.evaluate(() => window.softmaxApp(false));
  await until(async () => (await on(page)).length === 1, "Babybear runs");
  await launch(page, `${DEMO}/page-chat`);
  await say(page, `${page.path}/babybear`, "no-such-face");
  await say(page, `${page.path}/babybear`, "happy");
  await until(async () => await page.getByRole("button", { name: "Babybear, happy" }).isVisible(), "happy");
  await page.close();
  await until(async () => (await runtimes()).length === 1, "the page is gone");
});
await check("Babybear holds a conversation, typed and spoken", async () => {
  const page = await open();
  await page.evaluate(() => window.softmaxApp(false));
  const bear = page.locator("coglet-babybear"), face = bear.locator("#bear"), field = bear.locator("input");
  const looks = (name) => until(async () => await face.getAttribute("aria-label") === `Babybear, ${name}`, name);
  const says = (text) => until(async () => await bear.locator("#bubble").textContent() === text, text);
  const ask = async (text) => { await field.fill(text); await field.press("Enter"); };
  await until(() => bear.isVisible(), "Babybear shows");
  await face.click(); await looks("idle");

  let release;
  model.answer = () => new Promise((resolve) => { release = () => resolve("Hi, I am Babybear."); });
  await ask("Hello, my name is Kim");
  await looks("thinking");
  await until(() => release, "the model is asked"); release();
  await says("Hi, I am Babybear."); await looks("speaking");
  const [first] = model.asked;
  assert.equal(first.model, "openai/gpt-5.4");
  assert.match(first.messages[0].content, /^You are Babybear, a warm.*wall-clock time: \w+day, .*The user typed this turn/);
  assert.deepEqual(first.messages.slice(1), [{ role: "user", content: "Hello, my name is Kim" }]);
  await field.press("Escape"); await looks("idle");

  // By voice. It remembers what was said, and speaking to it interrupts it.
  model.answer = () => "You are Kim.";
  const mic = bear.locator("#mic");
  // The first time the browser asks for the microphone. Nobody can hold a key meanwhile.
  await page.keyboard.down("Alt"); await says("I can hear you now. Hold Option again and talk.");
  await page.keyboard.up("Alt"); await looks("idle");
  await mic.click(); await looks("listening");
  await until(() => page.evaluate(() => window.heard?.processLocally), "it listens on this computer");
  await page.evaluate(() => window.heard.onresult({ results: [[{ transcript: "Who am I?" }]] }));
  await mic.click();
  await says("You are Kim."); await looks("speaking");
  const second = model.asked.at(-1).messages;
  assert.match(second[0].content, /The user spoke aloud/);
  assert.deepEqual(second.slice(1).map((m) => m.content), ["Hello, my name is Kim", "Hi, I am Babybear.", "Who am I?"]);

  // Option leaves alone what the button started.
  const alone = model.asked.length;
  await mic.click(); await looks("listening");
  await page.evaluate(() => window.heard.onresult({ results: [[{ transcript: "half a" }]] }));
  await page.keyboard.press("Alt"); await page.keyboard.press("Alt+e");
  assert.equal(await face.getAttribute("aria-label"), "Babybear, listening");
  assert.equal(model.asked.length, alone);
  await field.press("Escape"); await looks("idle");

  // Escape drops what was half said.
  const before = model.asked.length;
  await mic.click(); await looks("listening");
  await page.evaluate(() => window.heard.onresult({ results: [[{ transcript: "never mind" }]] }));
  await field.press("Escape"); await looks("idle");
  assert.equal(await mic.getAttribute("aria-pressed"), "false");

  // Holding Option talks, anywhere on the page. With another key or for a moment it does not.
  const heard = (text) => page.evaluate((text) => window.heard.onresult({ results: [[{ transcript: text }]] }), text);
  const { down, up } = page.keyboard, option = [down, up].map((press) => () => press.call(page.keyboard, "Alt"));
  model.answer = () => "Still Kim.";
  await page.locator("#log").click();
  await option[0](); await looks("listening");
  await until(() => page.evaluate(() => window.heard.continuous), "it listens until the key is let go");
  await heard("And now?");
  await new Promise((resolve) => setTimeout(resolve, 300));
  await option[1]();
  await says("Still Kim."); await looks("speaking");
  assert.match(model.asked.at(-1).messages[0].content, /The user spoke aloud/);
  const held = model.asked.length;

  // It shows the words as they come, and says what went wrong.
  const event = (name, value) => page.evaluate(([name, value]) => window.heard[name](value), [name, value]);
  const press = async () => { await option[0](); await looks("listening"); };
  await press(); await heard("so f"); await says("so f"); await page.keyboard.press("a");
  await says("I stopped listening, because the key a was pressed."); await looks("idle"); await option[1]();
  await press(); await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await says("I stopped listening, because something else took the keyboard."); await option[1]();
  await press(); await option[1](); await says("I heard no sound. Is the right microphone chosen, and is it on?");
  await page.evaluate(() => { window.stuck = true; }); await press();
  assert.equal(await page.evaluate(() => window.heard.processLocally), true, "one slip does not send the sound away");
  await option[1]();
  await says("The speech recognition on this computer does not answer."); await looks("idle");
  await page.evaluate(() => { window.stuck = false; });
  await press(); await event("onerror", { error: "odd" }); await option[1](); await says("The browser stopped listening (odd).");
  await press(); await event("onspeechstart"); await option[1]();
  await says("I heard you, but could not make out any words.");
  await press(); await event("onerror", { error: "language-not-supported" }); await option[1]();
  await says("This browser does not understand speech in the language en-US.");
  await press(); assert.equal(await page.evaluate(() => window.heard.processLocally), undefined, "next by the browser's service");
  await event("onerror", { error: "network" }); await option[1]();
  await says("I cannot reach the service that turns speech into text."); await looks("idle");
  assert.equal(model.asked.length, held, "nothing was asked");
  await page.evaluate(() => { window.heard = undefined; });
  await option[0](); await new Promise((resolve) => setTimeout(resolve, 50)); await option[1]();
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(await page.evaluate(() => window.heard), undefined, "a slip does not reach the microphone");
  await option[0](); await looks("listening"); await heard("a shortcut");
  await page.keyboard.press("a"); await looks("idle");
  await new Promise((resolve) => setTimeout(resolve, 300));
  await option[1]();

  // Without recognition on the computer the browser's own is used, unless the page forbids it.
  await page.evaluate(() => { window.SpeechRecognition.available = async () => "unavailable"; });
  await option[0](); await looks("listening");
  await until(() => page.evaluate(() => !window.heard.processLocally), "the browser may send the sound away");
  await page.keyboard.press("a"); await looks("idle"); await option[1]();
  await bear.evaluate((element) => element.setAttribute("on-device", ""));
  await page.evaluate(() => { window.heard = undefined; });
  await option[0]();
  await new Promise((resolve) => setTimeout(resolve, 500));
  await option[1]();
  assert.equal(await page.evaluate(() => window.heard), undefined, "the sound stays on this computer");
  assert.equal(model.asked.length, held, "nothing else was asked");

  // An answer that comes after the next question is not shown.
  const late = {};
  model.answer = (text) => new Promise((resolve) => { late[text] = resolve; });
  await ask("one"); await until(() => late.one, "one is asked");
  await ask("two"); await until(() => late.two, "two is asked");
  assert.equal(model.asked.length, before + 3, "what was dropped was not asked");
  late.one("first"); late.two("second");
  await says("second");
  assert.equal(await page.evaluate(() => window.spoken.map((u) => u.text).join()), "second");

  await bear.getByRole("button", { name: "Answers aloud" }).click(); await looks("idle");
  model.answer = () => null;
  await ask("three"); await says("My model did not accept the key that the chat adapter has."); await looks("idle");
  assert.equal(await page.evaluate(() => window.spoken.length), 0, "it was told to be silent");
  await page.close();
  await until(async () => (await runtimes()).length === 1, "the page is gone");
});
await check("Babybear on the test page talks to a cogent, which remembers across tabs", async () => {
  const visit = async (cogent) => {
    const page = await newPage();
    await page.goto(`${cogora.url}/runtime/try.html?cogent=${cogent}`);
    await page.evaluate(() => window.softmaxApp(false));
    const bear = page.locator("coglet-babybear");
    await until(() => bear.isVisible(), "it shows");
    await bear.locator("#bear").click();
    return Object.assign(page, {
      ask: async (text) => { await bear.locator("input").fill(text); await bear.locator("input").press("Enter"); },
      says: (text) => until(async () => await bear.locator("#bubble").textContent() === text, text),
    });
  };
  const first = await visit("demo/cogent");
  model.answer = () => "Hello Kim.";
  await first.ask("I am Kim"); await first.says("Hello Kim.");
  assert.match(model.asked.at(-1).messages[0].content, /^You are Babybear, the cogent .*The user typed this turn/);
  await first.close();
  const [second, third] = [await visit("demo/cogent"), await visit("demo/cogent")];
  model.answer = (text) => `You said: ${text}`;
  await second.ask("Who am I?"); await second.says("You said: Who am I?");
  assert.deepEqual(model.asked.at(-1).messages.slice(1).map((m) => m.content), ["I am Kim", "Hello Kim.", "Who am I?"]);
  // Each hears its own answer, however long the other's takes.
  let release;
  model.answer = (text) => text === "slow" ? new Promise((resolve) => { release = () => resolve("late"); }) : "quick";
  await second.ask("slow"); await until(() => release, "the first question is asked");
  await third.ask("fast"); await third.says("quick");
  release(); await second.says("late"); await third.says("quick");
  model.answer = () => null;
  await third.ask("and now?"); await third.says("My model did not accept the key that the chat adapter has.");
  for (const page of [second, third]) await page.close();
  const lost = await visit("demo/nobody");
  await lost.ask("Anyone?"); await lost.says("I cannot reach your cogent. It may be stopped.");
  await lost.close();
  await until(async () => (await runtimes()).length === 1, "the pages are gone");
});
await check("the extension's window goes before the tabs, and the app before both", async () => {
  const context = await browser.newContext(); // The two share what one browser shares.
  const page = await open(undefined, context), other = await newPage(context);
  const app = (running) => Promise.all([page, other].map((p) => p.evaluate((now) => window.softmaxApp(now), running)));
  const shown = async () => [await page.locator("coglet-babybear").isVisible(), await other.locator("coglet-babybear").isVisible()].join();
  const become = (what) => until(async () => await shown() === what, what);
  await page.evaluate(() => window.softmaxApp(false));
  await until(() => page.locator("coglet-babybear").isVisible(), "the tab shows it");
  await other.goto(`${cogora.url}/runtime/babybear.html`);
  await app(false); await become("false,true");
  await until(async () => (await runtimes()).filter((r) => r.coglets.some((c) => c.path.endsWith("/babybear"))).length === 1, "one coglet runs");
  await app(true); await become("false,false");
  await app(false); await become("false,true");
  await other.close();
  await until(() => page.locator("coglet-babybear").isVisible(), "the tab shows it again");
  await context.close();
  await until(async () => (await runtimes()).length === 1, "the pages are gone");
});
for (const guest of ["spin", "fill"]) {
  await check(`a coglet that never returns (${guest}) runs out of fuel, others keep running`, async () => {
    // spin costs little fuel per second, so it needs more time than others get.
    const source = await cogora.store(guest, `${guest}.wasm`, HOSTILE, { wall_time_us: 5_000_000 });
    const { coglet_id } = await launch(a, source);
    await click(a);
    const { error } = await seen(a, "fault", coglet_id);
    const before = Number.parseInt(await a.locator("[data-coglet-output=count]").textContent());
    await click(a); await shows(a, "count", `${before + 1} clicks`);
    return error;
  });
}
await check("a step that overruns its wall time ends the runtime, and the tab registers a new one", async () => {
  const source = await cogora.store("slow", "spin.wasm", HOSTILE, { compute: 2 ** 31 - 1, wall_time_us: 200_000 });
  await launch(a, source);
  const old = a.runtime;
  await click(a);
  await seen(a, "terminated");
  assert.equal(await a.evaluate(() => 1 + 1), 2);
  const fresh = await until(async () => (await runtimes()).find((r) => r.runtime_id !== old), "new runtime");
  await until(async () => (await runtimes()).length === 1, "the old runtime is gone");
  Object.assign(a, { runtime: fresh.runtime_id, path: fresh.path });
  assert.deepEqual(fresh.coglets, []);
  await launch(a, `${DEMO}/page-counter`);
  await click(a); await shows(a, "count", "1 clicks");
});
await check("a broken core ends the runtime, and the tab registers a new one", async () => {
  // A host function that fails unwinds the core and leaves it unusable.
  const page = await open((page) => page.route("**/js/engine.js", async (route) => {
    const response = await route.fetch();
    const guard = 'if (this.#guest) throw';
    const body = (await response.text()).replace(guard, `if (step === 2n) throw new Error("test"); ${guard}`);
    assert.match(body, /step === 2n/);
    await route.fulfill({ response, body });
  }));
  await launch(page, `${DEMO}/page-counter`);
  for (let i = 0; i < 2; i++) await click(page);
  await seen(page, "terminated");
  await until(async () => (await runtimes()).every((r) => r.runtime_id !== page.runtime), "the old runtime is gone");
  await until(async () => (await runtimes()).length === 2, "new runtime");
  await page.close();
  await until(async () => (await runtimes()).length === 1, "the page is gone");
});
if (parity) await check("steps match the native WAMR interpreter", async () => {
  // Keep the launch that Cogora sends, for the native run.
  const page = await newPage();
  const launches = [];
  page.on("websocket", (ws) => ws.on("framereceived", ({ payload }) => {
    const frame = JSON.parse(payload);
    if (frame.op === "launch") launches.push(frame);
  }));
  const known = new Set((await runtimes()).map((r) => r.runtime_id));
  await page.goto(`${cogora.url}/runtime/`);
  page.runtime = (await until(async () => (await runtimes()).find((r) => !known.has(r.runtime_id)), "register")).runtime_id;
  const { coglet_id } = await launch(page, `${DEMO}/page-counter`);
  await until(() => launches.length === 1, "the launch frame");
  // Fixed times and ids, so both engines get byte-identical input.
  const { script, steps } = await page.evaluate(async (id) => {
    const { inspect } = await import("/runtime/js/coglet-runtime.js");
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
  }, coglet_id);
  await page.close();
  const dir = mkdtempSync(`${tmpdir()}/coglet-parity-`);
  try {
    writeFileSync(`${dir}/launch.json`, JSON.stringify(launches[0].launch));
    writeFileSync(`${dir}/script.json`, JSON.stringify(script));
    const native = execFileSync(parity, [`${dir}/launch.json`, `${dir}/script.json`])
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
await check("a tab reconnects when Cogora comes back", async () => {
  const old = a.runtime;
  await cogora.stop();
  await until(async () => (await a.locator("#where").textContent()).startsWith("Not connected"), "the page says so");
  await cogora.start();
  const [fresh] = await until(async () => { const r = await runtimes(); return r.length && r; }, "register again");
  assert.notEqual(fresh.runtime_id, old);
  assert.deepEqual(fresh.coglets, []);
});
await browser.close();
await cogora.close();
provider.close();
rmSync(keys, { recursive: true });
process.exit(failed ? 1 : 0);
