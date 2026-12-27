// Answers aloud, with a voice that Cogora gets from the provider of the cogent's model.
// Both begin before the answer is whole: `follow` reads it while the model writes it, and
// `utter` says each sentence as soon as it is there.
import { cogora } from "../coglet-runtime.js";

const SPEAK = new URL("/v1/runtimes/speak", cogora), ANSWER = new URL("/v1/runtimes/answer", cogora);
/** Milliseconds after which Cogora is asked again whether it speaks, and after a failure. */
const ASK_AGAIN = 600_000, REST = 120_000;
/** The most characters that are said in one piece, and in the first one if no sentence ends. */
const MOST = 400, MOST_FIRST = 120;
/** Pieces of one text that are asked for at once, with the one that is heard. */
const AHEAD = 2;
/** Milliseconds of silence until the sound has to begin, and to go on. It begins within half a
 *  second as a rule, and whoever waits hears nothing until the page says that it cannot speak. */
const BEGINS = 3000, PATIENCE = 5000;
/** Seconds of sound that are put into one buffer at least, and what the first one waits. */
const LEAST = 0.1, LEAD = 0.05;
/** How a cogent hands a task over (guests/cogent.rs). It is not for the person. */
const HANDS_OVER = "CHROME_TASK:";

const NOT_ALLOWED = "the browser does not allow sound yet";

let offered = false, resting = false, due = Infinity;
let context, refused, users = 0; // `refused` is a rate at which none may start now.
let can; // What the page shows: see `voice`.

/** Whether Cogora's voice is there, or undefined while that is being found out. When it
 *  changes, the window gets `babybear-voice`. */
export const voice = () => can;
function found(now) {
  if (can === now) return;
  can = now;
  dispatchEvent(new Event("babybear-voice"));
}
// Somebody who uses the page lets it learn that the voice is back, without asking all the time.
for (const sign of ["pointermove", "pointerdown", "keydown", "focus"]) {
  addEventListener(sign, () => { if (performance.now() >= due) speaks(); }, { capture: true, passive: true });
}

/** Asks Cogora whether it speaks for this person. Until then it does not. */
export async function offer() {
  if (resting) return;
  due = performance.now() + ASK_AGAIN;
  const answer = await fetch(SPEAK, { credentials: "include" }).catch(() => {});
  if (resting) return; // It failed meanwhile, and that counts more.
  if (!answer || answer.status >= 500) {
    due = performance.now() + REST;
    found(offered = can === true); // Nothing is known, so it does not count as back.
  } else found(offered = answer.status === 204 && "AudioContext" in globalThis);
}
export function speaks() {
  if (performance.now() >= due) {
    // After a rest the next answer finds out. If it fails too, the page says so again.
    if (resting) { resting = false; offered = true; }
    offer();
  }
  return offered;
}
function giveUp() {
  offered = false;
  resting = true;
  due = performance.now() + REST;
  found(false);
}

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const late = (ms) => new Promise((_, reject) => setTimeout(reject, ms, new Error("it takes too long")));
const post = (url, body, signal) => fetch(url, {
  method: "POST", credentials: "include", headers: { "content-type": "application/json" }, body: JSON.stringify(body), signal,
});

/** What the cogent says so far, without the lines that are not for the person. */
export function words(raw) {
  const lines = raw.split(/\r?\n/), said = [];
  for (const [n, line] of lines.entries()) {
    const start = line.trimStart();
    if (start.startsWith(HANDS_OVER)) break;
    if (start.startsWith(">") || (start && n === lines.length - 1 && HANDS_OVER.startsWith(start))) continue;
    said.push(line);
  }
  return said.join("\n").trimStart();
}

/** Reads the answer to a question while the model writes it. `question` is `{said, time}`, as
 *  the cogent got it, and `reads` gets the words so far. Returns a function that ends it. The
 *  cogent's own answer still comes, and is the one that counts. */
export function follow(question, reads) {
  const gone = new AbortController();
  (async () => {
    const response = await post(ANSWER, question, gone.signal);
    if (!response.ok) throw new Error(`Cogora answered ${response.status}`);
    const events = response.body.pipeThrough(new TextDecoderStream()).getReader();
    let raw = "", text = "", last = "";
    for (let chunk; { value: chunk } = await events.read(), chunk !== undefined;) {
      text += chunk;
      const all = text.split("\n\n");
      text = all.pop();
      for (const event of all) if (event.startsWith("data: ")) raw += JSON.parse(event.slice(6)).text ?? "";
      const now = words(raw);
      if (gone.signal.aborted) return;
      if (now.trim() && now !== last) reads(last = now);
    }
  })().catch((error) => { if (!gone.signal.aborted) console.warn(`Babybear cannot read along: ${error}`); });
  return () => gone.abort();
}

