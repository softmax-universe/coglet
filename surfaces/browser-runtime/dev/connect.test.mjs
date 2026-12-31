// Softmax Connect in Chromium, against a real cogorad:
//
//   node dev/connect.test.mjs COGORAD COGORA_ADAPTER [SCREENSHOTS]
//
// Run build.sh first. Two sites include the script, and a stand-in for softmax.com
// signs people in. Each is a site of its own for the browser, which decides what
// happens to cookies.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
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
    await handler(new URL(request.url, "http://site"), body && JSON.parse(body), response, request);
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  return { port: server.address().port, close: () => { server.closeAllConnections(); server.close(); } };
}
const html = (response, text) => response.writeHead(200, { "content-type": "text/html" }).end(text);

/** The model says how many messages it got, and what the instructions begin with. */
const asked = [];
const provider = await site((url, body, response) => {
  asked.push(body.messages);
  const turns = body.messages.filter((m) => m.role === "user").length;
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content: `Answer ${turns}` } }] }));
});
/** Whoever arrives at softmax.com is `account`, once they click. */
let account = "ann";
const softmax = await site((url, body, response, request) => {
  if (url.pathname === "/adopt") {
    const [yes, no] = ["code", "error"].map((answer) => {
      const back = new URL(url.searchParams.get("callback"));
      back.searchParams.set(answer, account);
      return back;
    });
    const what = url.searchParams.has("name") ? "Adopt" : "Sign in";
    return html(response, `<title>Softmax</title><a href="${no}">Not yet</a><button onclick="location = '${yes}'">${what}</button>`);
  }
  if (url.pathname === "/around") return html(response, `<iframe src="${url.search.slice(1)}" width="800" height="600"></iframe>`);
  if (url.pathname.endsWith("/exchange")) return response.end(JSON.stringify({ token: `usr_${body.code}`, expires_at: "" }));
  if (url.pathname.endsWith("/whoami")) return response.end(JSON.stringify({ subject_id: request.headers.authorization.slice(11) }));
  response.writeHead(404).end();
});
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({
  cogorad, accounts: `http://localhost:${softmax.port}`,
  chat: { adapter, key: `${keys}/key`, url: `http://127.0.0.1:${provider.port}` },
});
const shop = await site((url, body, response) => html(response, `<!doctype html><title>A shop</title>
  <body style="font: 1rem system-ui; background: #e8f0e4"><h1>A shop</h1><p>Buy our honey.</p>
  <script src="${cogora.publicUrl}/runtime/js/connect.js" async></script>`));

let failed = false;
async function check(name, body) {
  const began = performance.now();
  try {
    await body();
    console.log(`ok   ${name} (${Math.round(performance.now() - began)} ms)`);
  } catch (error) { failed = true; console.log(`FAIL ${name}: ${error.stack}`); }
}
async function until(test, what) {
  for (let i = 0; i < 400; i++) {
    const value = await test();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`timed out: ${what}`);
}

/** Opens the shop. Its frame is on another site than the shop. */
let apart; // whether the browser keeps the cookies of framed sites apart for each site around
async function visit(context, host = "localhost") {
  const page = await context.newPage();
  if (apart) {
    const devtools = await context.newCDPSession(page);
    await devtools.send("Network.enable");
    await devtools.send("Network.setCookieControls", { enableThirdPartyCookieRestriction: true,
      disableThirdPartyCookieMetadata: true, disableThirdPartyCookieHeuristics: true });
  }
  page.on("pageerror", (e) => console.error("page error:", e.message));
  await page.goto(`http://${host}:${shop.port}/`);
  const frame = page.frameLocator("iframe");
  return { page, frame, bubble: frame.locator("#bubble"), field: frame.locator("coglet-babybear input") };
}
const picture = async ({ page }, name) => pictures && page.screenshot({ path: `${pictures}/${name}.png` });
const reads = (locator, text) => until(async () => (await locator.textContent().catch(() => "")).includes(text), `"${text}"`);
async function say({ field, bubble }, text, answer) {
  await field.fill(text);
  await field.press("Enter");
  await reads(bubble, answer);
}
/** Clicks `button`, and then through softmax.com in the window that opens. */
async function through(seen, button, answer = "button") {
  const opens = seen.page.waitForEvent("popup");
  await seen.frame.locator(button).click();
  const popup = await opens;
  const closed = popup.waitForEvent("close");
  await popup.locator(answer).click();
  await closed;
}

