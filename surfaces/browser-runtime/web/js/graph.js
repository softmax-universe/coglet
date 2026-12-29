// Runs a graph of coglets (crates/coglet-graph) in this browser, without Cogora: a
// fixed set of coglets that send each other messages, in a Worker of their own. The
// page brings their Wasm and answers what they ask for.

/** For one turn of the Worker, which can hold many steps with their own limits. */
const LONGEST_TURN = 30_000;
/** Includes fetching/compiling the core and opening the graph, before any poll. */
const LONGEST_STARTUP = 30_000;

/** What `call` may throw. `retryable` says that nothing happened. */
export class CallFailure extends Error {
  constructor(code, message = code, retryable = false) {
    super(message);
    Object.assign(this, { code, retryable });
  }
}

/**
 * Opening takes about a second, so a page may do it before it has a message.
 *
 * @param {object} graph
 * @param {ArrayBuffer|Uint8Array} graph.wasm shared by all members
 * @param {{path: string, files: object, may: string[], knows: string[]}[]} graph.members
 *   as in `coglet_graph::Member`; `files` are JSON values by their name in /code
 */
export function openGraph({ wasm, members }) {
  const worker = new Worker(new URL("./graph-worker.js", import.meta.url), { type: "module", name: "coglet-graph" });
  let turn, startup, removeAbort, ended = false, used = false, call = () => { throw new CallFailure("unavailable"); };
  const { promise, resolve, reject } = Promise.withResolvers();
  promise.catch(() => {}); // Whoever calls `run` hears of it.
  const end = (settle, value) => {
    if (ended) return;
    ended = true;
    clearTimeout(startup);
    clearTimeout(turn);
    removeAbort?.();
    worker.onmessage = worker.onerror = null;
    worker.terminate();
    settle(value);
  };
  const answer = async ({ call: number, capability, request, from }) => {
    let result, failure;
    try {
      result = await call(capability, request, from) ?? null;
    } catch (error) {
      const { code, message, retryable } = error instanceof CallFailure ? error
        : new CallFailure("internal", "the call failed");
      failure = { code, message, retryable };
    }
    if (ended) return; // Calls remain the page's to cancel.
    worker.postMessage({ answer: { call: number, result, failure } });
  };
  worker.onerror = (event) => {
    if (!ended) end(reject, new Error(event.message || "the graph can't start"));
  };
  worker.onmessage = ({ data }) => {
    if (ended) return;
    if (data.opened) clearTimeout(startup);
    if (data.begin) turn = setTimeout(() => end(reject, new Error("a coglet took too long")), LONGEST_TURN);
    if (data.end) clearTimeout(turn);
    if (data.call) answer(data.call);
    if (data.message) end(resolve, data.message);
    if (data.error) end(reject, new Error(data.error));
  };
  startup = setTimeout(() => end(reject, new Error("the graph took too long to start")), LONGEST_STARTUP);
  worker.postMessage({ open: { wasm, members } });
  return {
    /**
     * Sends one message to a member and resolves to the first one that a member sends
     * back, `{from, kind, body}`. The graph ends with that, and nothing of it is kept.
     *
     * @param {{to: string, kind: string, body: object}} message
     * @param {(capability: string, request: object, from: string) => Promise<object>} answers
     *   answers a member, or throws a CallFailure. What is not in its `may` never comes here
     * @param {AbortSignal} [signal] ends the graph at once. Calls under way are the page's to end
     */
    async run(message, answers, signal) {
      if (used) throw new Error("a graph runs once");
      used = true;
      const abort = () => end(reject, signal.reason);
      if (!ended) {
        removeAbort = () => signal?.removeEventListener("abort", abort);
        signal?.addEventListener("abort", abort);
        if (signal?.aborted) abort();
      }
      if (!ended) {
        call = answers;
        worker.postMessage({ send: message });
      }
      try {
        return await promise;
      } finally {
        signal?.removeEventListener("abort", abort);
      }
    },
    close: () => end(reject, new Error("closed")),
  };
}
