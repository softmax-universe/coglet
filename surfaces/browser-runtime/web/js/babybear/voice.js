// What a page has in place of the Softmax app's voice: two ways to say the answers, and two
// to turn speech into text. If Cogora can speak, the answers have its voice (aloud.js), else
// the browser's own. If Cogora can hear, the sound goes there
// while somebody talks (stream.js), which is quicker. Else the browser recognizes it, on
// this computer if it can do it there. If not, or once that failed, the browser sends the
// sound to its maker, in Chrome to Google. A page that wants the sound to stay on the
// computer asks for recognition on the device only.
import * as aloud from "./aloud.js";
import * as stream from "./stream.js";

const Recognition = globalThis.SpeechRecognition ?? globalThis.webkitSpeechRecognition;
const options = () => ({ langs: [navigator.language], processLocally: true });

let current; // {stop, speaking, utterance}. Held here so that the browser keeps it.

/** Begin to say a text. `speaking` is told when it is heard, and when no longer. The answer's
 *  `write` gets the text so far, and true once that is all. It returns false if what was said
 *  already is not in it, and then nothing changes. */
export function speak(speaking) {
  hush();
  let text = "", whole = false, cogoras, from = 0;
  const mine = current = { speaking, stop() { cogoras?.stop(); if (mine.utterance) speechSynthesis.cancel(); } };
  const ended = () => { if (current === mine) hush(); };
  /** The rest in the browser's voice, which takes only a text that is whole. */
  function browsers() {
    if (current !== mine || !whole || mine.utterance) return;
    const rest = text.slice(from).trim();
    if (!rest || !("speechSynthesis" in globalThis)) return ended();
    const utterance = mine.utterance = new SpeechSynthesisUtterance(rest);
    utterance.lang = navigator.language;
    utterance.onstart = () => { if (current === mine) speaking(true); };
    utterance.onend = utterance.onerror = ended;
    speechSynthesis.speak(utterance);
  }
  if (aloud.speaks()) {
    cogoras = aloud.utter({
      heard(now) { if (!now) ended(); else if (current === mine) speaking(true); },
      fails(at) { cogoras = undefined; from = at; browsers(); },
    });
  }
  return {
    write(now, all = false) {
      if (current !== mine) return true; // Nobody wants to hear it any more.
      if (cogoras && !cogoras.write(now, all)) return false;
      if (!cogoras && !now.startsWith(text.slice(0, from).trimEnd())) return false;
      text = now;
      whole = all;
      if (!cogoras) browsers();
      return true;
    },
  };
}
/** Stop at once. The browser would tell of the end only later. */
export function hush() {
  const ended = current;
  current = undefined;
  if (!ended) return;
  ended.stop();
  ended.speaking(false);
}
export const canSpeak = "speechSynthesis" in globalThis || "AudioContext" in globalThis;

/** "available", "downloadable", "downloading" or "unavailable". */
async function onDevice() {
  try { return await Recognition.available(options()); } catch { return "unavailable"; }
}
export async function canListen(deviceOnly) {
  if (!deviceOnly && stream.streams()) return true;
  return Boolean(Recognition) && (!deviceOnly || await onDevice() !== "unavailable");
}
/** Milliseconds before anybody can know that a key is held on purpose at which `listen`
 *  may be called already, because it then keeps the sound here for that long. */
export const early = (deviceOnly) => !deviceOnly && stream.ready() ? EARLY : 0;
const EARLY = 150;

const DENIED = "I may not use the microphone here. You can allow it in the browser's settings for this page.";
const SILENCE = "I heard no sound. Is the right microphone chosen, and is it on?";
const TOO_SHORT = "That was too short. Wait until I listen, and hold Option until you are done.";
const NO_WORDS = "I heard you, but could not make out any words.";
const TROUBLES = {
  "not-allowed": DENIED, "service-not-allowed": DENIED,
  "audio-capture": "I cannot find a microphone.",
  network: "I cannot reach the service that turns speech into text.",
  "language-not-supported": `This browser does not understand speech in the language ${navigator.language}.`,
};
const AGAIN = "I could not make out what you said. Please say it again.";
/** Without a key to let go, this pause in milliseconds ends what somebody says, and the
 *  second one what they never began. */
const PAUSE = 1200, NOTHING = 8000;
/** Milliseconds that the text may take after the last word, from the browser, and from
 *  Cogora, where the sound may have to be sent again. */
const PATIENCE = 5000, LONGER = 12_000;

let settled = false; // Some browsers say "prompt" even after the person said yes.
/** Whether the browser just asked the person for the microphone. Throws if they said no. */
async function asked() {
  const { state } = await navigator.permissions.query({ name: "microphone" }).catch(() => ({}));
  if (state !== "prompt" || settled) return false;
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  for (const track of stream.getTracks()) track.stop();
  return settled = true;
}

/** How often in a row recognition on this computer said it can, and got nothing. From 2
 *  on the browser's own service is used, unless the page forbids it. */
let failures = 0;

/** Listen to one utterance: until a pause, or if `held`, until `finish` is called.
 *  `hears` is told "" when it begins to listen, and then the text so far. `done` gets
 *  the text, or "" and what the person should know. `finish` ends it with the text so
 *  far, and `cancel` without any. While the browser asks for the microphone nothing can
 *  be cancelled, because `done` still tells the person how that went. */
