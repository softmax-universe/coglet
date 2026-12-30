// Answers aloud, with a voice that Cogora gets from the provider of the cogent's model.
// Both begin before the answer is whole: `follow` reads it while the model writes it, and
// `utter` says each sentence as soon as it is there.
import { cogora } from "../coglet-runtime.js";

const SPEAK = new URL("/v1/runtimes/speak", cogora), ANSWER = new URL("/v1/runtimes/answer", cogora);
/** Milliseconds after which Cogora is asked again whether it speaks, if somebody still uses
 *  the page, once it said yes. */
const ASK_AGAIN = 600_000;
/** The same after a check without an answer, at first and at most, and after it said no, at
 *  first. Each time in a row it doubles. */
const SOON = 2000, LATEST = 120_000, AFTER_NO = 30_000;
/** Milliseconds until a check is given up, and that an answer's sound waits for one. */
const CHECK_WITHIN = 10_000, CHECK = 2000;
/** Milliseconds without sound once it failed twice, at first and at most. */
const REST = 5000, LONGEST_REST = 120_000;
/** The most characters that are said in one piece, and in the first one if no sentence ends. */
const MOST = 400, MOST_FIRST = 120;
/** Pieces of one text that are asked for at once, with the one that is heard. */
const AHEAD = 2;
/** Milliseconds of silence until the sound has to begin, and to go on. It begins within half a
 *  second as a rule, and whoever waits hears nothing until the page says that it cannot speak. */
const BEGINS = 3000, PATIENCE = 5000;
/** Seconds of sound that are put into one buffer at least, and what the first one waits. */
const LEAST = 0.1, LEAD = 0.05;
/** How a cogent hands a task over, and how it asks a helper (guests/cogent.rs, helpers.rs).
 *  Neither is for the person. */
const HIDDEN = ["CHROME_TASK:", "ASK_HELPER:"];

const NOT_ALLOWED = "the browser does not allow sound yet";
const LATE = "it takes too long", BROKE = "the response broke off", EMPTY = "no sound came";

// What Cogora last said: that it speaks (true), that it does not (false), or nothing that
// still counts (undefined).
let said;
let asking; // The check that is under way.
let wanted = false, resting = false, due = Infinity;
let unanswered = 0, refusals = 0, broken = 0; // Each in a row.
let blocked = false; // Whether the browser kept the sound from starting.
let context, refused, users = 0; // `refused` is a rate at which none may start now.
let can; // What the page shows: see `voice`.
let told; // Why the voice is off, as the console has it.

/** Whether Cogora's voice is there, or undefined while that is being found out. When it
 *  changes, the window gets `babybear-voice`. */
export const voice = () => can;
/** Whether only a click on the page is missing to hear it. The window gets `babybear-voice`
 *  when that changes too. */
export const held = () => blocked;
const tell = () => dispatchEvent(new Event("babybear-voice"));
function found(now) {
  if (can === now) return;
  can = now;
  tell();
}
/** Says once per change why nothing is heard. */
function off(why) {
  if (told !== why) console.warn(`Babybear's voice is off: ${told = why}`);
}
function hold(now) {
  if (blocked === now) return;
  blocked = now;
  if (now) off(NOT_ALLOWED);
  else told = undefined;
  tell();
}

// Somebody who uses the page lets it learn that the voice is back, without asking all the time.
const used = () => { if (performance.now() >= due) speaks(); };
for (const sign of ["pointermove", "pointerdown", "keydown", "focus"]) addEventListener(sign, used, { capture: true, passive: true });
addEventListener("online", () => {
  if (!wanted || said === true) return;
  due = 0;
  speaks();
});
// The browser lets sound start during a click or a key.
for (const sign of ["pointerdown", "pointerup", "keydown"]) {
  addEventListener(sign, () => {
    if (blocked) context.resume().then(() => { hold(false); if (!users) context.suspend(); }, () => {});
  }, { capture: true, passive: true });
}

