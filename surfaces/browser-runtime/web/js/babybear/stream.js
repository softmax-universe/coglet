// Speech to text while somebody still talks: the sound goes to Cogora in short parts,
// and each is answered with the text so far. So the text is there about when they stop.
// Cogora has it transcribed by the provider that the cogent's model comes from.
import { cogora } from "../coglet-runtime.js";

const HEAR = new URL("/v1/runtimes/hear", cogora);
/** Bytes in a second of sound, which is also the most that one part may have. */
const SECOND = 32_000;
/** The longest talk, in bytes. Cogora takes two minutes. */
const LONGEST = 110 * SECOND;
/** Parts on their way at once. With more, the next ones only get longer. */
const AT_ONCE = 4;
/** Louder than this somebody makes a sound, and the room does not. */
const LOUD = 500;
/** Milliseconds that the microphone and the sound's first piece may take. */
const PATIENCE = 2000;
/** Milliseconds that go on after the end. People let go of the key with the last word. */
const TAIL = 120;

let offered = false, granted = false;
let context, users = 0; // One for all talks. It rests while nobody uses it.

/** Asks Cogora whether it can hear this person. Until then it cannot. */
export async function offer() {
  const [answer, { state } = {}] = await Promise.all([
    fetch(HEAR, { credentials: "include" }).catch(() => {}),
    navigator.permissions.query({ name: "microphone" }).catch(() => {}),
  ]);
  offered = answer?.status === 204 && Boolean(navigator.mediaDevices && globalThis.AudioWorkletNode);
  granted ||= state === "granted";
}
export const streams = () => offered;
/** Whether the microphone starts at once, without a question to the person. */
export const ready = () => offered && granted;
/** From now on the browser's own recognition is used. */
export const giveUp = () => { offered = false; };

const late = (ms) => new Promise((_, reject) => setTimeout(reject, ms, new Error("it takes too long")));

let rate = { sampleRate: 16_000 };

async function worklet() {
  if (!context) {
    const made = new AudioContext(rate);
    context = made.audioWorklet.addModule(new URL("./mic.js", import.meta.url)).then(() => made);
    context.catch(() => { context = undefined; });
  }
  const made = await context;
  await made.resume();
  return made;
}
async function sourceOf(stream) {
  try { return (await worklet()).createMediaStreamSource(stream); } catch (error) {
    // Firefox does not convert the microphone's rate. Then mic.js does it.
    if (error.name !== "NotSupportedError" || !rate) throw error;
    rate = context = undefined;
    return sourceOf(stream);
  }
}

/** Opens the microphone. `takes` gets each piece of sound. Rejects if there is none, or
 *  if nobody `wants` it anymore. */
async function open(takes, wants) {
  let stream, node, source, ended, closed = false;
  users++;
  const close = () => {
    if (closed) return;
    closed = true;
    for (const track of stream?.getTracks() ?? []) track.stop();
    source?.disconnect();
    if (--users === 0) context?.then((made) => { if (!users) made.suspend(); }, () => {});
  };
  const audio = { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true };
  try {
    // The person may take their time to say yes. Only what comes then has to be quick.
    const warm = worklet().catch(() => {});
    stream = await navigator.mediaDevices.getUserMedia({ audio });
    granted = true;
    if (!wants()) throw new Error("it was cancelled");
    await Promise.race([warm, late(PATIENCE)]);
    source = await sourceOf(stream);
    node = new AudioWorkletNode(source.context, "mic", { numberOfOutputs: 0, channelCount: 1, channelCountMode: "explicit" });
    const began = new Promise((resolve) => {
      node.port.onmessage = ({ data }) => {
        if (!data) return ended?.();
        resolve();
        if (data.length) takes(data);
      };
    });
    source.connect(node);
    await Promise.race([began, late(PATIENCE)]);
    return {
      close,
      /** Resolves when `takes` got everything. */
      async end() {
        await new Promise((resolve) => setTimeout(resolve, TAIL));
        const rest = new Promise((resolve) => { ended = resolve; });
        node.port.postMessage(null);
        await Promise.race([rest, late(PATIENCE)]).catch(() => {});
        close();
      },
    };
  } catch (error) {
    close();
    throw error;
  }
}

/** Starts to listen. `on.text` gets the text so far, `on.full` is called when the talk is
 *  as long as it may be, and `on.failed` when Cogora does not take the sound. Nothing
 *  leaves this computer in the first `slip` milliseconds. */
export function talk({ slip }, on) {
  const name = crypto.randomUUID(), language = navigator.language.split("-")[0];
  let waiting = [], size = 0, all = 0, part = 0, away = 0, newest = -1, held = true, over = false, failed, mic;

  async function send(then) {
    const body = new Int16Array(size / 2);
    let at = 0;
    for (const piece of waiting) { body.set(piece, at); at += piece.length; }
    [waiting, size] = [[], 0];
    const mine = part++, url = new URL(`${HEAR}/${name}`);
    url.search = new URLSearchParams({ part: mine, language, then });
    away++;
    try {
      const response = await fetch(url, { method: "POST", credentials: "include", body, keepalive: then === "cancel" });
      if (!response.ok) throw new Error(`Cogora answered ${response.status}`);
      const { text } = await response.json();
      if (mine > newest && (!over || then === "end")) on.text(text);
      newest = Math.max(newest, mine);
    } catch (error) {
      failed ??= error;
      throw error;
    } finally { away--; }
  }
  const more = () => send("more").then(pump, (error) => { if (!over) on.failed(error); });
  function pump() {
    if (!held && !over && !failed && size && away < AT_ONCE) more();
  }
  function takes(piece) {
    if (over) return;
    self.sound ||= piece.some((sample) => Math.abs(sample) > LOUD);
    if (size + piece.byteLength > SECOND) more();
    waiting.push(piece);
    size += piece.byteLength;
    all += piece.byteLength;
    pump();
    if (all > LONGEST) on.full();
  }

  setTimeout(() => { held = false; pump(); }, slip);
  const self = {
    /** Whether somebody made a sound. */
    sound: false,
    /** Resolves once there is sound from the microphone. Rejects if it does not work. */
    began: open(takes, () => !over).then((opened) => {
      mic = opened;
      if (over) mic.close();
    }),
    /** Resolves once `on.text` got the final text. */
    async end() {
      await mic.end();
      if (over) return;
      over = true;
      if (failed) throw failed;
      await send("end");
    },
    cancel() {
      if (over) return;
      over = true;
      mic?.close();
      [waiting, size] = [[], 0];
      if (part) send("cancel").catch(() => {});
    },
  };
  return self;
}
