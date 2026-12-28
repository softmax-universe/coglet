// The two ways a Worker connects to Cogora. Both send `register` first, call
// `frame` with each frame from Cogora and `closed` once at the end, with "signed-out"
// if that is known to be why and else "lost", and return a function that sends a frame.
// Its `end` gives the connection up.

/** For a page of Cogora's host. */
export function openSocket(cogora, register, { frame, closed }) {
  const url = new URL("/v1/runtimes/ws", cogora);
  url.protocol = url.protocol.replace("http", "ws");
  const socket = new WebSocket(url);
  const send = (message) => socket.send(JSON.stringify(message));
  let over = false;
  // One that is dead already takes its time to close.
  send.end = () => { if (!over) { over = true; socket.close(); closed("lost"); } };
  socket.onopen = () => send(register);
  socket.onmessage = ({ data }) => { if (!over) frame(JSON.parse(data)); };
  socket.onclose = send.end;
  return send;
}

const LARGEST_LIST = 256 * 1024; // Characters. A longer frame goes alone.
const SILENCE = 45_000; // Cogora pings every 15 s.
// Include the batch being posted, until Cogora takes it. These are local limits,
// not wire limits: exhausting one gives up the whole connection, never a result.
const QUEUED_FRAMES = 1024;
const QUEUED_BYTES = 4 * 1024 * 1024; // UTF-8 serialized frames.
const OVERLOAD = 15_000; // Pings must not keep a busy writer alive forever.

/** Whether an answer to `redirect: "manual"` is Cogora's or Cloudflare Access's for nobody. */
export const signedOut = (response) => response.status === 401 || response.type === "opaqueredirect";

/** For a page of an extension. Chrome leaves the sign-in out of its WebSockets, but
 *  not out of its requests to hosts it has a permission for. So a response that
 *  stays open brings Cogora's frames, and one request after the other takes ours. */
export function openStream(cogora, register, { frame, closed }) {
  const gone = new AbortController();
  const waiting = [];
  let id, sending = false, silence;
  const end = (reason = "lost") => {
    if (gone.signal.aborted) return;
    clearTimeout(silence);
    gone.abort();
    closed(reason);
  };
  const post = async (path, body) => {
    const response = await fetch(new URL(path, cogora), {
      method: "POST", headers: { "content-type": "application/json" }, body,
      credentials: "include", redirect: "manual", cache: "no-store", signal: gone.signal,
    });
    if (signedOut(response)) end("signed-out");
    return response;
  };

  /** Sends what waits, and an empty list if nothing does. */
  async function flush() {
    if (sending) return; // It takes what was added.
    sending = true;
    await null; // The frames of one step go together.
    do {
      const list = waiting.splice(0, 1);
      for (let size = list[0]?.length; waiting.length && (size += waiting[0].length) < LARGEST_LIST;) {
        list.push(waiting.shift());
      }
      const body = new Blob(["[", list.join(), "]"]);
      let taken;
      // Cogora answers 503 when it is busy, before it looks at the list.
      while ((taken = await post(`/v1/runtimes/${id}/frames`, body)).status === 503) {
        await new Promise((resolve) => setTimeout(resolve, 1000));
      }
      if (!taken.ok) throw new Error("not taken");
    } while (waiting.length);
    sending = false;
  }

  async function listen() {
    const response = await post("/v1/runtimes/stream", JSON.stringify(register));
    if (!response.ok) {
      const { error, code } = await response.json().catch(() => ({}));
      if (error && !signedOut(response)) frame({ type: "error", message: error, code });
      return;
    }
    const heard = () => { clearTimeout(silence); silence = setTimeout(end, SILENCE, "lost"); };
    let text = "";
    heard();
    const events = response.body.pipeThrough(new TextDecoderStream()).getReader();
    for (let chunk; { value: chunk } = await events.read(), chunk !== undefined;) {
      heard();
      // An event ends with an empty line, which may come in two pieces.
      let from = Math.max(0, text.length - 1), stop;
      text += chunk;
      while ((stop = text.indexOf("\n\n", from)) >= 0) {
        const message = JSON.parse(text.slice("data: ".length, stop));
        text = text.slice(stop + 2);
        from = 0;
        if (message.type === "registered") id = message.runtime_id;
        if (message.type === "ping") flush().catch(() => end()); else frame(message);
      }
    }
  }
  listen().catch(() => {}).then(() => end());
  const send = (message) => {
    waiting.push(JSON.stringify(message));
    flush().catch(() => end());
  };
  send.end = () => end();
  return send;
}