/** Asks Cogora whether it speaks for this person, unless that is being asked already. */
export function offer() {
  wanted = true;
  if (resting) return;
  return asking ??= ask().finally(() => { asking = undefined; });
}
async function ask() {
  const gone = new AbortController(), timer = setTimeout(() => gone.abort(), CHECK_WITHIN);
  due = Infinity;
  const answer = await fetch(SPEAK, { credentials: "include", signal: gone.signal }).catch(() => {});
  clearTimeout(timer);
  if (resting) return; // It failed meanwhile, and that counts more.
  const status = answer?.status;
  // Without an answer nothing is known, for example when the computer just woke up.
  if (!answer || status >= 500 || status === 429) {
    due = performance.now() + Math.min(SOON * 2 ** unanswered++, LATEST);
    found(said === true); // What it said before counts, else it cannot.
    if (!can) off(answer ? `the check was answered ${status}` : "the check got no answer");
    return;
  }
  unanswered = 0;
  said = status === 204 && "AudioContext" in globalThis;
  if (said) {
    due = performance.now() + ASK_AGAIN;
    refusals = 0;
    if (!blocked) told = undefined;
  } else {
    due = performance.now() + Math.min(AFTER_NO * 2 ** refusals++, ASK_AGAIN);
    off(`the check was answered ${status}`);
  }
  found(said);
}
/** Whether an answer that begins now may be said. While that is being found out, it may:
 *  `utter` waits a moment for it. */
export function speaks() {
  if (!wanted) return false;
  if (performance.now() >= due || (said === undefined && !resting)) {
    resting = false;
    offer();
  }
  return !resting && (said === true || Boolean(asking));
}
/** Leaves a voice alone that failed, longer each time in a row. */
function giveUp(why) {
  said = undefined;
  resting = true;
  due = performance.now() + Math.min(REST * 2 ** broken++, LONGEST_REST);
  off(why);
  found(false);
}

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const late = (ms) => new Promise((_, reject) => setTimeout(reject, ms, new Error(LATE)));
const post = (url, body, signal) => fetch(url, {
  method: "POST", credentials: "include", headers: { "content-type": "application/json" }, body: JSON.stringify(body), signal,
});

/** What the cogent says so far, without the lines that are not for the person. */
export function words(raw) {
  const lines = raw.split(/\r?\n/), said = [];
  for (const [n, line] of lines.entries()) {
    const start = line.trimStart();
    if (HIDDEN.some((mark) => start.startsWith(mark))) break;
    if (start.startsWith(">") || (start && n === lines.length - 1 && HIDDEN.some((mark) => mark.startsWith(start)))) continue;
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
    try { localStorage.setItem("babybear-rate", wanted); } catch { /* Optional preference. */ }
  }
  const mine = context;
  const runs = mine.state === "running" || await Promise.race([mine.resume().then(() => true), wait(1000)]);
  if (!runs) throw new Error(NOT_ALLOWED);
  hold(false);
  return mine;
}
/** Gets ready to be heard. Once is enough, and it has to be while the browser allows it. */
export function warm() {
  if (wanted && !resting && said !== false && context?.state !== "running") player(context?.sampleRate ?? usual()).catch(() => {});
}
/** The rate that the voice had the last time. */
const usual = () => {
  try { return Number(localStorage.getItem("babybear-rate")) || 24_000; } catch { return 24_000; }
};

/** Says a text that may still grow. `heard` is told when it is heard, and when no longer.
 *  `fails` is called if it had to stop. */
