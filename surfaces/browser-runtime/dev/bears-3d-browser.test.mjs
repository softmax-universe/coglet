// The 3D bears in Chromium: all ten draw, the compact bear stands in when they cannot,
// and frame times. NODE_PATH=... node dev/bears-3d-browser.test.mjs [SCREENSHOTS]
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
const { chromium } = createRequire(import.meta.url)("playwright");

const web = new URL("../web/", import.meta.url), models = mkdtempSync(`${tmpdir()}/bears-`);
execFileSync(process.execPath, [fileURLToPath(new URL("bear-models.mjs", import.meta.url)), models]);
const server = createServer(async (req, res) => {
  if (req.url === "/") return res.writeHead(200, { "content-type": "text/html" }).end("<!doctype html><body style='margin:0;font:14px sans-serif'></body>");
  const model = /^\/js\/babybear\/models\/([\w-]+\.js)$/.exec(req.url);
  const text = await readFile(model ? `${models}/${model[1]}` : new URL(`.${req.url}`, web)).catch(() => undefined);
  res.writeHead(text ? 200 : 404, { "content-type": "text/javascript" }).end(text);
});
server.listen(0, "127.0.0.1"); await once(server, "listening");
const url = `http://127.0.0.1:${server.address().port}/`;
const browser = await chromium.launch({ executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
  args: process.env.BEARS_GPU ? [] : ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] });
