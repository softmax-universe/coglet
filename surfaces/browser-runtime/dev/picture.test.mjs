// Pasting pictures in Chromium, against a real cogorad with a scripted model:
// `node dev/picture.test.mjs COGORAD COGORA_ADAPTER`. Run build.sh first.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { chromium } from "playwright";
import { serve } from "./server.mjs";

const [cogorad, adapter] = process.argv.slice(2);
const asked = [];
const provider = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  asked.push(JSON.parse(body).messages);
  const content = `Answer ${asked.length}.`;
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content }, finish_reason: "stop" }] }));
}).listen(0, "127.0.0.1");
await once(provider, "listening");
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({ cogorad, chat: { adapter, key: `${keys}/key`, url: `http://127.0.0.1:${provider.address().port}` } });
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  page.on("console", (message) => console.log("page:", message.text()));
  await page.route(`${cogora.url}/pictures`, (route) => route.fulfill({ contentType: "text/html", body: `<!doctype html>
    <coglet-babybear always cogent="demo/cogent"></coglet-babybear><script type="module" src="/runtime/js/babybear.js"></script>` }));
  await page.goto(`${cogora.url}/pictures`);
  const bear = page.locator("coglet-babybear"), field = bear.locator("input"), bubble = bear.locator("#bubble");
  const thumbnail = bear.locator("#picture canvas");
  const says = (text) => bubble.filter({ hasText: text }).waitFor({ timeout: 20_000 });
  await bear.locator("#bear").click();

  /** A screenshot-like PNG of noise, which compresses badly, pasted as the browser does. */
  const paste = (width, height, type = "image/png") => field.evaluate(async (input, { width, height, type }) => {
    const canvas = new OffscreenCanvas(width, height), context = canvas.getContext("2d");
    const pixels = context.createImageData(width, height);
    for (let i = 0; i < pixels.data.length; i++) pixels.data[i] = i % 4 === 3 ? 255 : Math.random() * 256;
    context.putImageData(pixels, 0, 0);
    const data = new DataTransfer();
    data.items.add(new File([await canvas.convertToBlob()], "shot.png", { type }));
    input.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, { width, height, type });

  await paste(20, 20, "image/bmp");
  await says("I can only look at PNG");

  await paste(2400, 1500);
  await thumbnail.waitFor();
  await bear.locator("#remove").click();
  await thumbnail.waitFor({ state: "hidden" });
  await field.fill("Just words");
  await field.press("Enter");
  await says("Answer 1.");
  assert.equal(asked.at(-1).at(-1).content, "Just words");

  await paste(2400, 1500);
  await thumbnail.waitFor();
  await field.fill("What is in my screenshot?");
  await field.press("Enter");
  await thumbnail.waitFor({ state: "hidden" });
  await says("Answer 2.");
  const [words, picture] = asked.at(-1).at(-1).content;
  assert.equal(words.text, "What is in my screenshot?");
  assert.match(picture.image_url.url, /^data:image\/jpeg;base64,\/9j\//);
  console.log("picture: base64 characters", picture.image_url.url.length);
  assert.ok(picture.image_url.url.length <= 160 * 1024 + 30);

  await paste(300, 200);
  await thumbnail.waitFor();
  await field.press("Enter");
  await says("Answer 3.");
  assert.equal(asked.at(-1).at(-1).content[0].text, "What is in this picture?");

  await field.fill("And now?");
  await field.press("Enter");
  await says("Answer 4.");
  assert.equal(asked.at(-1).at(-1).content, "And now?");
  assert.ok(!JSON.stringify(asked.at(-1)).includes("base64"), "the history has no picture");
  assert.ok(asked.at(-1).some((m) => m.content === "(I showed you a picture.) What is in my screenshot?"));
  console.log("picture: ok");
} finally {
  await browser.close();
  await cogora.close();
  provider.close();
  rmSync(keys, { recursive: true });
}