export function utter({ heard, fails }) {
  const gone = new AbortController(), parts = [], nodes = new Set();
  let text = "", taken = 0, whole = false, asked = false, began = false, over = false, news;
  let next = 0, last; // When the sound so far ends, and its last node.
  let go = !asking; // Whether Cogora may be asked to say something.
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
  /** Asks for the sound of a piece. `again` if it failed once. */
  function request(words, again = false) {
    const stop = new AbortController();
    const part = { words, again, stop, at: performance.now(), bytes: 0, answered: false };
    part.sound = post(SPEAK, { text: words }, AbortSignal.any([gone.signal, stop.signal])).then((response) => {
      part.answered = true;
      if (!response.ok) throw Object.assign(new Error(`Cogora answered ${response.status}`), { status: response.status });
      return response;
    });
    part.sound.catch(() => {}); // It is looked at in its turn.
    return part;
  }
  /** Why a piece was not heard, without any of its words. */
  function why(error, part) {
    if (error.status) return `Cogora answered ${error.status}`;
    if (error.message === LATE) return part.bytes ? "the sound stopped" : "no sound in time";
    if (error.message === BROKE || error.message === EMPTY || error.message === NOT_ALLOWED) return error.message;
    return part.answered ? `the sound could not be played (${error.name})` : "no answer";
  }
  function take() {
    while (go && !over && parts.length < AHEAD) {
      const from = taken, end = piece(text, from, whole, !asked);
      if (!end || end === from) break;
      taken = end;
      const words = text.slice(from, end).trim();
      if (!/[\p{L}\p{N}]/u.test(words)) continue; // A lone emoji has no sound, and may be refused.
      asked = true;
      parts.push(request(words));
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
  async function play(response, part) {
    const rate = Number(/rate=(\d+)/.exec(response.headers.get("content-type"))?.[1] ?? 24_000);
    const before = context;
    const on = await player(rate);
    if (over) return;
    if (on !== before) next = 0;
    const sound = response.body.getReader();
    let bytes = new Uint8Array();
    for (let done = false; !done;) {
      let value;
      const read = sound.read().catch(() => { throw new Error(BROKE); });
      ({ done, value } = await Promise.race([read, late(left() + PATIENCE)]));
      if (over) return;
      if (value) {
        part.bytes += value.length;
        const both = new Uint8Array(bytes.length + value.length);
        both.set(bytes); both.set(value, bytes.length);
        bytes = both;
      }
      const samples = bytes.length >> 1;
      if (!samples || (!done && samples < LEAST * rate)) continue;
      schedule(on, new Int16Array(bytes.slice(0, 2 * samples).buffer), rate);
      bytes = bytes.slice(2 * samples);
    }
    if (part.bytes < 2) throw new Error(EMPTY);
  }
  /** Ends it because it cannot go on. */
  function fail() {
    for (const node of nodes) node.stop();
    leave();
    fails();
  }
  // An answer that begins while Cogora is asked waits a moment, so that it is heard too.
  if (!go) {
    Promise.race([asking, wait(CHECK)]).then(() => {
      if (over) return;
      if (said !== true) return fail();
      go = true;
      take();
    });
  }
  (async () => {
    try {
      for (;;) {
        while (!parts.length && !over && !(whole && taken >= text.length)) await new Promise((resolve) => { news = resolve; });
        if (over) return;
        if (!parts.length) break;
        const part = parts[0];
        try {
          const response = await Promise.race([part.sound, late(left() + BEGINS)]);
          if (over) return;
          await play(response, part);
        } catch (error) {
          if (over) return;
          const reason = why(error, part);
          if (reason === NOT_ALLOWED) {
            hold(true); // Cogora is fine.
            return fail();
          }
          const ms = Math.round(performance.now() - part.at);
          console.warn(`Babybear cannot speak through Cogora: ${reason} (${ms} ms, ${part.bytes} bytes)`);
          part.stop.abort();
          // One late or broken sound is tried once more. A refusal is not.
          if (!part.again && !(error.status < 500)) {
            parts[0] = request(part.words, true);
            continue;
          }
          giveUp(reason);
          return fail();
        }
        if (over) return;
        broken = 0;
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
      console.warn(`Babybear cannot speak: ${error.name}`);
      fail();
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
