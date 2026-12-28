// Run with Node 22: node dev/graph-bench.mjs PATH/TO/core.wasm [runs]
// Fresh core/graph per sample; no network or model. Times include JSON transport.
import { readFileSync } from "node:fs";
import { performance } from "node:perf_hooks";
import { loadCore } from "../web/js/core.js";
import { hex } from "../web/js/wasi.js";

const chrome = new URL("../../../crates/coglet-hub/src/app_presence/chrome/", import.meta.url);
const wasm = hex(readFileSync(new URL("coglets.wasm", chrome)));
const skills = JSON.parse(readFileSync(new URL("../../../crates/coglet-llm/src/computer/browser.pack.json", import.meta.url)));
const members = JSON.parse(readFileSync(new URL("graph.json", chrome))).map(({ role, path, may, knows }) => ({
  path, may, knows, files: { "role.json": role, ...(role === "library" && { "skills.json": skills }) },
}));
const module = await WebAssembly.compile(readFileSync(process.argv[2]));
for (let n = 0; n < Number(process.argv[3] ?? 7); n++) {
  const core = await loadCore(module, (error) => { throw error; });
  const start = performance.now();
  core.command({ op: "graph.open", dir: core.wasi.folder("graph"), wasm, members });
  const opened = performance.now();
  core.command({ op: "graph.send", to: "/front", kind: "ask", body: {
    text: "What is the first heading on example.com?", offered: ["browser.open", "browser.close"],
    until_us: (Date.now() + 60_000) * 1000,
  } });
  const sent = performance.now();
  const result = core.command({ op: "graph.poll" });
  const polled = performance.now();
  if (result.calls.length !== 1 || result.calls[0].capability !== "model.chat") {
    throw new Error(`unexpected first poll: ${JSON.stringify(result)}`);
  }
  console.log(JSON.stringify({ sample: n, open_ms: opened - start, poll_ms: polled - sent }));
}
