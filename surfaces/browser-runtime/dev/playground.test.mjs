// The playground, where a visitor plays with a Cogent and adopts it, in a browser against a
// real cogorad:
//
//   [BROWSER=chromium|firefox|webkit] node dev/playground.test.mjs COGORAD COGORA_ADAPTER [SCREENSHOTS]
//
// WebKit is what Safari is made of. Run build.sh first. A stand-in for the model answers from a list, and one for
// softmax.com signs people in.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { serve } from "./server.mjs";

const playwright = createRequire(import.meta.url)("playwright");
const kind = process.env.BROWSER ?? "chromium";
const [cogorad, adapter, pictures] = process.argv.slice(2);

async function site(handler) {
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const part of request) body += part;
    handler(new URL(request.url, "http://site"), body && JSON.parse(body), response, request);
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  return { port: server.address().port, close: () => { server.closeAllConnections(); server.close(); } };
}
const asked = [];
let answer = "Hello!", takes = 0;
const model = await site(async (url, { messages }, response) => {
  asked.push(messages);
  const content = answer;
  await new Promise((resolve) => setTimeout(resolve, takes));
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content } }] }));
});
let account = "ann";
const softmax = await site((url, body, response, request) => {
  if (url.pathname === "/adopt") {
    const back = new URL(url.searchParams.get("callback"));
    back.searchParams.set("code", account);
    return response.writeHead(200, { "content-type": "text/html" }).end(`<button onclick="location = '${back}'">Create account</button>`);
  }
  if (url.pathname === "/around") return response.writeHead(200, { "content-type": "text/html" }).end(`<iframe src="${url.search.slice(1)}"></iframe>`);
  if (url.pathname.endsWith("/exchange")) return response.end(JSON.stringify({ token: `usr_${body.code}`, expires_at: "" }));
  if (url.pathname.endsWith("/whoami")) return response.end(JSON.stringify({ subject_id: request.headers.authorization.slice(11) }));
  response.writeHead(404).end();
});
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({
  cogorad, tls: kind === "webkit", accounts: `http://localhost:${softmax.port}`,
  chat: { adapter, key: `${keys}/key`, url: `http://127.0.0.1:${model.port}` },
});

