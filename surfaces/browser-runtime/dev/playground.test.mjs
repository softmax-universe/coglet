// The playground, where a visitor plays with a Cogent and adopts it, in Chromium against a
// real cogorad:
//
//   node dev/playground.test.mjs COGORAD COGORA_ADAPTER [SCREENSHOTS]
//
// Run build.sh first. A stand-in for the model answers from a list, and one for
// softmax.com signs people in.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { serve } from "./server.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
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
  response.end(JSON.stringify({ choices: [{ message: { content } }] }));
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
  cogorad, accounts: `http://localhost:${softmax.port}`,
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

const browser = await chromium.launch();
/** A browser of its own, where `runs` is what the extension says about the app. */
async function person(options = {}, runs = false) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce", ...options });
  await context.addInitScript((runs) => {
    const connect = () => ({ onDisconnect: { addListener() {} }, onMessage: { addListener(tell) { setTimeout(tell, 0, { running: runs }); } } });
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
  page.on("pageerror", (e) => { failed = true; console.error("page error:", e.stack); });
  await page.goto(`${cogora.publicUrl}/`);
  await page.locator("body.ready").waitFor();
  const bubble = page.locator("coglet-babybear #bubble"), field = page.locator("coglet-babybear input");
  return {
    context, page, bubble, field, thing: (id) => page.locator(`[data-thing=${id}]`),
    at: (id) => page.locator(`[data-thing=${id}]`).evaluate((e) => [e.style.left, e.style.top].map(parseFloat)),
    reads: (text) => until(async () => (await bubble.textContent()).includes(text), `the bubble says "${text}"`),
    picture: async (name) => pictures && page.screenshot({ path: `${pictures}/${name}.png` }),
    async say(text, reply) {
      answer = reply;
      const before = asked.length;
      await field.fill(text);
      await field.press("Enter");
      await until(() => asked.length > before, "the model is asked");
      await this.reads(reply.split("\n")[0]);
    },
  };
}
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
    "> move ball x 3", "> weather __proto__", "> read constructor", "> name Boss<b>", "> look homes", "> go den", "> hop snail"].join("\n"));
  await until(async () => await ann.page.locator("#hat [data-thing=crown]").count(), "the crown is on its head");
  assert.deepEqual(await ann.at("boat"), [40, 20]);
  assert.deepEqual(await ann.at("star"), [98, 6]);
  assert.equal(await ann.page.locator("#name").inputValue(), "");
  assert.equal(await ann.page.locator("#world").getAttribute("data-place"), "field");
  assert.equal(ann.context.pages().length, 1);
  await ann.picture("2-wild");
});
await check("it reads with them, and what it writes is only text", async () => {
  await ann.say("Sum it up.", "Pinned.\n> read voyager\n> mark they sent it ANYWAY.\n> mark words that are not there\n> note A mixtape <img src=x onerror=alert(1)> for nobody.");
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
  await ann.picture("4-den");
  await ann.say("Do you remember me?", "Of course.");
  assert.match(asked.at(-1)[0].content, /the cogent of the person you talk to/);
  assert.equal(asked.at(-1)[1].content, "Make it cozy.");
  assert.match(last(), /calls you Pip/);
  await ann.say("Let's go out.", "Fresh air!\n> go field");
  await until(async () => await ann.page.locator("#world").getAttribute("data-place") === "field", "they are outside");
});
await check("in another browser it still has its name and its things, but not what was pasted", async () => {
  await ann.page.waitForTimeout(8500); // It is left with the Cogent once nothing changes for a while.
  const there = await person();
  await there.page.locator("#have").click({ trial: true });
  await adopt(there);
  await there.reads("There you are!");
  await until(async () => (await there.at("boat"))[0] === 40, "the boat is where it was");
  assert.equal(await there.page.locator("#title h1.owner").textContent(), "Pip");
  assert.equal(await there.page.locator("#own").inputValue(), "");
  await there.context.close();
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
  await cat.page.locator("[data-ask]").first().click();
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
  const titles = dan.page.locator("#titles button"), before = asked.length;
  await dan.page.locator("#titles [value=own]").click();
  await dan.page.locator("#own").fill("SECRET " + "ж".repeat(5900));
  for (const i of [0, 1, 3]) await titles.nth(i).click();
  await dan.page.locator("#own").evaluate((own) => { own.focus(); own.select(); });
  answer = "Busy paws!";
  await dan.reads("Busy paws!");
  assert.equal(asked.length, before + 1);
  assert.match(last(), /What the person just did:\]/);
  assert.ok(!last().includes("SECRET"));
  await dan.say("What is this?", "A secret.");
  assert.match(last(), /SECRET/);
  assert.match(last(), /- wear THING/, "a long text does not push the actions out");
  await dan.page.locator("#own").fill("“蜜蜂”\n".repeat(1200));
  await dan.say("And this?", `Bees.\n> note ${"b".repeat(279)}🐝`);
  await until(async () => await dan.page.locator("#notes li").count(), "the note is there");
  await dan.say("Still there?", "Yes, with half a bee.");
  assert.match(last(), /蜜蜂/);
  takes = 6500;
  answer = "The real answer.";
  await dan.field.fill("And now?");
  await dan.field.press("Enter");
  for (let i = 0; i < 9; i++) await titles.nth(i % 3).click();
  await dan.reads("The real answer.");
  takes = 0;
  assert.equal(asked.length, before + 5);
  await dan.context.close();
});
await check("two quick questions make one Cogent, without room for one the page still plays, and one that fails to start is started again", async () => {
  const eva = await person();
  const made = [];
  eva.page.on("request", (r) => { if (r.method() === "POST" && r.url().endsWith("/v1/connect")) made.push(r); });
  answer = "Two at once!";
  await eva.page.locator("[data-ask]").evaluateAll((all) => { all[0].click(); all[1].click(); });
  await eva.reads("Two at once!");
  assert.equal(made.length, 1);
  await eva.context.close();
  const late = await person();
  await late.page.route("**/v1/connect", (route) => route.request().method() === "POST" ? route.fulfill({ status: 429 }) : route.continue());
  await late.page.locator("[data-ask]").first().click();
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
  await back.page.locator("[data-ask]").first().click();
  await back.reads("I cannot find my words");
  await back.context.close();
  const slow = await person();
  await slow.page.route("**/core.wasm", async (route) => { await new Promise((resolve) => setTimeout(resolve, 9500)); await route.continue(); });
  answer = "Worth the wait.";
  const asks = asked.length;
  await slow.page.locator("[data-ask]").first().click();
  await until(async () => (await slow.bubble.textContent()).includes("still fetching"), "it asks for patience", 12);
  await slow.reads(answer);
  assert.equal(asked.length, asks + 1);
  await slow.context.close();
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
await check("while the app has a face, this one is on the left and leaves Option alone", async () => {
  for (const runs of [true, false]) {
    const bob = await person({}, runs);
    await until(async () => await bob.page.evaluate(() => document.body.dataset.app) === (runs ? "yes" : "no"), "it knows");
    const { x } = await bob.page.locator("coglet-babybear #bear").boundingBox();
    assert.equal(x < 720, runs);
    await bob.page.keyboard.down("Alt");
    await bob.page.waitForTimeout(500);
    await bob.page.keyboard.up("Alt");
    assert.equal(await bob.page.evaluate(() => window.heard), runs ? 0 : 1);
    await bob.picture(`5-app-${runs}`);
    await bob.context.close();
  }
});
await check("on another site it is only the small bear, with its button to put it away", async () => {
  const context = await browser.newContext(), page = await context.newPage();
  await page.goto(`http://localhost:${softmax.port}/around?${cogora.publicUrl}/`);
  await page.frameLocator("iframe").locator("#wake").waitFor();
  await context.close();
});
await check("it fits a phone, and works with the keyboard", async () => {
  const eve = await person({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  assert.ok(await eve.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const [x] = await eve.at("cup");
  await eve.thing("cup").focus();
  await eve.page.keyboard.press("ArrowRight");
  assert.equal((await eve.at("cup"))[0], x + 2);
  await eve.picture("6-phone");
  await eve.context.close();
});

await browser.close();
await cogora.close();
for (const each of [model, softmax]) each.close();
rmSync(keys, { recursive: true });
process.exit(failed ? 1 : 0);
