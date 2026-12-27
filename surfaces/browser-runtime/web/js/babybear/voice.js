// What a page has in place of the Softmax app's voice: Cogora's, to say the answers
// (aloud.js) and to turn speech into text while somebody talks (stream.js). Where Cogora
// offers neither, the page only shows and takes text. The browser's own voice and speech
// recognition are not used: they sound bad, and off the computer its maker gets the sound.
// A page that wants the sound to stay on the computer therefore does not listen.
import * as aloud from "./aloud.js";
import * as stream from "./stream.js";

let current; // {stop, speaking}

/** Begin to say a text. `speaking` is told when it is heard, and when no longer. The answer's
 *  `write` gets the text so far, and true once that is all. It returns false if what was said
 *  already is not in it, and then nothing changes. Once the voice fails, nothing more is said.
 *  Returns nothing if there is no voice. */
export function speak(speaking) {
  hush();
  if (!aloud.speaks()) return undefined;
  const mine = current = { speaking, stop: () => cogoras.stop() };
  const ended = () => { if (current === mine) hush(); };
  const cogoras = aloud.utter({
    heard(now) { if (!now) ended(); else if (current === mine) speaking(true); },
    fails: ended,
  });
  return {
    write(now, all = false) {
      if (current !== mine) return true; // Nobody wants to hear it any more, or it cannot be.
      return cogoras.write(now, all);
    },
  };
}
/** Stop at once. */
export function hush() {
  const ended = current;
  current = undefined;
  if (!ended) return;
  ended.stop();
  ended.speaking(false);
}
/** Whether answers can be said, or undefined while that is being found out. */
export const canSpeak = () => aloud.voice();
/** Whether the browser keeps the sound back until somebody clicks. */
export const soundHeld = () => aloud.held();
/** Whether speech can be turned into text, or undefined while that is being found out. */
export const canListen = (deviceOnly) => deviceOnly ? false : stream.hears();
/** Milliseconds before anybody can know that a key is held on purpose at which `listen`
 *  may be called already, because it then keeps the sound here for that long. */
export const early = (deviceOnly) => !deviceOnly && stream.ready() ? EARLY : 0;
const EARLY = 150;

const DENIED = "I may not use the microphone here. You can allow it in the browser's settings for this page.";
const SILENCE = "I heard no sound. Is the right microphone chosen, and is it on?";
const TOO_SHORT = "That was too short. Wait until I listen, and hold Option until you are done.";
const NO_WORDS = "I heard you, but could not make out any words.";
const NO_MICROPHONE = "I cannot find a microphone.";
const BROKEN = "The microphone did not work. You can type to me.";
const NOT_AVAILABLE = "Voice input is not available. Click me to type.";
const UNREACHED = "I cannot reach the service that turns speech into text.";
const LOST = "I lost what you said. Please type it.";
/** Without a key to let go, this pause in milliseconds ends what somebody says, and the
 *  second one what they never began. */
const PAUSE = 1200, NOTHING = 8000;
/** Milliseconds that the text may take after the last word. The sound may have to be sent
 *  again. */
const PATIENCE = 12_000;

let settled = false; // Some browsers say "prompt" even after the person said yes.
/** Whether the browser just asked the person for the microphone. Throws if they said no. */
async function asked() {
  const { state } = await navigator.permissions.query({ name: "microphone" }).catch(() => ({}));
  if (state !== "prompt" || settled) return false;
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  for (const track of stream.getTracks()) track.stop();
  return settled = true;
}

/** Listen to one utterance: until a pause, or if `held`, until `finish` is called.
 *  `hears` is told "" when it begins to listen, and then the text so far. `done` gets
 *  the text, or "" and what the person should know. `finish` ends it with the text so
 *  far, and `cancel` without any. While the browser asks for the microphone nothing can
 *  be cancelled, because `done` still tells the person how that went. */
export function listen({ held, deviceOnly }, hears, done) {
  let talk, pause, text = "", again = false, began = false, patience;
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
      if (talk) text = ""; // The last words are missing.
      end(UNREACHED);
      if (talk) stream.giveUp();
      talk?.cancel();
    }, PATIENCE);
  };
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
        end(LOST);
        talk.cancel();
      },
    });
    try { await talk.began; } catch (error) {
      talk.cancel();
      talk = undefined;
      if (over) return;
      if (error.name === "NotAllowedError") return end(DENIED);
      if (error.name === "NotFoundError") return end(NO_MICROPHONE);
      console.warn(`Babybear cannot use the microphone: ${error}`);
      return end(BROKEN);
    }
    if (over) return;
    began = true;
    if (finished) { talk.cancel(); end(TOO_SHORT); }
    else { if (!text) hears(""); rest(NOTHING); }
  }
  async function stopTalk() {
    let why;
    try { await talk.end(); } catch (error) {
      if (over) return;
      console.warn(`Babybear cannot listen through Cogora: ${error}`);
      stream.giveUp();
      text = ""; // The last words are missing.
      why = LOST;
    }
    end(why ?? (talk.sound ? NO_WORDS : SILENCE));
  }
  function finish() {
    if (finished) return;
    finished = true;
    if (began && talk) stopTalk();
    if (!asking) wait();
  }
  (async () => {
    try {
      // The question takes the keyboard, so nobody can go on holding a key.
      if (await asked() && held) return end("I can hear you now. Hold Option again and talk.");
    } catch ({ name }) { return end(name === "NotFoundError" ? NO_MICROPHONE : DENIED); }
    asking = false;
    if (cancelled) return end();
    if (finished) wait();
    if (deviceOnly || !stream.streams()) return end(NOT_AVAILABLE);
    await streamed();
  })();
  return {
    finish,
    get finished() { return finished; },
    /** Whether it did. */
    cancel() {
      cancelled = true;
      if (asking) return false;
      end();
      talk?.cancel();
      return true;
    },
  };
}
