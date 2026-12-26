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
/** Milliseconds that the answer to a part may take, which waits for nothing, and to the last. */
const ANSWER = 5000, LAST_ANSWER = 20_000;
/** Milliseconds before what was heard is sent the second time, and the third. */
const WAITS = [100, 1000];
/** Milliseconds after which Cogora is asked again whether it hears, if somebody still uses
 *  the page. It then keeps a connection to the provider ready, which takes seconds to
 *  open, for a little longer than this. */
const ASK_AGAIN = 600_000;
/** The same once it failed. */
const REST = 120_000;
/** Louder than this somebody makes a sound, and the room does not. */
const LOUD = 500;
/** Milliseconds that the microphone and the sound's first piece may take. */
const PATIENCE = 2000;
/** Milliseconds that go on after the end. People let go of the key with the last word. */
const TAIL = 120;

let offered = false, granted = false, known = false;
let due = Infinity, wanted; // When to ask again, and whether anybody listens at all.
let context, users = 0; // One for all talks. It rests while nobody uses it.

const used = () => { if (performance.now() >= due && wanted()) offer(wanted); };
for (const sign of ["pointermove", "pointerdown", "keydown", "focus"]) addEventListener(sign, used, { capture: true, passive: true });

/** Asks Cogora whether it can hear this person. Until then it cannot. It is asked again
 *  now and then while somebody uses the page and `still` returns true. */
export async function offer(still) {
  wanted = still;
  due = performance.now() + ASK_AGAIN;
  const [answer, { state } = {}] = await Promise.all([
    fetch(HEAR, { credentials: "include" }).catch(() => {}),
    navigator.permissions.query({ name: "microphone" }).catch(() => {}),
  ]);
  // Without an answer nothing is known, for example when the computer just woke up.
  if (!answer || answer.status >= 500) due = performance.now() + REST;
  else offered = answer.status === 204 && Boolean(navigator.mediaDevices && globalThis.AudioWorkletNode);
  granted ||= state === "granted";
  known = true;
  tell();
}
/** The window gets `babybear-voice` when `hears` may have changed. */
const tell = () => dispatchEvent(new Event("babybear-voice"));
/** Whether Cogora hears, or undefined while that is being found out. */
export const hears = () => known ? offered : undefined;
export const streams = () => offered;
/** Whether the microphone starts at once, without a question to the person. */
export const ready = () => offered && granted;
/** For a while nothing is heard. */
export function giveUp() {
  offered = false;
  due = performance.now() + REST;
  tell();
}

const late = (ms) => new Promise((_, reject) => setTimeout(reject, ms, new Error("it takes too long")));

let rate = { sampleRate: 16_000 };

