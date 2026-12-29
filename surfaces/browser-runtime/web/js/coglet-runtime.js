// The one file a page of Cogora's host includes:
//
//   <script type="module" src="/runtime/js/coglet-runtime.js"></script>
//
// It starts a Worker, registers it with Cogora as a runtime of the signed-in
// user, and acts as the page's adapter. A coglet can reach only elements that
// the page marked:
//
//   <button data-coglet-click="add">    sends page.click {target: "add"}
//   <form data-coglet-submit="say">     sends page.submit {target: "say", text},
//                                       with the value of its first field
//   <p data-coglet-output="chat">       accepts page.render {target: "chat", text}
//
// A page of the Softmax extension has a copy of these files and names Cogora:
//
//   <meta name="cogora" content="https://cogora.nexus.softmax.com">
//   <meta name="coglets" content="babybear.wasm">
//
// The second one lists the coglets in its package. Cogora can launch nothing else there.
const named = document.querySelector("meta[name=cogora]")?.content;
/** Where Cogora is. */
export const cogora = new URL(named ?? "/", import.meta.url);

const listeners = new Set();
const replies = new Map();
let nextReply = 0;
let worker, overrun, connected; // the event, while it is true
let retry, wait = 1000; // Until a Worker that did not load is started again.
let reportingEnabled = false, forgetPage = () => {};
let pageSession; // Only a live server instruction permits reports.

function run() {
  const url = new URL("./worker.js", import.meta.url);
  if (named) url.searchParams.set("cogora", named);
  const packaged = document.querySelector("meta[name=coglets]")?.content.split(/\s+/).filter(Boolean) ?? [];
  for (const name of packaged) url.searchParams.append("coglet", new URL(name, document.baseURI));
  const mine = worker = new Worker(url, { type: "module", name: "coglet-runtime" });
  mine.onmessage = ({ data }) => {
    wait = 1000;
    if (mine === worker) handlers[data.type]?.(data);
  };
  mine.onerror = (event) => {
    // An ErrorEvent is an error that a running Worker did not catch. A Worker
    // whose script, or one that it imports, cannot be fetched fires a plain Event.
    if (event instanceof ErrorEvent || mine !== worker) return;
    console.warn("The coglet runtime could not load its Worker and tries again");
    mine.terminate();
    retry = setTimeout(() => {
      forget("the runtime did not load");
      run();
    }, wait * (0.5 + Math.random() / 2));
    wait = Math.min(2 * wait, 30_000);
  };
}

/** What was asked of a Worker that is gone gets no answer. */
function forget(why) {
  for (const { reject } of replies.values()) reject(new Error(why));
  replies.clear();
}

/** The only way to stop Wasm from outside. It ends the connection and with it
 *  every coglet here. The new Worker registers as a new runtime. */
function restart(detail) {
  clearTimeout(overrun);
  clearTimeout(retry);
  wait = 1000;
  pageReporting();
  worker.terminate();
  forget("the runtime restarted");
  notify({ event: "terminated", ...detail });
  run();
}

function notify(event) {
  if (event.event === "connected") connected = event;
  else if (event.event === "disconnected" || event.event === "terminated") connected = undefined;
  for (const listener of [...listeners]) listener(event);
}

function render({ target, text }) {
  const element = [...document.querySelectorAll("[data-coglet-output]")]
    .find((e) => e.dataset.cogletOutput === target);
  if (!element) return { status: "failed", error: { code: "not_found", message: "no such output", retryable: false } };
  element.textContent = text; // Never HTML: coglet output is not page code.
  return { status: "succeeded", result: {} };
}