const ENDS = /[.!?…]+["'”’)\]]*(?=\s)|[。！？]+|\n/g;
/** Where the next piece to say ends, or 0 if it is not there yet. The first one is a
 *  sentence, so that it begins soon. Later ones are as long as they can be. */
export function piece(text, from, whole, first) {
  if (whole && !first && text.length - from <= MOST) return text.length;
  let end = 0;
  ENDS.lastIndex = from;
  for (let found; (found = ENDS.exec(text));) {
    const at = found.index + found[0].length;
    if (at - from > MOST) break;
    if (!text.slice(from, at).trim()) continue;
    end = at;
    if (first) break;
  }
  if (end) return end;
  const most = first ? MOST_FIRST : MOST;
  if (text.length - from <= most) return whole ? text.length : 0;
  const space = text.slice(from, from + most).search(/\s\S*$/);
  return from + (space > 0 ? space : most);
}

/** A player at the rate of the sound, so that its pieces join without a click. The browser
 *  lets one start only once somebody clicked or typed on the page, or while the microphone is
 *  on: holding Option does not count. So one that runs is kept, even at another rate. */
async function player(wanted) {
  const old = context;
  if (old?.sampleRate !== wanted && refused !== wanted) {
    const made = new AudioContext({ sampleRate: wanted });
    if (!old) context = made;
    else if (await Promise.race([made.resume().then(() => true), wait(300)])) {
      context = made;
      old.close();
    } else {
      refused = wanted;
      made.close();
    }
    localStorage.setItem("babybear-rate", wanted);
  }
  const mine = context;
  const runs = mine.state === "running" || await Promise.race([mine.resume().then(() => true), wait(1000)]);
  if (!runs) throw new Error(NOT_ALLOWED);
  return mine;
}
/** Gets ready to be heard. Once is enough, and it has to be while the browser allows it. */
export function warm() {
  if (offered && context?.state !== "running") player(context?.sampleRate ?? usual()).catch(() => {});
}
/** The rate that the voice had the last time. */
const usual = () => Number(localStorage.getItem("babybear-rate")) || 24_000;

/** Says a text that may still grow. `heard` is told when it is heard, and when no longer.
 *  `fails` is called if it had to stop. */
export function utter({ heard, fails }) {
  const gone = new AbortController(), parts = [], nodes = new Set();
  let text = "", taken = 0, whole = false, asked = false, began = false, over = false, news;
  let next = 0, last; // When the sound so far ends, and its last node.
  users++;

  const leave = () => {
    over = true;
    gone.abort();
    news?.();
    if (--users === 0) context?.suspend();
  };
  /** When all of it was heard. A sound that the browser holds never ends. */
  const end = () => last && Promise.race([last.ended, wait(left() + 3000)]);
  /** Milliseconds of sound that are still to be heard. */
  const left = () => 1000 * Math.max(0, next - (context?.currentTime ?? 0));
  async function ask(words) {
    const response = await post(SPEAK, { text: words }, gone.signal);
    if (!response.ok) throw new Error(`Cogora answered ${response.status}`);
    return response;
  }
  function take() {
    while (!over && parts.length < AHEAD) {
      const from = taken, end = piece(text, from, whole, !asked);
      if (!end || end === from) break;
      taken = end;
      const words = text.slice(from, end).trim();
      if (!/[\p{L}\p{N}]/u.test(words)) continue; // A lone emoji has no sound, and may be refused.
      asked = true;
      const sound = ask(words);
      sound.catch(() => {}); // It is looked at in its turn.
      parts.push(sound);
    }
    news?.();
  }
  function schedule(on, samples, rate) {
    const buffer = on.createBuffer(1, samples.length, rate), channel = buffer.getChannelData(0);
    for (let i = 0; i < samples.length; i++) channel[i] = samples[i] / 32768;
    const node = last = new AudioBufferSourceNode(on, { buffer });
    node.connect(on.destination);
    if (next < on.currentTime) next = on.currentTime + LEAD;
    node.start(next);
    next += buffer.duration;
    nodes.add(node);
    node.ended = new Promise((resolve) => { node.onended = () => { nodes.delete(node); resolve(); }; });
    if (!began) { began = true; heard(true); }
  }
  async function play(response) {
    const rate = Number(/rate=(\d+)/.exec(response.headers.get("content-type"))?.[1] ?? 24_000);
    const before = context;
    const on = await player(rate);
    if (over) return;
    if (on !== before) next = 0;
    const sound = response.body.getReader();
    let bytes = new Uint8Array();
    for (let done = false; !done;) {
      let value;
      ({ done, value } = await Promise.race([sound.read(), late(left() + PATIENCE)]));
      if (over) return;
      if (value) {
        const both = new Uint8Array(bytes.length + value.length);
        both.set(bytes); both.set(value, bytes.length);
        bytes = both;
      }
      const samples = bytes.length >> 1;
      if (!samples || (!done && samples < LEAST * rate)) continue;
      schedule(on, new Int16Array(bytes.slice(0, 2 * samples).buffer), rate);
      bytes = bytes.slice(2 * samples);
    }
  }
  (async () => {
    try {
      for (;;) {
        while (!parts.length && !over && !(whole && taken >= text.length)) await new Promise((resolve) => { news = resolve; });
        if (over) return;
        if (!parts.length) break;
        await play(await Promise.race([parts[0], late(left() + BEGINS)]));
        if (over) return;
        parts.shift();
        take();
      }
      await end();
      if (over) return;
      for (const node of nodes) node.stop();
      leave();
      heard(false);
    } catch (error) {
      if (over) return;
      console.warn(`Babybear cannot speak through Cogora: ${error}`);
      if (error.message !== NOT_ALLOWED) giveUp(); // Then Cogora is fine.
      for (const node of nodes) node.stop();
      leave();
      fails();
    }
  })();
  return {
    /** The text so far, all of it if `all`. False if it is another one than what was said. */
    write(now, all) {
      // A newline at the end was said too, but the whole answer comes without it.
      if (!now.startsWith(text.slice(0, taken).trimEnd())) return false;
      text = now;
      whole = all;
      take();
      return true;
    },
    stop() {
      if (over) return;
      for (const node of nodes) node.stop();
      leave();
    },
  };
}