async function open(setup) {
  const page = await browser.newPage({ viewport: { width: 1400, height: 600 } });
  const logs = []; page.on("pageerror", e => logs.push(e.message)); page.on("console", m => logs.push(m.text()));
  const loaded = []; page.on("request", r => { if (r.url().includes("/models/")) loaded.push(r.url().split("/").pop()); });
  if (setup) await page.addInitScript(setup);
  await page.goto(url);
  await page.evaluate(async () => {
    const m = await import("/js/babybear/bear-stage.js");
    window.m = m;
    window.canvas = (size = 280) => { const c = document.createElement("canvas"); c.width = c.height = size; document.body.append(c); return c; };
    window.painted = c => c.getContext("2d").getImageData(0, 0, c.width, c.height).data.filter((v, i) => i % 4 === 3 && v > 200).length;
  });
  return { page, logs, loaded };
}
try {
  const { page, logs, loaded } = await open();
  // One bear: only its model loads, and the compact bear stands in until it has.
  const first = await page.evaluate(async () => {
    window.stage = new m.Stage3D(canvas(560));
    stage.draw(performance.now() / 1000, true);
    const before = painted(stage.canvas), was = stage.solid;
    await stage.load(); stage.draw(performance.now() / 1000, true);
    return { before, was, solid: stage.solid, after: painted(stage.canvas), webgl: stage.canvas.getContext("webgl2") };
  });
  assert.ok(first.before > 20000, "no blank frame while loading");
  assert.equal(first.was, false);
  assert.equal(first.solid, true, logs.join("\n"));
  assert.ok(first.after > 20000);
  assert.deepEqual(loaded.sort(), ["01-biscuit.js", "library.js"]);
  // The public API mapping reaches the renderer, including changing/clearing outfits
  // without changing the model. Compare settled pixels, not a mocked wear callback.
  const accessories = await page.evaluate(async () => {
    const { outfits } = await import("/js/babybear/wear.js");
    const { selectionOf } = await import("/js/babybear/looks.js");
    const { bears } = await import("/js/babybear/catalog.js");
    const results = [];
    const stage = new m.Stage3D(canvas(180));
    for (const bear of bears) {
      const choice = { avatar: bear.name.toLowerCase(), colors: "original", outfit: null };
      stage.select(selectionOf(choice)); await stage.load(); stage.draw(0,true);
      const base = stage.canvas.toDataURL(), seen = new Set();
      for (const [outfit] of outfits) {
        stage.select(selectionOf({...choice,outfit})); stage.draw(0,true);
        if (!stage.solid) throw Error(`accessory fallback: ${bear.name}/${outfit}`);
        seen.add(stage.canvas.toDataURL());
        if (stage.canvas.toDataURL() === base) throw Error(`invisible: ${bear.name}/${outfit}`);
        stage.select({bear:bear.id,scheme:"mint"});
        if (stage.look.outfit !== outfit) throw Error("partial selection lost outfit");
      }
      stage.select(selectionOf({...choice,outfit:"future-outfit"})); stage.draw(0,true);
      const unknown = stage.canvas.toDataURL() === base;
      stage.select(selectionOf(choice)); stage.draw(0,true);
      results.push([seen.size,unknown,stage.canvas.toDataURL() === base]);
    }
    stage.dispose(); stage.canvas.remove(); return results;
  });
  assert.deepEqual(accessories,Array.from({length:10},() => [5,true,true]));
  console.log("ok all five accessories change pixels on every bear; unknown/none restores base");
  // Reduce Motion is still; time moves it otherwise.
  assert.deepEqual(await page.evaluate(() => {
    const at = (t, still) => { stage.draw(stage.since + t, still); return stage.canvas.toDataURL(); };
    return [at(1, true) === at(2, true), at(1) === at(1.2)];
  }), [true, false]);
  // Frame times, waiting for each frame's pixels.
  for (const [size, frames] of [[560, 10], [170, 30]]) {
    const ms = await page.evaluate(async ([size, frames]) => {
      const times = [];
      for (const bear of [1, 5, 6, 7]) {
        const stage = new m.Stage3D(canvas(size)); stage.select({ bear, scheme: "original" }); await stage.load(); if (!stage.solid) throw Error("not 3D");
        stage.draw(stage.since, false);
        const start = performance.now();
        for (let i = 1; i <= frames; i++) { stage.draw(stage.since + i / 60, false); stage.canvas.getContext("2d").getImageData(0, 0, 1, 1); }
        times.push([stage.look.name, Math.round((performance.now() - start) / frames)]);
        stage.dispose(); stage.canvas.remove();
      }
      return times;
    }, [size, frames]);
    console.log(`ms per frame at ${size} px:`, Object.fromEntries(ms));
  }
  // All 80: the stage itself, not only the tiles, draws each bear in each palette.
  assert.deepEqual(await page.evaluate(async () => {
    const { schemes } = await import("/js/babybear/catalog.js"), stage = new m.Stage3D(canvas(120)), distinct = [];
    for (let bear = 1; bear <= 10; bear++) {
      const seen = new Set();
      for (const { name } of schemes) {
        stage.select({ bear, scheme: name }); await stage.load(); stage.draw(stage.since, true);
        if (stage.solid && painted(stage.canvas) > 1000) seen.add(stage.canvas.toDataURL());
      }
      distinct.push(seen.size);
    }
    stage.dispose(); stage.canvas.remove(); return distinct;
  }), Array(10).fill(8));
  // All ten, in Original and Tuxedo, and the closed eyes of Pop and Luna.
  const shots = process.argv[2];
  await page.setViewportSize({ width: 1400, height: 560 });
  for (const scheme of ["original", "tuxedo"]) {
    const counts = await page.evaluate(async scheme => {
      document.body.replaceChildren(); document.body.style.background = "#ddd";
      const all = [];
      await m.pictures(scheme, 280, (id, c) => { document.body.append(c); c.style.float = "left"; all[id - 1] = painted(c); });
      return all;
    }, scheme);
    assert.equal(counts.length, 10); assert.ok(counts.every(n => n > 5000), `${scheme}: ${counts}`);
    if (shots) await page.screenshot({ path: `${shots}/bears-3d-${scheme}.png` });
  }
  await page.setViewportSize({ width: 1400, height: 280 });
  await page.evaluate(async () => {
    document.body.replaceChildren();
    for (const bear of [5, 10]) for (const name of ["idle", "sleepy", "laughing"]) {
      const stage = new m.Stage3D(canvas(230)); stage.select({ bear, scheme: "original" }); await stage.load(); if (!stage.solid) throw Error("not 3D");
      stage.show(name); stage.draw(stage.since, true); stage.canvas.style.float = "left"; stage.dispose();
    }
  });
  if (shots) await page.screenshot({ path: `${shots}/bears-3d-eyes.png` });
  // A lost context: the compact bear takes over on the same frame's canvas.
  const lost = await page.evaluate(async () => {
    const get = HTMLCanvasElement.prototype.getContext; let gl;
    HTMLCanvasElement.prototype.getContext = function (kind, o) { const c = get.call(this, kind, o); if (kind === "webgl2") gl = c; return c; };
    const stage = new m.Stage3D(canvas()); stage.select({ bear: 2, scheme: "mint" }); await stage.load(); if (!stage.solid) throw Error("not 3D");
    stage.draw(stage.since, true); const solid = stage.solid;
    gl.getExtension("WEBGL_lose_context").loseContext(); stage.draw(stage.since, true);
    const now = painted(stage.canvas);
    await new Promise(r => setTimeout(r, 100)); stage.draw(stage.since, true);
    return { solid, now, then: painted(stage.canvas), after: stage.solid };
  });
  assert.equal(lost.solid, true); assert.equal(lost.after, false); assert.ok(lost.now > 5000 && lost.then > 5000, JSON.stringify(lost));
  await page.close();
  // No WebGL2, and a model that does not arrive: the compact bear.
  for (const [what, setup] of [["no WebGL2", () => {
    const get = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (kind, o) { return kind === "webgl2" ? null : get.call(this, kind, o); };
  }], ["no model", undefined]]) {
    const { page } = await open(setup);
    if (!setup) await page.route("**/models/*", r => r.abort());
    const result = await page.evaluate(async () => {
      const stage = new m.Stage3D(canvas()); await stage.load(); stage.draw(stage.since, true);
      const tiles = []; await m.pictures("panda", 160, (id, c) => tiles.push(painted(c)));
      return { solid: stage.solid, painted: painted(stage.canvas), tiles };
    });
    assert.equal(result.solid, false, what); assert.ok(result.painted > 5000, what);
    assert.ok(result.tiles.length === 10 && result.tiles.every(n => n > 1500), `${what}: ${result.tiles}`);
    await page.close();
  }
  console.log("ok 3D bears: one model at a time, still pose, ten bears in two schemes, three fallbacks");
} finally { await browser.close(); server.closeAllConnections(); server.close(); rmSync(models, { recursive: true, force: true }); }