/** Loads what takes the sound, and starts it unless the browser does not allow that yet. */
async function load() {
  if (!context) {
    const made = new AudioContext(rate);
    context = made.audioWorklet.addModule(new URL("./mic.js", import.meta.url)).then(() => made);
    context.catch(() => { context = undefined; });
  }
  const made = await context;
  made.resume().catch(() => {});
  return made;
}
async function worklet() {
  const made = await load();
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
    // Holding Option alone does not let a page start sound, but an open microphone does. So
    // `load` does not wait for that.
    const warm = load().catch(() => {});
    stream = await navigator.mediaDevices.getUserMedia({ audio });
    granted = true;
    if (!wants()) throw new Error("it was cancelled");
    await Promise.race([warm, late(PATIENCE)]);
    source = await Promise.race([sourceOf(stream), late(PATIENCE)]);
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
 *  as long as it may be, `on.again` when the sound is sent anew, and `on.failed` when
 *  Cogora does not take it. The sound is
 *  kept until the end, so before that all of it is sent anew, twice at most. Nothing leaves
 *  this computer in the first `slip` milliseconds. */
export function talk({ slip }, on) {
  const language = navigator.language.split("-")[0];
  const pieces = [];
  let all = 0, held = true, over = false, cancelled = false, mic;
  /** For Cogora each try is a talk of its own. `next` is the first piece that it did not
   *  send, and `newest` the last part that was answered. */
  const begin = () => ({ name: crypto.randomUUID(), next: 0, left: all, part: 0, away: 0, newest: -1, earlier: [] });
  let now = begin(), tries = 1, shown = "";

  /** Sends what is left, but at most what one part may have. */
  async function send(then, mine) {
    const from = mine.next;
    let size = 0;
    while (mine.next < pieces.length && size + pieces[mine.next].byteLength <= SECOND) size += pieces[mine.next++].byteLength;
    mine.left -= size;
    const body = new Int16Array(size / 2);
    let at = 0;
    for (const piece of pieces.slice(from, mine.next)) { body.set(piece, at); at += piece.length; }
    const part = mine.part++, url = new URL(`${HEAR}/${mine.name}`);
    url.search = new URLSearchParams({ part, language, then });
    mine.away++;
    try {
      const signal = AbortSignal.timeout(then === "end" ? LAST_ANSWER : ANSWER);
      const response = await fetch(url, { method: "POST", credentials: "include", body, signal, keepalive: then === "cancel" });
      if (!response.ok) {
        throw Object.assign(new Error(`Cogora answered ${response.status}`), { nobody: response.status === 404 });
      }
      const { text } = await response.json();
      // A new try begins without words, and those of the last one are still right.
      const says = part > mine.newest && !over && (tries === 1 || text.length >= shown.length);
      if (mine === now && !cancelled && then !== "cancel" && (says || then === "end")) on.text(shown = text);
      mine.newest = Math.max(mine.newest, part);
    } catch (error) {
      mine.failed ??= error;
      throw error;
    } finally { mine.away--; }
  }
  /** Begins anew after `mine` failed. Returns false if that is of no use. */
  async function again(mine) {
    if (mine !== now) return true;
    if (tries > WAITS.length || mine.failed.nobody) return false;
    console.warn(`Babybear sends what it heard again: ${mine.failed}`);
    // Else it counts as one that goes on, if Cogora does not know of the failure.
    if (mine.part) drop(mine);
    now = begin();
    if (!over) on.again();
    const wait = WAITS[tries++ - 1];
    now.waits = new Promise((resolve) => setTimeout(resolve, wait));
    await now.waits;
    now.waits = undefined;
    return true;
  }
  /** Tells Cogora that nobody wants the text of `mine`. */
  function drop(mine) {
    [mine.next, mine.left] = [pieces.length, 0];
    send("cancel", mine).catch(() => {});
  }
  function pump() {
    while (!held && !over && !now.failed && !now.waits && now.left && now.away < AT_ONCE) more(now);
  }
  function more(mine) {
    const sent = send("more", mine);
    mine.earlier.push(sent);
    sent.then(pump, async (error) => {
      if (over || mine !== now) return; // `end` sees to it, or somebody did.
      if (await again(mine)) pump();
      else if (!over) on.failed(error);
    });
  }
  function takes(piece) {
    if (over) return;
    self.sound ||= piece.some((sample) => Math.abs(sample) > LOUD);
    pieces.push(piece);
    all += piece.byteLength;
    now.left += piece.byteLength;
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
      while (!cancelled) {
        await now.waits;
        if (cancelled) return;
        const mine = now;
        try {
          if (mine.failed) throw mine.failed;
          while (mine.left > SECOND) {
            const some = Math.max(1, AT_ONCE - mine.away);
            await Promise.all(Array.from({ length: some }, () => mine.left > SECOND && send("more", mine)));
            if (cancelled) return;
          }
          await send("end", mine);
          // An earlier part that got lost would be a gap.
          await Promise.allSettled(mine.earlier);
          if (mine.failed) throw mine.failed;
          return;
        } catch (error) {
          if (cancelled || !await again(mine)) throw error;
        }
      }
    },
    cancel() {
      if (cancelled) return;
      over = cancelled = true;
      mic?.close();
      if (now.part) drop(now);
    },
  };
  return self;
}