function pageReporting(session) {
  if (!session && !pageSession) return;
  forgetPage();
  // The Worker may receive authorization before Connect calls reportPage().
  // Keep the live interval, but collect nothing until reporting is initialized.
  pageSession = session;
  if (reportingEnabled) parent.postMessage({ cogent: "page?", session }, "*");
}
const handlers = {
  "page-reporting": ({ session }) => pageReporting(session),
  action({ action }) {
    const done = action.capability === "page.render"
      ? render(action.args)
      : { status: "failed", error: { code: "permission_denied", message: "not offered", retryable: false } };
    worker.postMessage({
      type: "outcome",
      outcome: { id: action.id, correlation_id: action.correlation_id, ...done },
    });
  },
  "step-begin"({ coglet, wall }) {
    clearTimeout(overrun);
    const end = () => restart({ coglet, error: "a step overran its wall time" });
    // If this page was busy, the end of the step may be waiting to be read.
    overrun = setTimeout(() => { overrun = setTimeout(end, 250); }, wall / 1000 + 1000);
  },
  "step-end"() { clearTimeout(overrun); },
  broken: ({ error }) => restart({ error }),
  reply({ reply, ok, error }) {
    const { resolve, reject } = replies.get(reply);
    replies.delete(reply);
    if (error) reject(new Error(error)); else resolve(ok);
  },
  status: notify,
};
run();

document.addEventListener("click", (event) => {
  const source = event.target.closest?.("[data-coglet-click]");
  if (source) emit("page.click", { target: source.dataset.cogletClick });
});
document.addEventListener("submit", (event) => {
  const form = event.target.closest?.("[data-coglet-submit]");
  if (!form) return;
  event.preventDefault();
  emit("page.submit", { target: form.dataset.cogletSubmit, text: form.elements[0].value });
});

/** Look whether Cogora still knows this runtime, and connect again if not. */
export function check() { worker.postMessage({ type: "check" }); }
document.addEventListener("visibilitychange", () => { if (!document.hidden) check(); });
// The connection of the last network is dead, but nobody says so.
addEventListener("online", () => worker.postMessage({ type: "renew" }));

/** Register again, with the session that the browser has now. */
export function reconnect() { restart({}); }

/** For the frame of js/connect.js: tells Cogora which page is around it (ADR-0079). */
export function reportPage() {
  reportingEnabled = true;
  const agent = navigator.userAgent;
  const browser = [["Edg/", "edge"], ["OPR/", "opera"], ["Firefox/", "firefox"], ["Chrome/", "chrome"], ["Safari/", "safari"]]
    .find(([mark]) => agent.includes(mark))?.[1] ?? "other";
  // An iPad calls itself a Mac too, but has a touch screen.
  const platform = agent.includes("Macintosh") && !(navigator.maxTouchPoints > 1) ? "mac" : "other";
  let said, site;
  forgetPage = () => { said = site = undefined; };
  const tell = () => {
    if (!pageSession || !said || said.session !== pageSession) return;
    const { visible, focused, focused_at, name, icon } = said;
    const around = {
      site, name, icon, focused, focused_at, browser, platform,
      // The browser hides a frame with its tab, whatever the page says.
      visible: visible && !document.hidden,
    };
    worker.postMessage({ type: "page", page: around, session: pageSession });
  };
  addEventListener("message", ({ source, origin, data }) => {
    if (source !== parent || data?.cogent !== "page" || !pageSession || data.session !== pageSession || origin === "null") return;
    site = origin; // From the browser, not from the message.
    said = {
      session: pageSession,
      visible: data.visible === true,
      focused: data.focused === true,
      focused_at: Date.now() - (Number(data.focused_ms) || 0),
      name: typeof data.name === "string" ? data.name.slice(0, 64) : undefined,
      icon: typeof data.icon === "string" && data.icon.length <= 10924 ? data.icon : undefined,
    };
    tell();
  });
  document.addEventListener("visibilitychange", tell);
  // Recover an early server instruction only after the reply handler is ready.
  // Initializing without a live instruction never requests parent metadata.
  if (pageSession) pageReporting(pageSession);
}

/** Send one page event to every coglet subscribed to it. */
export function emit(kind, payload) {
  worker.postMessage({ type: "event", kind, payload });
}
/** Watch runtime status, from "connected" if it is. Returns a function that stops watching. */
export function watch(listener) {
  listeners.add(listener);
  const already = connected;
  if (already) queueMicrotask(() => listeners.has(listener) && listener(already));
  return () => listeners.delete(listener);
}
/** Drive or inspect a hosted coglet without Cogora. For development. */
export function inspect(op, coglet, extra = {}) {
  return new Promise((resolve, reject) => {
    const reply = nextReply++;
    replies.set(reply, { resolve, reject });
    worker.postMessage({ type: "command", reply, request: { ...extra, op, coglet } });
  });
}
