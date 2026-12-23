// The browser runtime. One Worker hosts many coglets and holds the connection
// to Cogora, so a busy page cannot stall them and page code never touches their
// state. Everything here lasts as long as that connection.
import { loadCore } from "./core.js";
import { MemoryFile } from "./wasi.js";

const SOCKET = new URL("/v1/runtimes/ws", import.meta.url);
SOCKET.protocol = SOCKET.protocol.replace("http", "ws");
const LONGEST_WAIT = 30_000; // Between two tries to connect.
const LONGEST_TIMER = 2 ** 31 - 1; // A longer one would fire at once.

const coglets = new Map(); // id -> {name, wall, subscriptions, timer}
const waiting = new Map(); // page action id -> coglet id
let core, socket;

const now = () => Math.floor((performance.timeOrigin + performance.now()) * 1000);
const post = (message) => self.postMessage(message);
const status = (event, detail = {}) => post({ type: "status", event, ...detail });
const send = (frame) => socket.send(JSON.stringify(frame));

function launch({ coglet_id: id, path, launch }) {
  const name = `${id.replace(/^coglet:/, "")}.wal`;
  const wal = core.wasi.mount(name, new MemoryFile());
  try {
    core.command({ op: "open", coglet: id, wal, launch });
  } catch (error) {
    core.wasi.unmount(name);
    throw error;
  }
  const { budgets, subscriptions } = launch.manifest;
  coglets.set(id, { name, wall: budgets.wall_time_us, subscriptions });
  status("launched", { coglet: id, path });
}

function stop(id) {
  const coglet = coglets.get(id);
  if (!coglet) return;
  clearTimeout(coglet.timer);
  coglets.delete(id);
  for (const [action, owner] of waiting) if (owner === id) waiting.delete(action);
  core.command({ op: "close", coglet: id });
  core.wasi.unmount(coglet.name);
}

/** Run steps until the queue is empty. Reports each before anything else. */
function run(id) {
  while (coglets.has(id)) {
    const coglet = coglets.get(id);
    // The page ends this Worker if a step overruns. Fuel makes that rare.
    post({ type: "step-begin", coglet: id, wall: coglet.wall });
    let result;
    try {
      result = core.command({ op: "step", coglet: id, now: now() });
    } catch (error) {
      send({ type: "stepped", coglet_id: id, fault: error.message });
      status("fault", { coglet: id, error: error.message });
      return stop(id);
    } finally {
      post({ type: "step-end" });
    }
    const { step, actions, next_timer } = result;
    clearTimeout(coglet.timer);
    if (next_timer != null) {
      const wait = Math.max(0, (next_timer - now()) / 1000) + 1;
      coglet.timer = setTimeout(() => run(id), Math.min(wait, LONGEST_TIMER));
    }
    if (step) {
      const compute = step.usage.compute;
      if (step.status !== "committed") {
        const fault = step.failure?.error?.message ?? step.status;
        send({ type: "stepped", coglet_id: id, compute, fault });
        status("fault", { coglet: id, step, error: fault });
        return stop(id);
      }
      const remote = actions.filter((a) => !a.capability.startsWith("page."));
      send({
        type: "stepped", coglet_id: id, compute,
        actions: remote.map(({ id, capability, args, correlation_id }) => ({ id, capability, args, correlation_id })),
      });
      status("step", { coglet: id, step });
    }
    for (const action of actions) {
      if (!action.capability.startsWith("page.")) continue;
      waiting.set(action.id, id);
      post({ type: "action", action });
    }
    if (!step) return;
  }
}

/** What Cogora can ask for. A throw becomes the call's error. */
const calls = {
  launch,
  step({ coglet_id: id, input: { event, outcome } }) {
    if (!coglets.has(id)) throw new Error("the coglet does not run here");
    if (event) core.command({ op: "deliver", coglet: id, now: now(), ...event });
    else core.command({ op: "outcome", coglet: id, now: now(), outcome });
    run(id);
  },
  stop({ coglet_id: id }) {
    stop(id);
    status("stopped", { coglet: id });
  },
};

const fromCogora = {
  registered: ({ runtime_id, path, owner }) => status("connected", { runtime: runtime_id, path, owner }),
  error: ({ message }) => status("refused", { error: message }),
  call({ call, op, ...request }) {
    try {
      if (!Object.hasOwn(calls, op)) throw new Error(`unknown call ${op}`);
      calls[op](request);
      send({ type: "reply", call, ok: {} });
    } catch (error) {
      status("refused", { coglet: request.coglet_id, error: error.message });
      send({ type: "reply", call, error: error.message });
    }
  },
};

const fromPage = {
  event({ kind, payload }) {
    const correlation_id = crypto.randomUUID().replaceAll("-", "");
    for (const [id, { subscriptions }] of [...coglets]) {
      if (!subscriptions.includes(kind)) continue;
      try {
        core.command({ op: "deliver", coglet: id, kind, payload, correlation_id, now: now() });
      } catch (error) {
        status("refused", { coglet: id, error: error.message });
        continue;
      }
      run(id);
    }
  },
  outcome({ outcome }) {
    const id = waiting.get(outcome.id);
    if (!waiting.delete(outcome.id)) return;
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

/** One connection, from register to close. Resolves to whether it registered. */
function connection() {
  return new Promise((resolve) => {
    let registered = false;
    socket = new WebSocket(SOCKET);
    socket.onopen = () => send({
      type: "register", compute_mode: "browser-block-fuel-v1", namespaces: ["page"],
    });
    socket.onmessage = ({ data }) => {
      const message = JSON.parse(data);
      registered ||= message.type === "registered";
      fromCogora[message.type]?.(message);
    };
    socket.onclose = () => {
      // Cogora has forgotten these coglets, so nobody could reach them.
      for (const id of [...coglets.keys()]) stop(id);
      status("disconnected");
      resolve(registered);
    };
  });
}

/** A failed WebSocket does not say why, so ask over HTTP. */
async function signedIn() {
  const options = { redirect: "manual", cache: "no-store" };
  const response = await fetch(new URL("/v1/runtimes", SOCKET.href.replace("ws", "http")), options);
  return response.status !== 401 && response.type !== "opaqueredirect";
}

async function start() {
  const early = [];
  self.onmessage = ({ data }) => early.push(data);
  core = await loadCore(await WebAssembly.compileStreaming(fetch(new URL("../core.wasm", import.meta.url))),
    (error) => post({ type: "broken", error: String(error) }));
  self.onmessage = ({ data }) => fromPage[data.type]?.(data);
  early.forEach((data) => fromPage[data.type]?.(data));
  for (let wait = 1000; ; wait = Math.min(2 * wait, LONGEST_WAIT)) {
    if (await connection()) wait = 1000;
    else if (!await signedIn().catch(() => true)) return status("signed-out");
    await new Promise((resolve) => setTimeout(resolve, wait * (0.5 + Math.random() / 2)));
  }
}
start().catch((error) => status("failed", { error: String(error) }));
