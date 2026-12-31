// The two ways a Worker connects to Cogora. Both send `register` first, call
// `frame` with each frame from Cogora and `closed` once at the end, with "signed-out"
// if that is known to be why and else "lost", and return a function that sends a frame.
// Its `end` gives the connection up.

const ESTABLISH = 15_000; // Opening the socket or receiving stream registration headers.
const SILENCE = 45_000; // Cogora pings every 15 s.
const ANSWER = 15_000; // For the question after a silent socket.

/** For a page of Cogora's host. */
export function openSocket(cogora, register, { frame, closed }) {
  const url = new URL("/v1/runtimes/ws", cogora);
  url.protocol = url.protocol.replace("http", "ws");
  const socket = new WebSocket(url);
  const send = (message) => {
    if (!gone.signal.aborted) socket.send(JSON.stringify(message));
  };
  const gone = new AbortController();
  let id, silence, probe;
  const cancelProbe = () => { probe?.abort(); probe = undefined; };
  // One that is dead already takes its time to close.
  const end = () => {
    if (gone.signal.aborted) return;
    clearTimeout(silence);
    cancelProbe();
    gone.abort();
    socket.close();
    closed("lost");
  };
  const heard = () => {
    if (gone.signal.aborted) return;
    clearTimeout(silence);
    cancelProbe(); // A frame supersedes both the question and its continuation.
    silence = setTimeout(() => quiet().catch(() => {}), SILENCE);
  };
  /** A healthy socket can stay silent, as a script does not see its pings. So ask
   *  Cogora whether it still knows the runtime. No answer in time ends it too. */
  async function quiet() {
    if (!id) return end();
    const question = probe = new AbortController();
    silence = setTimeout(end, ANSWER);
    const response = await fetch(new URL("/v1/runtimes", cogora), {
      credentials: "include", redirect: "manual", cache: "no-store", signal: question.signal,
    });
    if (question.signal.aborted) return;
    // A redirect to sign in does not say that Cogora gave the runtime up.
    if (response.status === 401) return end();
    if (response.ok) {
      const { runtimes } = await response.json();
      if (question.signal.aborted) return;
      if (!runtimes.some(({ runtime_id }) => runtime_id === id)) return end();
    }
    heard();
  }
  send.end = end;
  silence = setTimeout(end, ESTABLISH);
  socket.onopen = () => {
    if (gone.signal.aborted) return;
    heard();
    send(register);
  };
  socket.onmessage = ({ data }) => {
    if (gone.signal.aborted) return;
    heard();
    const message = JSON.parse(data);
    if (message.type === "registered") id = message.runtime_id;
    frame(message);
  };
  socket.onclose = end;
  return send;
}

const LARGEST_LIST = 256 * 1024; // Characters. A longer frame goes alone.
// Include the batch being posted, until Cogora takes it. These are local limits,
// not wire limits: exhausting one gives up the whole connection, never a result.
const QUEUED_FRAMES = 1024;
const QUEUED_BYTES = 4 * 1024 * 1024; // UTF-8 serialized frames.
const WRITE = 15_000; // One batch, including 503 retries; independent of inbound pings.
// Local per-event budget, including `data: ` and the terminating empty line.
const EVENT_BYTES = 4 * 1024 * 1024;

/** Whether an answer to `redirect: "manual"` is Cogora's or Cloudflare Access's for nobody. */
export const signedOut = (response) => response.status === 401 || response.type === "opaqueredirect";

/** For a page of an extension. Chrome leaves the sign-in out of its WebSockets, but
 *  not out of its requests to hosts it has a permission for. So a response that
 *  stays open brings Cogora's frames, and one request after the other takes ours. */