const size = { viewport: { width: 900, height: 700 }, deviceScaleFactor: 2 };

async function story(browser) {
  const context = await browser.newContext(size);
  let seen;
  await check("a stranger sees a bear, and nothing is made until they click it", async () => {
    seen = await visit(context);
    await reads(seen.frame.locator("#says"), "nobody has adopted me");
    await seen.frame.locator("#wake").waitFor();
    await until(async () => (await seen.page.locator("iframe").boundingBox()).height > 200, "the frame has room");
    assert.deepEqual(await context.cookies(), []);
    await picture(seen, "1-stranger");
  });
  await check("a click gives them a Cogent that would like to be adopted", async () => {
    await seen.frame.locator("#wake").click();
    await reads(seen.bubble, "you can adopt me");
    await say(seen, "Hi there", "Answer 1");
    assert.match(asked.at(-1)[0].content, /Nobody has adopted you yet/);
    assert.ok(await seen.frame.locator("html").evaluate((e) => e.scrollWidth <= e.clientWidth), "it fits its frame");
    await picture(seen, "2-visitor");
  });
  await check("the visitor and the conversation are still there on the next page", async () => {
    await seen.page.reload();
    await seen.bubble.waitFor({ state: "attached" });
    await seen.frame.locator("#adopt").waitFor();
    await seen.frame.locator("#bear").click();
    await say(seen, "Me again", "Answer 2");
  });
  await check("adopting it goes through softmax.com and keeps what was said", async () => {
    account = `ann-${apart}`;
    await through(seen, "#adopt", "a");
    await reads(seen.frame.locator("#says"), "Not yet?");
    await through(seen, "#adopt", "button:text('Adopt')");
    await reads(seen.bubble, "You adopted me!");
    assert.ok(!await seen.frame.locator("#adopt").isVisible());
    await picture(seen, "3-adopted");
    await say(seen, "Do you remember me?", "Answer 3");
    const [system, first] = asked.at(-1);
    assert.match(system.content, /the cogent of the person you talk to/);
    assert.equal(first.content, "Hi there");
  });
  await check("their account opens the same Cogent in another browser", async () => {
    const other = await browser.newContext(size);
    const there = await visit(other);
    await through(there, "#have", "button:text('Sign in')");
    await reads(there.bubble, "your own Cogent");
    await say(there, "And here?", "Answer 4");
    await other.close();
  });
  await check("who comes back is known, and can sign out", async () => {
    const back = await visit(context);
    await back.frame.locator("#leave").click();
    await reads(back.frame.locator("#says"), "nobody has adopted me");
  });
  await check(apart ? "on another site they are a stranger again" : "another site knows them too", async () => {
    const two = await browser.newContext(size);
    const first = await visit(two);
    await first.frame.locator("#wake").click();
    await first.frame.locator("#adopt").waitFor();
    const second = await visit(two, "bakery.localhost");
    await second.frame.locator(apart ? "#wake" : "#adopt").waitFor();
    await two.close();
  });
  await check("without a cookie there is no bear, and all the words can be read", async () => {
    const lost = await browser.newContext(size);
    await lost.route("**/v1/connect", (route) => route.fulfill({ json: { state: "nobody" } }));
    const there = await visit(lost);
    await there.frame.locator("#wake").click();
    await reads(there.frame.locator("#says"), "in a tab of my own");
    const [text, offers] = await Promise.all(["#says", "#offers"].map((each) => there.frame.locator(each).boundingBox()));
    assert.ok(offers.y >= text.y + text.height, "the buttons are below the text");
    await picture(there, "4-no-cookie");
    await lost.close();
  });
  await check("hidden once, it stays away from the site for this visit", async () => {
    const page = await visit(context);
    await page.frame.locator("#hide").click();
    await until(async () => await page.page.locator("iframe").count() === 0, "the frame is gone");
    await page.page.reload();
    await until(async () => await page.page.locator("iframe").count() === 0, "the frame is gone again");
  });
  await check("on the public host's own copy of Softmax's page, holding Option works outside of the frame", async () => {
    const own = await browser.newContext(size);
    await own.addInitScript(() => {
      window.heard = [];
      // The extension's answer to whether another bear is there: at first there is none.
      const connect = () => ({ onDisconnect: { addListener() {} }, onMessage: { addListener(tell) {
        window.softmaxApp = (running) => tell({ running });
        setTimeout(window.softmaxApp, 0, Boolean(sessionStorage.getItem("app")));
      } } });
      Object.defineProperty(window.chrome ??= {}, "runtime", { value: { connect } });
      window.webkitSpeechRecognition = window.SpeechRecognition = class extends EventTarget {
        static available = async () => "available";
        start() { window.heard.push("start"); }
        stop() { window.heard.push("stop"); }
        abort() { window.heard.push("abort"); }
      };
      Object.defineProperty(navigator.permissions, "query", { value: async () => ({ state: "granted" }) });
    });
    // The page's pictures are on softmax.com.
    await own.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort());
    const page = await own.newPage();
    page.on("pageerror", (e) => console.error("page error:", e.message));
    await page.goto(`${cogora.publicUrl}/runtime/connect.html`);
    await page.waitForURL("**/runtime/cogent.html");
    await page.goto(`${cogora.publicUrl}/runtime/home.html`);
    const frame = page.frameLocator("iframe"), seen = { page, frame, bubble: frame.locator("#bubble"), field: frame.locator("coglet-babybear input") };
    await frame.locator("#wake").waitFor();
    assert.ok(!await frame.locator("#hide").isVisible());
    await picture(seen, "5-own-page");
    await frame.locator("#wake").click();
    await reads(seen.bubble, "you can adopt me");
    const inside = page.frames()[1], heard = () => inside.evaluate(() => window.heard);
    const leave = () => page.evaluate(() => { document.activeElement.blur(); window.focus(); });
    await leave();
    assert.ok(!await inside.evaluate(() => document.hasFocus()), "the keyboard is outside of the frame");
    await page.keyboard.down("Alt");
    // This Cogora does not hear, and the browser's own recognition is never used.
    await until(async () => await frame.locator("#voice").textContent() === "Voice is not available. You can type to me.", "it says so");
    await page.waitForTimeout(500);
    await page.keyboard.up("Alt");
    assert.deepEqual(await heard(), []);
    await picture(seen, "6-own-page-visitor");
    await frame.locator("#bear").click(); // Closes the field.
    await leave();
    await inside.evaluate(() => { window.heard = []; window.softmaxApp(true); });
    await frame.locator("coglet-babybear input").waitFor();
    assert.ok(!await inside.evaluate(() => document.hasFocus()), "it does not take the keyboard");
    assert.ok(!await frame.locator("#bear").isVisible(), "the app has the bear");
    assert.ok(await frame.locator("#adopt").isVisible());
await page.keyboard.down("Alt"); await page.waitForTimeout(500); await page.keyboard.up("Alt");
    assert.deepEqual(await heard(), [], "Option is the app's");
    await picture(seen, "7-own-page-app");
    await inside.evaluate(() => sessionStorage.setItem("app", "yes"));
    await page.reload();
    await frame.locator("coglet-babybear input").waitFor();
    assert.ok(!await frame.locator("#bear").isVisible(), "nor after a reload");
    await say(seen, "Only words", "Answer 1");
    account = `own-${apart}`;
    await through(seen, "#have");
    await reads(seen.bubble, "You adopted me!");
    const stranger = await own.newPage();
    await own.clearCookies();
    await stranger.goto(`${cogora.publicUrl}/runtime/home.html`);
    await stranger.evaluate(() => sessionStorage.setItem("app", "yes"));
    await stranger.reload();
    const words = stranger.frameLocator("iframe");
    await words.locator("#talk").waitFor();
    assert.ok(!await words.locator("#wake").isVisible());
    await picture({ page: stranger }, "8-own-page-app-stranger");
    await words.locator("#talk").click();
    await words.locator("coglet-babybear input").waitFor();
    await stranger.close();
    await own.close();
  });
  await check("the page itself goes to softmax.com and back, with the name, and says how it went", async () => {
    const own = await browser.newContext(size);
    await own.route((url) => url.hostname !== "127.0.0.1" && url.hostname !== "localhost", (route) => route.abort());
    const page = await own.newPage(), visited = [];
    page.on("framenavigated", (frame) => frame === page.mainFrame() && visited.push(frame.url()));
    const go = async (how, answer) => {
      await page.goto(`${cogora.publicUrl}/`);
      // A fresh top-level arrival offers a choice, not the runtime. Follow the
      // visitor's link before importing page modules; keep its CSP unchanged.
      const meet = page.locator('a[href="/?new=1"]');
      if (await meet.count()) {
        await meet.click();
        await page.waitForURL(`${cogora.publicUrl}/?new=1`);
      }
      await page.evaluate((how) => import("/runtime/js/adopt.js").then(({ adopt, signIn }) => { how ? adopt(how) : signIn(); }), how);
      await page.waitForURL("**/adopt?**");
      const name = new URL(page.url()).searchParams.get("name");
      visited.length = 0;
      await page.locator(answer).click();
      await until(() => visited.some((url) => url.startsWith(`${cogora.publicUrl}/#`)), "it is back");
      return [name, new URL(visited.find((url) => url.startsWith(`${cogora.publicUrl}/#`))).hash];
    };
    const state = () => page.evaluate(() => fetch("/v1/connect").then((r) => r.json()).then((r) => r.state));
    account = `page-${apart}`;
    assert.deepEqual(await go({ name: "Zoë O’Bear" }, "a"), ["Zoë O’Bear", "#not-yet"]);
    assert.notEqual(await state(), "account");
    assert.deepEqual(await go({ name: "Zoë O’Bear" }, "button"), ["Zoë O’Bear", "#adopted"]);
    assert.equal(await state(), "account");
    await own.clearCookies();
    assert.deepEqual(await go(undefined, "button"), [null, "#welcome-back"]);
    assert.equal(await state(), "account");
    const wrong = await page.evaluate(() => import("/runtime/js/adopt.js").then(({ adopt }) => adopt({ name: "<b>" })).catch((e) => e.message));
    assert.match(wrong, /only letters/);
    assert.equal(await state(), "account", "invalid names do not sign the account out");
    await own.close();
  });
  await check("another site gets none of that, not even with Softmax's page in a frame", async () => {
    const other = await browser.newContext(size);
    await other.route((url) => url.hostname !== "127.0.0.1" && url.hostname !== "localhost", (route) => route.abort());
    const there = await visit(other);
    const page = await other.newPage();
    await page.goto(`http://localhost:${softmax.port}/around?${cogora.publicUrl}/runtime/home.html`);
    for (const frame of [there.frame, page.frameLocator("iframe").frameLocator("iframe")]) {
      await frame.locator("#wake").waitFor();
      assert.ok(await frame.locator("#hide").isVisible());
      assert.notEqual(await frame.locator("coglet-babybear").getAttribute("on-device"), null, "speech stays on the computer");
    }
    await other.close();
  });
  await context.close();
}

for (apart of [false, true]) {
  console.log(`Cookies of framed sites: ${apart ? "kept apart" : "shared"}`);
  const browser = await chromium.launch();
  await story(browser, apart);
  await browser.close();
}
await cogora.close();
for (const each of [provider, softmax, shop]) each.close();
rmSync(keys, { recursive: true });
process.exit(failed ? 1 : 0);
