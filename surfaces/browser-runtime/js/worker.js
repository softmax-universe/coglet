// The browser runtime. One Worker hosts many coglets and holds the server link,
// so a busy page cannot stall them and page code never touches their state.
import { loadCore } from "./core.js";
import { forgetDevice, keepLinked } from "./router.js";
import { MemoryFile } from "./wasi.js";

const base = new URL("../", import.meta.url);
const coglets = new Map(); // id -> {name, wall, subscriptions}
const waiting = new Map(); // action id -> coglet id
const signedOut = new AbortController();
let core, runtime, session, timer;
let patience = 5; // Tries, 100 ms apart, for a journal that is in use.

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

/** Each user's journals stay apart, also when two people share a browser. */
async function userDirectory(root) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(session.user));
  const name = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  const all = await root.getDirectoryHandle("coglet-wal", { create: true });
  return all.getDirectoryHandle(name, { create: true });
}

async function storage(name) {
  if (!navigator.storage?.getDirectory) return { file: new MemoryFile(), durable: false };
  const root = await navigator.storage.getDirectory();
  const dir = await userDirectory(root);
  const handle = await dir.getFileHandle(name, { create: true });
  try {
    // Exclusive across tabs. This is the lock that cogletd takes on its WAL.
    return { file: await exclusive(handle), durable: true };
  } catch (error) {
    if (error.name === "NoModificationAllowedError") {
      throw new Error("conflict: this coglet is already running in another tab");
    }
    throw error;
  }
}

/**
 * Open a journal for this Worker alone. After a forced restart, wait for the
 * old Worker: browsers may let running Wasm go on for seconds after terminate.
 */
async function exclusive(handle) {
  for (let tries = 0; ; tries++) {
    try {
      return await handle.createSyncAccessHandle();
    } catch (error) {
      if (error.name !== "NoModificationAllowedError" || tries >= patience) throw error;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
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
    post({ type: "step-begin", coglet: id, wall: coglets.get(id).wall });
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

/** Ask the server who is signed in. Null means nobody. */
async function signedIn() {
  const response = await fetch(new URL("session", base));
  if (response.status === 401) return null;
  if (!response.ok) throw new Error(`session: ${response.status}`);
  return response.json();
}

async function invite(device) {
  const response = await fetch(new URL("enroll", base), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ device }),
  });
  if (response.ok) return (await response.json()).invite;
  const error = new Error(`enroll: ${response.status}`);
  error.signedOut = response.status === 401;
  throw error;
}

async function signOut() {
  signedOut.abort();
  for (const id of [...coglets.keys()]) stop(id);
  // The router revokes this device key for good, so the next sign-in needs a
  // new one.
  await forgetDevice(session.user);
  await fetch(new URL("sign-out", base), { method: "POST" });
}

async function start({ runtime: id, ended }) {
  runtime = id;
  if (ended.length) patience = 50;
  const early = [];
  self.onmessage = ({ data }) => early.push(data);
  session = await signedIn();
  if (!session) return post({ type: "status", event: "signed-out" });
  core = await loadCore(await WebAssembly.compileStreaming(fetch(new URL("core.wasm", base))));

  const query = new URLSearchParams({ runtime, ended: ended.join() });
  const link = new EventSource(new URL(`connect?${query}`, base));
  signedOut.signal.addEventListener("abort", () => link.close());
  link.onmessage = async ({ data }) => {
    const message = JSON.parse(data);
    try {
      await fromServer[message.type]?.(message);
    } catch (error) {
      report("failed", { coglet: message.launch?.manifest.id ?? message.coglet, error: error.message });
    }
  };
  link.onopen = () => post({ type: "status", event: "connected", runtime, user: session.user });
  link.onerror = () => post({ type: "status", event: "disconnected", runtime });

  const handle = (data) => data.type === "sign-out"
    ? signOut().then(() => post({ type: "status", event: "signed-out" }))
    : fromPage[data.type]?.(data);
  self.onmessage = ({ data }) => handle(data);
  early.forEach(handle);

  if (session.router) {
    await keepLinked({ ...session, invite }, (event, detail) => report(event, detail), signedOut.signal);
  }
}

const failed = (error) => {
  if (signedOut.signal.aborted) return;
  post({ type: "status", event: error.signedOut ? "signed-out" : "failed", error: String(error) });
};
self.onmessage = ({ data }) => start(data).catch(failed);