export function openStream(cogora, register, { frame, closed }) {
  const gone = new AbortController();
  const waiting = [];
  let id, sending = false, silence, overload, retry, wakeRetry;
  let queuedFrames = 0, queuedBytes = 0;
  const encoder = new TextEncoder();
  const end = (reason = "lost") => {
    if (gone.signal.aborted) return;
    clearTimeout(silence);
    clearTimeout(overload);
    clearTimeout(retry);
    wakeRetry?.();
    wakeRetry = undefined;
    waiting.length = 0;
    queuedFrames = queuedBytes = 0;
    gone.abort();
    closed(reason);
  };
  const post = async (path, body) => {
    if (gone.signal.aborted) throw new Error("connection ended");
    const response = await fetch(new URL(path, cogora), {
      method: "POST", headers: { "content-type": "application/json" }, body,
      credentials: "include", redirect: "manual", cache: "no-store", signal: gone.signal,
    });
    if (gone.signal.aborted) throw new Error("connection ended");
    if (signedOut(response)) end("signed-out");
    return response;
  };

  /** Sends what waits, and an empty list if nothing does. */
  async function flush() {
    if (gone.signal.aborted || sending) return; // It takes what was added.
    sending = true;
    await null; // The frames of one step go together.
    if (gone.signal.aborted) return;
    do {
      const list = waiting.splice(0, 1);
      for (let size = list[0]?.length; waiting.length && (size += waiting[0].length) < LARGEST_LIST;) {
        list.push(waiting.shift());
      }
      const body = new Blob(["[", list.join(), "]"]);
      const bytes = list.reduce((sum, text) => sum + encoder.encode(text).byteLength, 0);
      const count = list.length;
      list.length = 0; // Only the bounded Blob is retained during the write.
      let taken;
      overload = setTimeout(end, WRITE, "lost");
      // Cogora answers 503 when it is busy, before it looks at the list.
      // Keep the original deadline across retries, including a held response.
      while (true) {
        taken = await post(`/v1/runtimes/${id}/frames`, body);
        if (gone.signal.aborted) return;
        if (taken.status !== 503) break;
        await new Promise((resolve) => {
          wakeRetry = resolve;
          retry = setTimeout(resolve, 1000);
        });
        wakeRetry = undefined;
        if (gone.signal.aborted) return;
      }
      if (!taken.ok) throw new Error("not taken");
      clearTimeout(overload);
      overload = undefined;
      queuedFrames -= count;
      queuedBytes -= bytes;
    } while (waiting.length);
    sending = false;
  }

  async function listen() {
    const response = await post("/v1/runtimes/stream", JSON.stringify(register));
    if (gone.signal.aborted) return;
    if (!response.ok) {
      const { error, code } = await response.json().catch(() => ({}));
      if (gone.signal.aborted) return;
      if (error && !signedOut(response)) frame({ type: "error", message: error, code });
      return;
    }
    const heard = () => { clearTimeout(silence); silence = setTimeout(end, SILENCE, "lost"); };
    let text = "", bytes = 0, newline = false;
    const decoder = new TextDecoder();
    heard();
    const events = response.body.getReader();
    for (let chunk; { value: chunk } = await events.read(), chunk !== undefined;) {
      if (gone.signal.aborted) return;
      heard();
      // Scan wire bytes before decoding/retaining any segment. Count each event
      // separately, even in a large chunk; LF cannot occur inside UTF-8 characters.
      let from = 0;
      for (let i = 0; i < chunk.length; i++) {
        const complete = newline && chunk[i] === 10;
        newline = chunk[i] === 10;
        if (bytes + i + 1 - from > EVENT_BYTES) return end();
        if (!complete) continue;
        text += decoder.decode(chunk.subarray(from, i + 1), { stream: true });
        text += decoder.decode();
        const message = JSON.parse(text.slice("data: ".length, -2));
        text = "";
        bytes = 0;
        newline = false;
        from = i + 1;
        if (message.type === "registered") id = message.runtime_id;
        if (message.type === "ping") flush().catch(() => end()); else frame(message);
        if (gone.signal.aborted) return;
      }
      bytes += chunk.length - from;
      text += decoder.decode(chunk.subarray(from), { stream: true });
    }
  }
  silence = setTimeout(end, ESTABLISH, "lost");
  listen().catch(() => {}).then(() => end());
  const send = (message) => {
    if (gone.signal.aborted) return;
    const text = JSON.stringify(message);
    const bytes = encoder.encode(text).byteLength;
    if (queuedFrames + 1 > QUEUED_FRAMES || queuedBytes + bytes > QUEUED_BYTES) {
      end();
      return;
    }
    waiting.push(text);
    queuedFrames++;
    queuedBytes += bytes;
    flush().catch(() => end());
  };
  send.end = () => end();
  return send;
}
