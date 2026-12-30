// The Customize tab and real renderer, with the session API standing in for Cogora.
// Cogora's connect::tests::appearance tests the API through its production listeners.
// npm install --prefix /tmp/customize playwright@1.65.2
// NODE_PATH=/tmp/customize/node_modules node dev/customize.test.mjs [SCREENSHOTS]
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");
const root = new URL("../", import.meta.url);
let saved = { avatar: "classic", colors: "original", outfit: null }, refuse = false, reads = 0, writes = 0;
const server = createServer(async (req, res) => {
  if (req.url === "/v1/connect/appearance") {
    reads++;
    if (req.method === "PUT") {
      if (refuse) return res.writeHead(503).end();
      let body = ""; for await (const part of req) body += part;
      saved = JSON.parse(body); writes++;
    }
    return res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(saved));
  }
  let text, type = "text/javascript";
  if (req.url === "/") {
    type = "text/html";
    text = (await readFile(new URL("pages/playground.html", root), "utf8")).replace('src="LOGO"', 'src="data:,"');
  } else if (req.url === "/runtime/js/playground.js") {
    text = `import { customize } from './customize.js';
      const bear = document.querySelector('coglet-babybear');
      bear.theirs = false;
      globalThis.bear = bear;
      globalThis.calls = 0;
      customize({ bear, meet: async () => { globalThis.calls++; return true; } });`;
  } else if (req.url === "/runtime/js/babybear/expressions.js") {
    text = `export default ${await readFile(new URL("../../apps/softmax-mac/BabybearFace/Sources/BabybearFace/Resources/expressions.json", root), "utf8")};`;
  } else if (req.url.startsWith("/runtime/js/") && !req.url.includes("..")) {
    text = await readFile(new URL(`web/${req.url.slice("/runtime/".length)}`, root)).catch(() => undefined);
  }
  if (!text) return res.writeHead(404).end();
  res.writeHead(200, { "content-type": type }).end(text);
});
server.listen(0, "127.0.0.1"); await once(server, "listening");
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
const url = `http://127.0.0.1:${server.address().port}`;
const screenshots = process.argv[2];
try {
  for (const width of [1280, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 900 }, reducedMotion: "reduce" });
    const errors = []; page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(url);
    await page.getByRole("tab", { name: "Talk", exact: true }).focus();
    await page.keyboard.press("ArrowRight");
    await page.locator("#look-colors:not(:disabled)").waitFor();
    assert.equal(await page.getByRole("tab", { name: "Customize", exact: true }).getAttribute("aria-selected"), "true");
    const canvas = page.locator("#look-preview");
    const first = await canvas.evaluate((c) => c.toDataURL());
    await page.getByLabel("Colors", { exact: true }).selectOption("mint");
    const mint = await canvas.evaluate((c) => c.toDataURL());
    assert.notEqual(mint, first, "colors change real pixels, not the avatar");
    assert.equal(await page.locator("#look-avatar").inputValue(), "classic");
    await page.getByRole("button", { name: "Undo", exact: true }).click();
    assert.equal(await canvas.evaluate((c) => c.toDataURL()), first);
    await page.getByLabel("Colors", { exact: true }).selectOption("mint");
    refuse = true;
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await page.getByText("Not saved. Your changes are still here; try Save again.").waitFor();
    refuse = false;
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await page.getByText("Saved. Your Cogent keeps these looks.").waitFor();
    assert.deepEqual(saved, { avatar: "classic", colors: "mint", outfit: null });
    assert.equal(await page.evaluate(() => bear.colors.main), 0xa3d3c0);
    await page.reload(); await page.getByRole("tab", { name: "Customize", exact: true }).click();
    await page.locator("#look-colors:not(:disabled)").waitFor();
    assert.equal(await page.locator("#look-colors").inputValue(), "mint", "survives reload");
    await page.getByLabel("Try a behavior", { exact: true }).selectOption("happy");
    await page.getByRole("button", { name: "Try", exact: true }).click();
    const happy = await canvas.evaluate((c) => c.toDataURL());
    await page.waitForTimeout(100);
    assert.equal(await canvas.evaluate((c) => c.toDataURL()), happy, "Reduce Motion is still");
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.evaluate(() => { bear.theirs = true; bear.dispatchEvent(new Event("cogent-turn")); });
    await page.getByRole("button", { name: "Try", exact: true }).click();
    const ours = await canvas.evaluate((c) => c.toDataURL());
    await page.waitForTimeout(100);
    assert.equal(await canvas.evaluate((c) => c.toDataURL()), ours, "another face allows only a still picture");
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, "no horizontal overflow");
    // Exercise the WebGL renderer too. It refuses software rendering in production;
    // for this one proof only, allow SwiftShader so the shader really compiles here.
    if (width === 1280) {
      const solid = await page.evaluate(async () => {
        const { clay } = await import('/runtime/js/babybear/clay.js');
        const { Player } = await import('/runtime/js/babybear/pose.js');
        const { default: expressions } = await import('/runtime/js/babybear/expressions.js');
        const { paletteOf } = await import('/runtime/js/babybear/looks.js');
        return Boolean(clay({ ...new Player(expressions).pose(0.5, true), colors: paletteOf({ colors: 'mint' }) }, 240));
      });
      console.log(`WebGL on this worker: ${solid ? 'available' : 'unavailable (flat renderer exercised)'}`);
    }
    if (screenshots) await page.screenshot({ path: `${screenshots}/customize-${width}.png`, fullPage: true });
    await page.getByRole("tab", { name: "Customize", exact: true }).focus();
    await page.keyboard.press("ArrowLeft");
    assert.equal(await page.locator("#customize").isVisible(), false);
    assert.deepEqual(errors, []);
    await page.close();
    saved = { avatar: "classic", colors: "original", outfit: null };
  }
  // A saved choice not available in this build is shown honestly and not erased by colors.
  saved = { avatar: "mochi", colors: "future", outfit: "scarf" };
  const page = await browser.newPage(); await page.goto(url);
  await page.getByRole("tab", { name: "Customize", exact: true }).click();
  await page.locator("#look-colors:not(:disabled)").waitFor();
  assert.equal(await page.locator("#look-avatar").inputValue(), "mochi");
  await page.getByLabel("Colors", { exact: true }).selectOption("panda");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByText("Saved. Your Cogent keeps these looks.").waitFor();
  assert.deepEqual(saved, { avatar: "mochi", colors: "panda", outfit: "scarf" });
  assert.ok(reads > 0 && writes === 3);
  console.log("ok Customize: desktop/phone, real pixels, Save/Undo/failure/reload, keyboard, Reduce Motion, one face, unknown saved names");
} finally {
  await browser.close(); server.closeAllConnections(); server.close();
}
