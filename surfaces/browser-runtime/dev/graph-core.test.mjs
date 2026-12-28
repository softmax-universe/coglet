// CORE_WASM=path/to/core.wasm node --test dev/graph-core.test.mjs
// Runs the real WASI core and Chrome graph, without a server or model.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { loadCore } from "../web/js/core.js";
import { hex } from "../web/js/wasi.js";

test("graph members share compiled code and reject invalid replacement code", async () => {
  const module = await WebAssembly.compile(readFileSync(process.env.CORE_WASM));
  const chrome = new URL("../../../crates/coglet-hub/src/app_presence/chrome/", import.meta.url);
  const wasm = hex(readFileSync(new URL("coglets.wasm", chrome)));
  const skills = JSON.parse(readFileSync(new URL("../../../crates/coglet-llm/src/computer/browser.pack.json", import.meta.url)));
  const members = JSON.parse(readFileSync(new URL("graph.json", chrome))).map(({ role, path, may, knows }) => ({
    path, may, knows, files: { "role.json": role, ...(role === "library" && { "skills.json": skills }) },
  }));
  const Original = WebAssembly.Module;
  let compiled = 0;
  WebAssembly.Module = new Proxy(Original, {
    construct(target, args) { compiled++; return Reflect.construct(target, args); },
  });
  try {
    const core = await loadCore(module, (error) => { throw error; });
    const open = { op: "graph.open", dir: core.wasi.folder("graph"), wasm, members };
    core.command(open);
    core.command({ op: "graph.send", to: "/front", kind: "ask", body: {
      text: "Hello", offered: [], until_us: (Date.now() + 60_000) * 1000,
    } });
    const calls = core.command({ op: "graph.poll" }).calls;
    assert.equal(calls.length, 1);
    assert.equal(calls[0].capability, "model.chat");
    // Several members have stepped, but all use the same rewritten module id.
    assert.equal(compiled, 1);
    // A new graph cannot reuse stale code merely because a graph was open.
    assert.throws(() => core.command({ ...open, wasm: "00000000" }), /can't start/);
    // Code identity gives no member another member's capability.
    assert.equal(calls[0].from, "/operator");
  } finally {
    WebAssembly.Module = Original;
  }
});