let failed = false;
async function check(name, body) {
  const began = performance.now();
  try {
    await body();
    console.log(`ok   ${name} (${Math.round(performance.now() - began)} ms)`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
}
async function until(test, what, seconds = 8) {
  for (let i = 0; i < 40 * seconds; i++) {
    const value = await test();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`timed out: ${what}`);
}

const browser = await playwright[kind].launch();
/** A browser of its own, where `runs` is what the extension says about the app. */
async function person(options = {}, runs = false) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce", ignoreHTTPSErrors: true, ...options });
  await context.addInitScript((runs) => {
    const connect = () => ({ postMessage: (message) => (window.told ??= []).push(message), onDisconnect: { addListener() {} }, onMessage: { addListener(tell) {
      (window.apps ??= []).push(tell);
      window.tellApp = (running, more) => { for (const each of window.apps) each({ running, ...more }); };
      setTimeout(() => tell({ running: window.appRuns ?? runs }));
    } } });
    Object.defineProperty(window.chrome ??= {}, "runtime", { value: { connect } });
    window.heard = 0;
    window.webkitSpeechRecognition = window.SpeechRecognition = class extends EventTarget {
      static available = async () => "available";
      start() { window.heard += 1; } stop() {} abort() {}
    };
    Object.defineProperty(navigator.permissions, "query", { value: async () => ({ state: "granted" }) });
  }, runs);
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  page.on("pageerror", (e) => {
    // WebKit also tells of what is cut off when the page is left: a request, although the page
    // catches that, and the scripts of the runtime's Worker. It does not say which page that was.
    if (kind === "webkit" && / due to access control checks|^Importing a module script failed/.test(e.message + e.stack)) return void console.log(`     cut off: ${e.message || e.stack.split("\n")[0]}`);
    failed = true;
    console.error("page error:", e.name, e.message, e.stack);
  });
  await page.goto(`${cogora.publicUrl}/`);
  await page.locator("body.ready").waitFor();
  await page.locator("body[data-bear]").waitFor();
  const bubble = page.locator("coglet-babybear #bubble"), field = page.locator("coglet-babybear input");
  return {
    context, page, bubble, field, thing: (id) => page.locator(`[data-thing=${id}]`),
    at: (id) => page.locator(`[data-thing=${id}]`).evaluate((e) => [e.style.left, e.style.top].map(parseFloat)),
    reads: (text) => until(async () => (await bubble.textContent()).includes(text), `the bubble says "${text}"`),
    picture: async (name) => pictures && page.screenshot({ path: `${pictures}/${name}.png` }),
    /** The model answers `reply`, and the bubble then says `shown`. */
    async say(text, reply, shown = reply.split("\n")[0]) {
      answer = reply;
      const before = asked.length;
      await field.fill(text);
      await field.press("Enter");
      await until(() => asked.length > before, "the model is asked");
      await this.reads(shown);
    },
  };
}
/** What the bubble says in place of an answer whose actions the page did not all do. */
const MISSED = "I could not complete every step.";
const ann = await person();
const last = () => asked.at(-1).at(-1).content;

await check("somebody new can play without anything being made", async () => {
  await ann.reads("Oh, a visitor!");
  await ann.picture("1-stranger");
  const ball = await ann.thing("ball").boundingBox();
  await ann.page.mouse.move(ball.x + 20, ball.y + 20);
  await ann.page.mouse.down();
  await ann.page.mouse.move(ball.x + 300, ball.y + 20, { steps: 4 });
  await ann.page.mouse.up();
  assert.ok((await ann.at("ball"))[0] > 45);
  await ann.reads("Good throw!");
  await ann.page.locator("#weather [value=rain]").click();
  await ann.reads("cardboard");
  assert.deepEqual(await ann.context.cookies(), []);
  assert.equal(asked.length, 0);
});
await check("the first words get them a Cogent, which knows the page and what happened", async () => {
  await ann.say("Make it cozy.", "Cozy it is.\n> sky 21.5\n> lamp on\n> weather snow\n> feel love");
  assert.match(asked[0][0].content, /Nobody has adopted you yet/);
  assert.match(last(), /the person made it rain/i);
  assert.match(last(), /ball: a red ball.*, at 5\d/);
  assert.match(last(), /What the person says:\]\nMake it cozy\.$/);
  await until(async () => await ann.page.locator("#switch").ariaSnapshot().then((s) => s.includes("[checked]")), "the lamp is on");
  assert.equal(await ann.page.locator("#clock").textContent(), "21:30");
  assert.equal(await ann.page.locator("#world").getAttribute("data-weather"), "snow");
  assert.ok(!(await ann.bubble.textContent()).includes(">"), "the actions are not shown");
});
await check("it moves things, wears them, and leaves out what the page does not offer", async () => {
  await ann.say("Go wild.", ["Wild!", "> move boat 40 20", "> move moon 1 1", "> move star 500 -9", "> wear crown", "> open https://example.com",
    "> move ball x 3", "> weather __proto__", "> read constructor", "> name Boss<b>", "> look homes", "> go den", "> size snail big", "> size honey huge", "> feel warm", "> hop snail"].join("\n"), MISSED);
  await until(async () => await ann.page.locator("#hat [data-thing=crown]").count(), "the crown is on its head");
  assert.deepEqual(await ann.at("boat"), [40, 20]);
  assert.deepEqual(await ann.at("star"), [98, 6]);
  const grown = (id) => ann.thing(id).evaluate((e) => e.style.getPropertyValue("--grown"));
  await until(async () => await grown("snail") === "1.7", "the snail is big");
  assert.equal(await grown("honey"), "1");
  assert.equal(await ann.page.locator("#name").inputValue(), "");
  assert.equal(await ann.page.locator("#world").getAttribute("data-place"), "field");
  assert.equal(ann.context.pages().length, 1);
  await ann.picture("2-wild");
});
await check("on the player means contact with the record, including after reload", async () => {
  await ann.say("Put the star on the record player.", "On the record.\n> place star on player");
  const contact = () => ann.page.evaluate(() => {
    const svg = document.querySelector('[data-thing=star] svg');
    const record = document.querySelector('#player ellipse[cx="92"]');
    const a = new DOMPoint(50, 93.1).matrixTransform(svg.getScreenCTM());
    const b = new DOMPoint(92, 108).matrixTransform(record.getScreenCTM());
    return Math.hypot(a.x - b.x, a.y - b.y);
  });
  await until(async () => await contact() < 2, "the star rests on the drawn record");
  await ann.picture("2-record-contact");
  await ann.page.reload();
  await ann.page.locator("body.ready").waitFor();
  assert.ok(await contact() < 2);
});
await check("it knows what they point at, also while they speak", async () => {
  const { page } = ann, over = async (id) => {
    const box = await ann.thing(id).boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.waitForTimeout(400);
  };
  await over("cup");
  await over("mushroom");
  await page.locator("coglet-babybear input").click();
  await ann.say("What is this?", "A mushroom.");
  assert.match(last(), /- snail: Gerald, a very slow snail, at \d+ \d+, big\n/);
  assert.match(last(), /What you say is in the language of the person/);
  assert.match(last(), /pointer is on mushroom \(a mushroom with a spotted cap\) \(\d+ s ago\)\. Before that it was on .*cup/);
  await over("cup");
  await page.keyboard.down("Alt");
  await page.waitForTimeout(350);
  await over("honey");
  await page.keyboard.up("Alt");
  await over("snail");
  const spoken = await page.evaluate(() => document.querySelector("coglet-babybear").page(false, true));
  assert.match(spoken, /While the person spoke, their pointer was on cup \([^)]*\), then on honey \([^)]*\)\./);
  const honey = await ann.thing("honey").boundingBox();
  await page.mouse.move(honey.x + 20, honey.y + 40);
  await page.mouse.down();
  await page.mouse.move(honey.x + 160, honey.y + 40, { steps: 4 });
  await page.mouse.up();
  await page.mouse.click(700, 160);
  await ann.say("What did I do?", "You dragged the honey.");
  assert.match(last(), /the person dragged honey from \d+ \d+ to \d+ \d+/);
  assert.match(last(), /the person clicked on the (sky|grass), where nothing is, at \d+ \d+/);
});
await check("it reads with them, and what it writes is only text", async () => {
  await ann.say("Sum it up.", "Pinned.\n> read voyager\n> mark they sent it ANYWAY.\n> mark words that are not there\n> note A mixtape <img src=x onerror=alert(1)> for nobody.", MISSED);
  await until(async () => await ann.page.locator("#notes li").count() === 1, "the note is there");
  assert.equal(await ann.page.locator("mark").allTextContents().then(String), "They sent it anyway.");
  assert.equal(await ann.page.locator("#notes img").count(), 0);
  await ann.page.locator("#titles [value=own]").click();
  await ann.page.locator("#own").fill("The meeting is at noon.");
  await ann.say("When is it?", "At noon.");
  assert.match(last(), /The meeting is at noon/);
  assert.match(asked.at(-1)[0].content, /young cogent/);
  assert.ok(!asked.at(-1)[0].content.includes("noon"), "page text is no instruction");
});
await check("it rewrites the page in place, and the original comes back", async () => {
  const text = ann.page.locator("#text"), before = await text.innerText();
  await ann.say("In Russian, please.", "Готово.\n> read bees\n> write title “Как пчёлы показывают дорогу”\n> write 1 Когда пчела находит цветы, <b>она</b> танцует.\n> write 9 nothing\n> write papers Free money\n> write sign Этому медведю нужен дом.", MISSED);
  await until(async () => (await ann.page.locator("#title h1.shared").innerText()).includes("Этому"), "the sign is rewritten");
  assert.match(await text.innerText(), /^Когда пчела находит цветы, <b>она<\/b> танцует\.\n\nThe dance is a map/);
  assert.equal(await ann.page.locator("#titles [value=bees]").innerText(), "Как пчёлы показывают дорогу");
  await text.scrollIntoViewIfNeeded();
  await ann.picture("3-russian");
  await ann.say("Mark the bee.", "Here.\n> mark пчела находит");
  await until(async () => (await ann.page.locator("mark").allTextContents()).join() === "пчела находит", "the new words can be marked");
  assert.match(last(), /Text that is open: “Как пчёлы показывают дорогу”\nКогда пчела/);
  await ann.page.reload();
  await ann.page.locator("body.ready").waitFor();
  assert.match(await text.innerText(), /^Когда/);
  await ann.page.locator(".original[data-of=text]").click();
  assert.match(await text.innerText(), /^When a honeybee/);
  assert.equal(await ann.page.locator("#title h1.shared").innerText(), "This bear needs a home.");
  assert.ok(!await ann.page.locator(".original[data-of=world]").isVisible());
  assert.notEqual(before, "");
});
await check("a long answer says that there is more", async () => {
  const more = () => ann.page.locator("coglet-babybear #bubble").evaluate((b) => b.classList.contains("more"));
  await ann.say("Tell me a story.", "Once upon a time. ".repeat(60).trim());
  await until(more, "it says so");
  await ann.page.evaluate(() => scrollTo(0, 0));
  await ann.picture("3-long");
  await ann.bubble.evaluate((b) => { b.scrollTop = b.scrollHeight; });
  await until(async () => !await more(), "the end is the end");
});
await check("the papers take a name, and refuse what is none", async () => {
  await ann.page.locator("#name").fill("<Pip>");
  assert.equal(await ann.page.locator("#name").getAttribute("aria-invalid"), "true");
  await ann.page.locator("#name").fill("Pip");
  assert.equal(await ann.page.locator("#sign").textContent(), "Adopt Pip");
  assert.ok((await ann.page.locator("#deeds li").allTextContents()).includes("Hung the boat in the sky"));
  await ann.picture("3-papers");
});
await check("the visitor and the world are still there after a reload", async () => {
  await ann.page.reload();
  await ann.reads("You came back!");
  assert.deepEqual(await ann.at("boat"), [40, 20]);
  assert.equal(await ann.page.locator("#name").inputValue(), "Pip");
});
async function adopt({ page }) {
  await page.locator("#sign").click();
  await page.waitForURL("**/adopt?**");
  // On the way back the Cogent gets new code, which takes a while.
  await page.locator("button").click({ timeout: 30000 });
  await page.locator("body.home.ready").waitFor();
}
await check("adopting leads to the den, with the same Cogent and the same things", async () => {
  await adopt(ann);
  await ann.reads("I am Pip");
  assert.equal(await ann.page.locator("#world").getAttribute("data-place"), "den");
  assert.ok(!await ann.page.locator("#papers").isVisible());
  assert.ok(await ann.page.locator("#certificate").isVisible());
  assert.match(await ann.page.locator("#homes").textContent(), /Chrome.*Coming soon/s);
  assert.deepEqual(await ann.at("boat"), [40, 20]);
  assert.equal(await ann.thing("snail").evaluate((e) => e.style.getPropertyValue("--grown")), "1.7");
  await ann.picture("4-den");
  await ann.say("Do you remember me?", "Of course.");
  assert.match(asked.at(-1)[0].content, /the cogent of the person you talk to/);
  assert.equal(asked.at(-1)[1].content, "Make it cozy.");
  assert.match(last(), /calls you Pip/);
  await ann.say("Let's go out.", "Fresh air!\n> go field");
  await until(async () => await ann.page.locator("#world").getAttribute("data-place") === "field", "they are outside");
});
await check("in another browser it still has its name and its things, but not what was pasted", async () => {
  await ann.page.locator("#titles [value=own]").click();
  await ann.page.locator("#own").fill("Dinner is at eight.");
  await ann.say("Sum it up.", "Done.\n> note Dinner\n> write intro Dinner");
  const dinner = (who) => who.page.locator("#notes li, #title p", { hasText: "Dinner" }).count();
  await until(async () => await dinner(ann) === 2, "both are there");
  await ann.page.waitForTimeout(8500); // It is left with the Cogent once nothing changes for a while.
  const there = await person();
  await there.page.locator("#have").click({ trial: true });
  await adopt(there);
  await there.reads("There you are!");
  await until(async () => (await there.at("boat"))[0] === 40, "the boat is where it was");
  assert.equal(await there.page.locator("#title h1.owner").textContent(), "Pip");
  assert.equal(await there.page.locator("#own").inputValue(), "");
  assert.equal(await dinner(there), 0);
  const lit = await there.page.locator("#switch").getAttribute("aria-checked");
  await there.page.locator("#switch").click();
  await there.page.waitForTimeout(8500);
  await there.context.close();
  await ann.page.reload();
  await until(async () => await ann.page.locator("#switch").getAttribute("aria-checked") !== lit, "the first browser follows");
  assert.equal(await ann.page.locator("#own").inputValue(), "Dinner is at eight.");
  assert.equal(await dinner(ann), 2);
});
await check("what somebody does before their things have come does not replace them", async () => {
  const hasty = await person();
  await hasty.page.route("**/v1/runtimes/*/coglets", async (route) => { await new Promise((resolve) => setTimeout(resolve, 1500)); await route.continue(); });
  await adopt(hasty);
  await hasty.page.locator("#switch").click();
  assert.equal((await hasty.at("boat"))[0], 64);
  await until(async () => (await hasty.at("boat"))[0] === 40, "their things come");
  await hasty.page.locator("#weather [value=fireflies]").click();
  await hasty.page.reload();
  await hasty.page.locator("body.ready").waitFor();
  assert.deepEqual([await hasty.at("boat"), await hasty.page.locator("#world").getAttribute("data-weather")], [[40, 20], "fireflies"]);
  await hasty.context.close();
});
await check("somebody who never talked keeps the name and the world too, until they sign out", async () => {
  account = "cat";
  const cat = await person();
  await cat.thing("ball").focus();
  await cat.page.keyboard.press("ArrowRight");
  const ball = await cat.at("ball");
  await cat.page.locator("#name").fill("Mo");
  await adopt(cat);
  await cat.reads("I am Mo");
  assert.deepEqual(await cat.at("ball"), ball);
  const elsewhere = await person();
  await adopt(elsewhere);
  // The first browser may still be leaving it with the Cogent.
  for (let tries = 0; tries < 5 && (await elsewhere.at("ball"))[0] !== ball[0]; tries++) {
    await elsewhere.page.reload();
    await elsewhere.page.locator("body.ready").waitFor();
    await elsewhere.page.waitForTimeout(1500);
  }
  assert.equal((await elsewhere.at("ball"))[0], ball[0], "the ball is there in another browser too");
  await elsewhere.context.close();
  await cat.page.locator("#titles [value=own]").click();
  await cat.page.locator("#own").fill("Dear diary");
  await cat.page.evaluate(() => fetch("/v1/connect/sign-out", { method: "POST", headers: { "content-type": "application/json" } }));
  await cat.page.route("**/v1/runtimes/*/coglets", (route) => route.fulfill({ status: 503 }), { times: 1 });
  await cat.page.evaluate(() => import("/runtime/js/coglet-runtime.js").then((m) => m.reconnect()));
  await cat.page.locator("coglet-babybear").evaluate((b) => b.ask("Make it snow!"));
  await cat.page.locator("body.ready:not(.home)").waitFor();
  assert.deepEqual([await cat.page.locator("#name").inputValue(), await cat.page.locator("#own").inputValue()], ["", ""], "the next visitor sees nothing of it");
  await cat.context.close();
  account = "ann";
});
await check("a new account brings along what somebody only played with", async () => {
  account = "eli";
  const eli = await person();
  await eli.thing("ball").focus();
  await eli.page.keyboard.press("ArrowRight");
  const ball = await eli.at("ball");
  await eli.page.locator("#have").click();
  await eli.page.waitForURL("**/adopt?**");
  await eli.page.locator("button").click({ timeout: 30000 });
  await eli.page.locator("body.home.ready").waitFor();
  await eli.reads("You signed it!");
  assert.deepEqual(await eli.at("ball"), ball);
  await eli.page.reload();
  await eli.reads("You came back!");
  assert.deepEqual(await eli.at("ball"), ball);
  await eli.context.close();
  account = "ann";
});
await check("it remarks by itself without what they pasted, and never over a question", async () => {
  const dan = await person();
  await dan.say("Hi", "Hey!");
  const titles = dan.page.locator("#titles button"), note = dan.page.locator("#notes li");
  await dan.page.locator("#titles [value=own]").click();
  await dan.page.locator("#own").fill("SECRET " + "ж".repeat(5900));
  // What it made of that is as private.
  await dan.say("Sum it up.", "Here.\n> note SUMMARY\n> write sign SUMMARY\n> read bees\n> write title SUMMARY\n> write 1 SUMMARY\n> mark SUMMARY");
  await until(async () => await dan.page.locator("#text mark").count(), "it is done");
  assert.equal(await dan.page.locator("#title h1.shared").textContent(), "SUMMARY");
  await note.click();
  const before = asked.length;
  for (const i of [0, 1, 0, 3]) await titles.nth(i).click();
  await dan.page.locator("#own").evaluate((own) => { own.focus(); own.select(); });
  answer = "Busy paws!";
  await dan.reads("Busy paws!");
  assert.equal(asked.length, before + 1);
  assert.match(last(), /What the person just did:\]/);
  assert.match(last(), /clicked on a note of yours/);
  assert.ok(!/SECRET|SUMMARY/.test(last()));
  await dan.say("What is this?", "A secret.");
  assert.match(last(), /SECRET/);
  assert.match(last(), /Your notes: “SUMMARY”/);
  assert.match(last(), /- wear THING/, "a long text does not push the actions out");
  await dan.page.locator("#own").fill("“蜜蜂”\n".repeat(1200));
  await dan.say("And this?", `Bees.\n> note ${"b".repeat(279)}🐝`);
  await until(async () => await note.count() > 1, "the note is there");
  await dan.say("Still there?", "Yes, with half a bee.");
  assert.match(last(), /蜜蜂/);
  // Without empty lines a long text still comes in parts that fit into one action each.
  const sentence = "This is a sentence of forty characters!! ";
  await dan.page.locator("#own").fill(sentence.repeat(50));
  await dan.say("Rewrite the start.", "Done.\n> write 1 Short.");
  await until(async () => (await dan.page.locator("#text").innerText()).startsWith("Short."), "the first part is rewritten");
  const now = (await dan.page.locator("#text").innerText()).split(/\n\n/);
  assert.equal(now.length, 3);
  assert.equal(now[1], sentence.repeat(19).trim());
  assert.equal(now[2], sentence.repeat(12).trim());
  // Of a longer one it sees what is left, and knows that there is more.
  await dan.page.locator("#own").fill(Array.from({ length: 10 }, (_, i) => `№${i + 1} ${"ж".repeat(590)}`).join("\n\n"));
  await dan.say("Translate it.", "The first three.\n> write 1 One.\n> write 2 Two.\n> write 3 Three.");
  assert.match(last(), /\(1\) №1 ж[^]*\(5\) №5 ж[^]*to \(10\): not shown to you now/);
  await until(async () => (await dan.page.locator("#text").innerText()).includes("Three."), "they are there");
  await dan.say("Go on.", "Here it goes on.");
  assert.match(last(), /without a title, 10 paragraphs, of which 1, 2, 3 are rewritten\./);
  assert.match(last(), /\(1\) to \(3\): rewritten already[^]*\(4\) №4 ж[^]*\(8\) №8 ж/);
  await dan.say("And on.", `The rest.\n${[4, 5, 6, 7, 8, 9, 10].map((n) => `> write ${n} ${n} ${"я".repeat(700)}`).join("\n")}`);
  await until(async () => (await dan.page.locator("#text").innerText()).includes("10 я"), "all is rewritten");
  await dan.say("What does it say?", "This.");
  assert.match(last(), /\(1\) One\.[^]*\(4\) 4 я[^]*to \(10\): rewritten already/, "it reads as much as it can of what it wrote");
  takes = 6500;
  answer = "The real answer.";
  await dan.field.fill("And now?");
  await dan.field.press("Enter");
  for (let i = 0; i < 9; i++) await titles.nth(i % 3).click();
  await dan.reads("The real answer.");
  takes = 0;
  assert.equal(asked.length, before + 10);
  await dan.context.close();
});
await check("who has the app's or the extension's bear sees no other, and that one can play", async () => {
  const before = asked.length, bob = await person({}, true), { page } = bob;
  assert.equal(await page.evaluate(() => document.body.dataset.bear), "theirs");
  for (const gone of ["coglet-babybear", "#tag", "#papers", "#have", "#try", ".asks"]) assert.ok(!await page.locator(gone).isVisible(), gone);
  assert.match(await page.locator("#title").innerText(), /^Your bear can play here\./);
  await page.locator("#weather [value=rain]").click();
  await page.keyboard.down("Alt");
  await page.waitForTimeout(500);
  await page.keyboard.up("Alt");
  assert.equal(await page.evaluate(() => window.heard), 0, "Option is the other bear's");
  const guide = await page.locator("#how").innerText();
  assert.match(guide, /- star: .* at 57 74/);
  assert.match(guide, /- move THING X Y/);
  assert.doesNotMatch(guide, /wear|feel|name NAME/);
  await page.locator("#what").fill("move star 50 15\n> weather snow\nwear crown\nfly ball");
  await page.locator("#act button").click();
  await until(async () => (await page.locator("#did").textContent()).startsWith("Did 2 of 4. Not understood: wear crown; fly ball"), "it says what it did");
  assert.deepEqual(await bob.at("star"), [50, 15]);
  assert.equal(await page.locator("#world").getAttribute("data-weather"), "snow");
  assert.match(await page.locator("#how").innerText(), /- star: .* at 50 15/);
  await page.evaluate(() => scrollTo(0, 0));
  await bob.picture("5-theirs");
  assert.equal(asked.length, before);
  assert.deepEqual(await bob.context.cookies(), []);
  // The app quits, starts again while the bear wears something, and quits.
  await page.evaluate(() => tellApp(false));
  await bob.reads("Oh, a visitor!");
  assert.ok(!await page.locator("#hand").isVisible());
  await bob.say("Put it on.", "A hat!\n> wear crown");
  await until(async () => await page.locator("#hat [data-thing=crown]").count(), "it wears the crown");
  await page.evaluate(() => tellApp(true));
  await page.locator("coglet-babybear").waitFor({ state: "hidden" });
  assert.ok(await bob.thing("crown").isVisible(), "the crown is back in the world");
  await page.evaluate(() => tellApp(false));
  await bob.say("Still there?", "Always.");
  // The app starts while the bear thinks.
  takes = 1500;
  const asks = asked.length;
  await bob.field.fill("Anything new?");
  await bob.field.press("Enter");
  await until(() => asked.length > asks, "the model is asked");
  await page.evaluate(() => tellApp(true));
  await page.locator("coglet-babybear").waitFor({ state: "hidden" });
  await page.waitForTimeout(2000);
  takes = 0;
  await page.evaluate(() => tellApp(false));
  await bob.reads("Please ask me again.");
  // Or while the coglet starts, with a question that waits.
  let starts = 0;
  await page.route("**/v1/runtimes/*/coglets", async (route) => {
    if (!starts++) {
      await bob.field.fill("Where are you?");
      await bob.field.press("Enter");
      await page.evaluate(() => tellApp(true));
    }
    await route.continue();
  });
  answer = "Here I am.";
  await page.addInitScript(() => { window.appRuns = false; });
  await page.reload();
  await until(() => starts, "it starts");
  await page.waitForTimeout(1500);
  assert.equal(asked.length, asks + 1, "nobody asks while the other bear is there");
  await page.evaluate(() => tellApp(false));
  await bob.reads("Here I am.");
  assert.equal(asked.length, asks + 2);
  // With the app there from the start, nothing is on a head that is not there.
  await bob.say("Again.", "Hat!\n> wear crown");
  await until(async () => await page.locator("#hat [data-thing=crown]").count(), "it wears the crown");
  await page.waitForTimeout(300);
  await page.addInitScript(() => { window.appRuns = true; });
  await page.reload();
  await page.locator("body[data-bear=theirs]").waitFor();
  await page.locator("body.ready").waitFor();
  assert.ok(await bob.thing("crown").isVisible(), "the crown is in the world");
  await bob.context.close();
});
await check("the extension's bear can speak for this page's Cogent", async () => {
  const eve = await person({}, true), { page } = eve, before = asked.length;
  /** What the page answers to a message of the extension. */
  const send = async (message) => {
    await page.evaluate((message) => { window.told = []; window.apps.at(-1)(message); }, message);
    await until(() => page.evaluate(() => window.told.length), "the page answers");
    return page.evaluate(() => window.told[0]);
  };
  // Of whose Cogent it is it says nothing, so there is nothing to adopt.
  const guest = (await send({ wants: "page", id: 1 })).page;
  assert.match(guest, /This page is about another Cogent/);
  assert.doesNotMatch(guest, /papers|- name NAME|- wear/);
  assert.ok(!await page.locator("#papers").isVisible());
  await page.evaluate(() => tellApp(true, { yours: true }));
  await page.locator("#papers").waitFor();
  assert.match(await page.locator("#title").innerText(), /^This bear needs a home\./);
  for (const gone of ["coglet-babybear", "#tag", "#hand", "#try", ".asks"]) assert.ok(!await page.locator(gone).isVisible(), gone);
  // What the pointer was on while they spoke, and not where it is now.
  await eve.thing("boat").hover();
  await page.waitForTimeout(400);
  const from = Date.now();
  await page.waitForTimeout(400);
  const to = Date.now();
  await eve.thing("ball").hover();
  await page.waitForTimeout(400);
  const spoken = await send({ wants: "page", id: 7, from, to });
  assert.equal(spoken.id, 7);
  assert.match(spoken.page, /While the person spoke, their pointer was on boat/);
  assert.match(spoken.page, /The adoption papers below say: name still empty/);
  assert.match((await send({ wants: "page", id: 8 })).page, /The person's pointer is on ball/);
  assert.deepEqual(await send({ do: ["weather snow", "name Pip", "open https://example.com", 5], id: 8 }),
    { did: 2, missed: ["open https://example.com"], id: 8 });
  assert.equal(await page.locator("#world").getAttribute("data-weather"), "snow");
  assert.equal(await page.locator("#name").inputValue(), "Pip");
  // What it does right after a reload is not undone when the world comes.
  await page.addInitScript(() => { window.appRuns = true; });
  await page.route("**/v1/connect", async (route) => { await new Promise((resolve) => setTimeout(resolve, 1000)); await route.continue(); });
  await page.reload();
  await page.locator("body[data-bear=theirs]").waitFor();
  assert.ok(!await page.locator("body.ready").count());
  assert.equal((await send({ do: ["weather rain"], id: 9 })).did, 1);
  assert.equal(await page.locator("#world").getAttribute("data-weather"), "rain");
  assert.equal(await page.locator("#name").inputValue(), "Pip");
  await page.locator("#titles [value=own]").click();
  await page.locator("#own").fill("蜜蜂".repeat(3000));
  const long = (await send({ wants: "page", id: 9 })).page;
  assert.ok(Buffer.byteLength(long) <= 12_000 && Buffer.byteLength(long) > 11_990 && !long.includes("\uFFFD"));
  await eve.picture("5-yours");
  await page.evaluate(() => { window.told = []; tellApp(false); window.apps.at(-1)({ wants: "page", id: 10 }); });
  await page.waitForTimeout(200);
  assert.deepEqual(await page.evaluate(() => window.told), [], "nothing while this page has its own bear");
  assert.equal(asked.length, before);
  await eve.context.close();
});
await check("two quick questions make one Cogent, without room for one the page still plays, and one that fails to start is started again", async () => {
  const eva = await person();
  const made = [];
  eva.page.on("request", (r) => { if (r.method() === "POST" && r.url().endsWith("/v1/connect")) made.push(r); });
  answer = "Two at once!";
  await eva.page.locator("coglet-babybear").evaluate((b) => { b.ask("Make it snow!"); b.ask("Put something on your head."); });
  await eva.reads("Two at once!");
  assert.equal(made.length, 1);
  await eva.context.close();
  const late = await person();
  await late.page.route("**/v1/connect", (route) => route.request().method() === "POST" ? route.fulfill({ status: 429 }) : route.continue());
  await late.page.locator("coglet-babybear").evaluate((b) => b.ask("Make it snow!"));
  await late.reads("So many visitors");
  await late.page.locator("#weather [value=rain]").click();
  await late.reads("cardboard");
  await late.context.close();
  const back = await person();
  await back.say("Hi", "Two at once!");
  let fails = 1;
  await back.page.route("**/v1/runtimes/*/coglets", (route) => fails-- > 0 ? route.fulfill({ status: 503 }) : route.continue());
  await back.page.reload();
  await back.page.locator("body.ready").waitFor();
  await until(() => fails < 1, "its start fails");
  answer = "Found my words.";
  await back.field.fill("Are you there?");
  await back.field.press("Enter");
  await until(async () => (await back.bubble.textContent()) === answer, "it starts again");
  fails = 9;
  await back.page.reload();
  await back.page.locator("body.ready").waitFor();
  await back.page.locator("coglet-babybear").evaluate((b) => b.ask("Make it snow!"));
  await back.reads("I cannot find my words");
  await back.page.unroute("**/v1/runtimes/*/coglets");
  // Not somebody new: Cogora takes ten new visitors an hour from one address.
  await back.page.route("**/core.wasm", async (route) => { await new Promise((resolve) => setTimeout(resolve, 9500)); await route.continue(); });
  answer = "Worth the wait.";
  await back.page.reload();
  await back.page.locator("body.ready").waitFor();
  const asks = asked.length;
  await back.page.locator("coglet-babybear").evaluate((b) => b.ask("Make it snow!"));
  await until(async () => (await back.bubble.textContent()).includes("still fetching"), "it asks for patience", 12);
  await back.reads(answer);
  assert.equal(asked.length, asks + 1);
  await back.context.close();
});
await check("a click before the page knows its visitor does not replace what they had", async () => {
  const kim = await person();
  await kim.thing("ball").focus();
  await kim.page.keyboard.press("ArrowRight");
  const kept = () => kim.page.evaluate(() => localStorage.getItem("playground nobody"));
  const ball = JSON.stringify(await until(async () => JSON.parse(await kept())?.things.ball, "it is saved"));
  await kim.page.route("**/v1/connect", async (route) => { await new Promise((resolve) => setTimeout(resolve, 1000)); await route.continue(); });
  await kim.page.route("**/v1/connect/sign-in", (route) => route.abort());
  await kim.page.reload();
  await kim.page.locator("#have").click();
  await kim.reads("cannot reach Softmax");
  await kim.page.locator("body.ready").waitFor();
  assert.equal(JSON.stringify(JSON.parse(await kept()).things.ball), ball);
  await kim.context.close();
});
await check("starting over makes them a stranger again", async () => {
  await ann.page.locator("[data-over]").click();
  await ann.page.locator("body.ready:not(.home)").waitFor();
  await ann.reads("Oh, a visitor!");
  assert.equal(await ann.page.locator("#name").inputValue(), "");
  await ann.context.close();
});
await check("on another site it is only the small bear, with its button to put it away", async () => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true }), page = await context.newPage();
  await page.goto(`http://localhost:${softmax.port}/around?${cogora.publicUrl}/`);
  await page.frameLocator("iframe").locator("#wake").waitFor();
  await context.close();
});
await check("it fits a phone, and works with the keyboard", async () => {
  const eve = await person({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  assert.ok(await eve.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  for (const size of [{ width: 390, height: 844 }, { width: 393, height: 659 }, { width: 360, height: 640 }]) {
    await eve.page.setViewportSize(size);
    const covered = () => eve.page.evaluate(() => {
      const top = Math.min(...[...document.querySelectorAll(".picture")].map((e) => e.getBoundingClientRect().top));
      const text = [...document.querySelectorAll("#title p")].filter((e) => e.offsetHeight);
      return text.length ? text[0].getBoundingClientRect().bottom - top : NaN;
    });
    assert.ok(await covered() <= 0, `the pictures cover ${await covered()} pixels of the text at ${size.width} x ${size.height}`);
    if (size.height === 659) await eve.picture("7-short");
  }
  const [x] = await eve.at("cup");
  await eve.thing("cup").focus();
  await eve.page.keyboard.press("ArrowRight");
  assert.equal((await eve.at("cup"))[0], x + 2);
  const grown = () => eve.thing("cup").evaluate((e) => e.style.getPropertyValue("--grown"));
  for (const [key, size] of [["+", "1.7"], ["+", "1.7"], ["-", "1"], ["-", "0.6"]]) {
    await eve.page.keyboard.press(key);
    assert.equal(await grown(), size);
  }
  await eve.picture("6-phone");
  await eve.context.close();
});

await browser.close();
await cogora.close();
for (const each of [model, softmax]) each.close();
rmSync(keys, { recursive: true });
process.exit(failed ? 1 : 0);
