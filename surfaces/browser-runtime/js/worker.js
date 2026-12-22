// The browser runtime. One Worker hosts many coglets and holds the server link,
// so a busy page cannot stall them and page code never touches their state.
import { loadCore } from "./core.js";
import { MemoryFile } from "./wasi.js";

const base = new URL("../", import.meta.url);
const coglets = new Map(); // id -> {name, wall, subscriptions}
const waiting = new Map(); // action id -> coglet id
let core, runtime, timer;

const now = () => Math.floor((performance.timeOrigin + performance.now()) * 1000);
const post = (message) => self.postMessage(message);

function report(type, body = {}) {
  post({ type: "status", event: type, ...body });
  return fetch(new URL("report", base), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ runtime, type, ...body }),
  }).catch(() => {}); // The link is best effort. Coglets keep running offline.
}

async function storage(name) {
  if (!navigator.storage?.getDirectory) return { file: new MemoryFile(), durable: false };
  const root = await navigator.storage.getDirectory();
  const dir = await root.getDirectoryHandle("coglet-wal", { create: true });
  const handle = await dir.getFileHandle(name, { create: true });
  try {
    // Exclusive across tabs. This is the lock that cogletd takes on its WAL.
    return { file: await handle.createSyncAccessHandle(), durable: true };
  } catch (error) {
    if (error.name === "NoModificationAllowedError") {
      throw new Error("conflict: this coglet is already running in another tab");
    }
    throw error;
  }
}

async function launch({ launch }) {
  const id = launch.manifest.id;
  if (coglets.has(id)) throw new Error("conflict: coglet is already running here");
  const name = `${id.replace(/^coglet:/, "")}.wal`;
  if (!/^[0-9a-f]{64}\.wal$/.test(name)) throw new Error("invalid coglet id");
  const { file, durable } = await storage(name);
  const wal = core.wasi.mount(name, file);
  try {
    const status = core.command({ op: "open", coglet: id, wal, launch });
    const { budgets, subscriptions } = launch.manifest;
    coglets.set(id, { name, wall: budgets.wall_time_us, subscriptions });
    report("running", { coglet: id, durable, ...status });
    run(id);
  } catch (error) {
    core.wasi.unmount(name);
    throw error;
  }
}

function stop(id) {
  const coglet = coglets.get(id);
  if (!coglet) return;
  core.command({ op: "close", coglet: id });
  core.wasi.unmount(coglet.name);
  coglets.delete(id);
  report("stopped", { coglet: id });
}

/** Run steps until the queue is empty. */
function run(id) {
  for (;;) {
    // The page ends this Worker if a step overruns. Fuel makes that rare.
    post({ type: "step-begin", wall: coglets.get(id).wall });
    let result;
    try {
      result = core.command({ op: "step", coglet: id, now: now() });
    } finally {
      post({ type: "step-end" });
    }
    for (const action of result.actions) {
      waiting.set(action.id, id);
      post({ type: "action", action });
    }
    schedule(result.next_timer);
    if (!result.step) return;
    report("step", { coglet: id, step: result.step });
  }
}

function schedule(at) {
  if (at == null) return;
  clearTimeout(timer);
  timer = setTimeout(() => {
    for (const id of coglets.keys()) run(id);
  }, Math.max(0, (at - now()) / 1000) + 1);
}

const fromPage = {
  event({ kind, payload }) {
    const correlation_id = crypto.randomUUID().replaceAll("-", "");
    for (const [id, { subscriptions }] of coglets) {
      if (!subscriptions.includes(kind)) continue;
      try {
        core.command({ op: "deliver", coglet: id, kind, payload, correlation_id, now: now() });
      } catch (error) {
        report("refused", { coglet: id, error: error.message });
        continue;
      }
      run(id);
    }
  },
  outcome({ outcome }) {
    const id = waiting.get(outcome.id);
    if (!waiting.delete(outcome.id) || !coglets.has(id)) return;
    core.command({ op: "outcome", coglet: id, outcome, now: now() });
    run(id);
  },
  command({ request, reply }) {
    try {
      post({ type: "reply", reply, ok: core.command({ now: now(), ...request }) });
    } catch (error) {
      post({ type: "reply", reply, error: error.message });
    }
  },
};

const fromServer = {
  launch,
  stop: ({ coglet }) => stop(coglet),
};

async function start() {
  core = await loadCore(await WebAssembly.compileStreaming(fetch(new URL("core.wasm", base))));
  runtime = crypto.randomUUID();
  self.onmessage = ({ data }) => fromPage[data.type]?.(data);
  const link = new EventSource(new URL(`connect?runtime=${runtime}`, base));
  link.onmessage = async ({ data }) => {
    const message = JSON.parse(data);
    try {
      await fromServer[message.type]?.(message);
    } catch (error) {
      report("failed", { coglet: message.launch?.manifest.id ?? message.coglet, error: error.message });
    }
  };
  link.onopen = () => post({ type: "status", event: "connected", runtime });
  link.onerror = () => post({ type: "status", event: "disconnected", runtime });
}

start().catch((error) => post({ type: "status", event: "failed", error: String(error) }));
