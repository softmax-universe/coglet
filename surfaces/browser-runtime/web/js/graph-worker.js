// The Worker of graph.js. It holds one graph and runs it whenever there is work.
import { loadCore } from "./core.js";

const LONGEST_TIMER = 2 ** 31 - 1; // A longer one would fire at once.
const post = (message) => self.postMessage(message);
const fail = (error) => post({ error: String(error?.message ?? error) });
let core, timer;

function hex(bytes) {
  const digits = Array.from({ length: 256 }, (_, n) => n.toString(16).padStart(2, "0"));
  const parts = new Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) parts[i] = digits[bytes[i]];
  return parts.join("");
}

function run() {
  clearTimeout(timer);
  post({ begin: true });
  const { calls, message, wait_ms } = core.command({ op: "graph.poll" });
  post({ end: true });
  for (const call of calls) post({ call });
  if (message) post({ message });
  else if (wait_ms != null) timer = setTimeout(guarded(run), Math.min(wait_ms, LONGEST_TIMER));
}

const guarded = (work) => (...args) => {
  try { return work(...args); } catch (error) { fail(error); }
};

async function open({ wasm, members }) {
  const url = new URL("../core.wasm", import.meta.url);
  core = await loadCore(await WebAssembly.compileStreaming(fetch(url)), fail);
  const dir = core.wasi.folder("graph");
  core.command({ op: "graph.open", dir, wasm: hex(new Uint8Array(wasm)), members });
}

let opened;
self.onmessage = guarded(({ data }) => {
  if (data.open) {
    opened = open(data.open);
    opened.catch(fail);
  } else if (data.send) {
    opened.then(guarded(() => {
      core.command({ op: "graph.send", ...data.send });
      run();
    }), () => {});
  } else {
    core.command({ op: "graph.answer", ...data.answer });
    run();
  }
});
