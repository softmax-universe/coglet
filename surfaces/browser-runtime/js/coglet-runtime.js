// The one file a page includes:
//
//   <script type="module" src="https://SERVER/js/coglet-runtime.js"></script>
//
// It starts a Worker, connects it to the server that served this file, and acts
// as the page's adapter. A coglet can reach only elements the page marked:
//
//   <button data-coglet-click="add">   sends page.click {target: "add"}
//   <p data-coglet-output="output">    accepts page.render {target: "output"}
const listeners = new Set();
const replies = new Map();
let nextReply = 0;

function startWorker() {
  // A Worker script must be same-origin, but an imported module need not be.
  const source = `import ${JSON.stringify(new URL("./worker.js", import.meta.url).href)};`;
  const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  return new Worker(url, { type: "module", name: "coglet-runtime" });
}

const worker = startWorker();
let overrun;

function notify(event) {
  for (const listener of listeners) listener(event);
}

function render({ target, text }) {
  const element = [...document.querySelectorAll("[data-coglet-output]")]
    .find((e) => e.dataset.cogletOutput === target);
  if (!element) return { status: "failed", error: { code: "not_found", message: "no such output", retryable: false } };
  element.textContent = text; // Never HTML: coglet output is not page code.
  return { status: "succeeded", result: {} };
}

const handlers = {
  action({ action }) {
    const done = action.capability === "page.render"
      ? render(action.args)
      : { status: "failed", error: { code: "permission_denied", message: "not offered", retryable: false } };
    worker.postMessage({
      type: "outcome",
      outcome: { id: action.id, correlation_id: action.correlation_id, ...done },
    });
  },
  "step-begin"({ wall }) {
    overrun = setTimeout(() => {
      worker.terminate();
      notify({ event: "terminated", error: "a coglet step overran its wall time" });
    }, wall / 1000 + 1000);
  },
  "step-end"() { clearTimeout(overrun); },
  reply({ reply, ok, error }) {
    const { resolve, reject } = replies.get(reply);
    replies.delete(reply);
    if (error) reject(new Error(error)); else resolve(ok);
  },
  status: notify,
};
worker.onmessage = ({ data }) => handlers[data.type]?.(data);

document.addEventListener("click", (event) => {
  const source = event.target.closest?.("[data-coglet-click]");
  if (source) emit("page.click", { target: source.dataset.cogletClick });
});

/** Send one page event to every coglet subscribed to it. */
export function emit(kind, payload) {
  worker.postMessage({ type: "event", kind, payload });
}
/** Watch runtime status. Returns a function that stops watching. */
export function watch(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
/** Inspect a hosted coglet: status, read or trace. For development. */
export function inspect(op, coglet, extra = {}) {
  return new Promise((resolve, reject) => {
    const reply = nextReply++;
    replies.set(reply, { resolve, reject });
    worker.postMessage({ type: "command", reply, request: { ...extra, op, coglet } });
  });
}