export function listen({ held, deviceOnly }, hears, done) {
  let recognition, talk, pause, local, text = "", again = false, began = false, sound = false, trouble, patience;
  const since = performance.now();
  let asking = true, finished = false, cancelled = false, over = false;
  const end = (why) => {
    if (over) return;
    over = true;
    clearTimeout(patience);
    clearTimeout(pause);
    done(cancelled ? "" : text.trim(), why);
  };
  const wait = () => {
    patience = setTimeout(() => {
      if (local === "available" && !text) failures = 2;
      if (talk) text = ""; // The last words are missing.
      end(local === "available" ? "The speech recognition on this computer does not answer." : TROUBLES.network);
      recognition?.abort();
      if (talk) stream.giveUp();
      talk?.cancel();
    }, talk ? LONGER : PATIENCE);
  };
  /** Whether Cogora hears this. If the microphone does not work that way, the browser's
   *  own recognition still may. */
  async function streamed() {
    const rest = (ms) => { if (!held) { clearTimeout(pause); pause = setTimeout(finish, ms); } };
    talk = stream.talk({ slip: EARLY }, {
      text(now) {
        if (over || (now === text && !again)) return;
        again = false;
        text = now;
        hears(text);
        if (text) rest(PAUSE);
      },
      full: () => finish(),
      // No text comes for a while, which is no pause of the person.
      again() { again = true; rest(NOTHING); },
      failed(error) {
        console.warn(`Babybear cannot listen through Cogora: ${error}`);
        stream.giveUp();
        if (finished) return; // Then `finish` tells.
        text = "";
        end(AGAIN);
        talk.cancel();
      },
    });
    try { await talk.began; } catch (error) {
      talk.cancel();
      talk = undefined;
      if (over) return true;
      if (error.name === "NotAllowedError") end(DENIED);
      else if (error.name === "NotFoundError") end(TROUBLES["audio-capture"]);
      else {
        console.warn(`Babybear cannot listen through Cogora: ${error}`);
        stream.giveUp();
        // The browser may send the sound away, so the key first has to be held on purpose.
        if (held) await new Promise((resolve) => setTimeout(resolve, EARLY - (performance.now() - since)));
        return false;
      }
      return true;
    }
    if (over) return true;
    began = true;
    if (finished) { talk.cancel(); end(TOO_SHORT); }
    else { if (!text) hears(""); rest(NOTHING); }
    return true;
  }
  async function stopTalk() {
    let why;
    try { await talk.end(); } catch (error) {
      if (over) return;
      console.warn(`Babybear cannot listen through Cogora: ${error}`);
      stream.giveUp();
      text = ""; // The last words are missing.
      why = AGAIN;
    }
    end(why ?? (talk.sound ? NO_WORDS : SILENCE));
  }
  function finish() {
    if (finished) return;
    finished = true;
    recognition?.stop();
    if (began && talk) stopTalk();
    if (!asking) wait();
  }
  (async () => {
    try {
      // The question takes the keyboard, so nobody can go on holding a key.
      if (await asked() && held) return end("I can hear you now. Hold Option again and talk.");
    } catch ({ name }) { return end(name === "NotFoundError" ? TROUBLES["audio-capture"] : DENIED); }
    asking = false;
    if (cancelled) return end();
    if (finished) wait();
    if (!deviceOnly && stream.streams() && await streamed()) return;
    if (over) return;
    if (!Recognition) return end("This browser cannot turn speech into text. Click me to type.");
    try {
      local = failures > 1 && !deviceOnly ? "unavailable" : await onDevice();
      if (local !== "available" && local !== "unavailable") {
        // The browser first has to download the language. The next time it is there.
        const ready = Recognition.install(options());
        if (deviceOnly) { await ready; local = "available"; } else ready.catch(() => {});
      }
      if (deviceOnly && local !== "available") return end(TROUBLES.network);
      if (over) return;
      if (finished) return end(TOO_SHORT);
      recognition = new Recognition();
      recognition.lang = navigator.language;
      recognition.continuous = held;
      recognition.interimResults = true;
      if (local === "available") recognition.processLocally = true;
      recognition.onaudiostart = () => {
        if (over || finished) return;
        began = true;
        hears("");
      };
      recognition.onsoundstart = recognition.onspeechstart = () => { sound = true; };
      recognition.onresult = ({ results }) => {
        text = [...results].map(([best]) => best.transcript).join("");
        if (over) return;
        hears(text);
        // The browser takes its time to say that this was all.
        clearTimeout(pause);
        if (finished && text && [...results].every((result) => result.isFinal)) {
          pause = setTimeout(() => {
            if (local === "available") failures = 0;
            end();
            recognition.abort();
          }, 250);
        }
      };
      recognition.onerror = ({ error }) => {
        console.warn(`Babybear cannot listen${local === "available" ? " on this computer" : ""}: ${error}`);
        if (error === "no-speech") return;
        trouble = TROUBLES[error] ?? `The browser stopped listening (${error}).`;
        if (local === "available" && !["aborted", "audio-capture", "not-allowed"].includes(error)) failures = 2;
      };
      recognition.onend = () => {
        if (!over && local === "available" && !trouble && began) failures = text ? 0 : sound ? 2 : failures + 1;
        end(trouble ?? (sound ? NO_WORDS : began ? SILENCE : TOO_SHORT));
      };
      recognition.start();
    } catch (error) {
      console.warn(`Babybear cannot listen: ${error}`);
      end("This browser would not let me listen.");
    }
  })();
  return {
    finish,
    get finished() { return finished; },
    /** Whether it did. */
    cancel() {
      cancelled = true;
      if (asking) return false;
      end();
      recognition?.abort();
      talk?.cancel();
      return true;
    },
  };
}
