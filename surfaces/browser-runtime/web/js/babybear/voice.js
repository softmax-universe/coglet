// What a browser offers in place of the Softmax app's voice: its own speech for the
// answers, and its own speech recognition. That runs on this computer if the browser
// can do it there. If not, or once that failed, the browser sends the sound to its
// maker, in Chrome to Google. A page that does not want this asks for recognition on
// the device only.
const Recognition = globalThis.SpeechRecognition ?? globalThis.webkitSpeechRecognition;
const options = () => ({ langs: [navigator.language], processLocally: true });

let current; // {utterance, speaking}. Held here so that the browser keeps it.

/** Say `text`. `speaking` is told when it is heard, and when no longer. */
export function speak(text, speaking) {
  hush();
  const utterance = new SpeechSynthesisUtterance(text);
  const mine = current = { utterance, speaking };
  utterance.lang = navigator.language;
  utterance.onstart = () => { if (current === mine) speaking(true); };
  utterance.onend = utterance.onerror = () => { if (current === mine) hush(); };
  speechSynthesis.speak(utterance);
}
/** Stop at once. The browser would tell of the end only later. */
export function hush() {
  const ended = current;
  current = undefined;
  if (!ended) return;
  speechSynthesis.cancel();
  ended.speaking(false);
}
export const canSpeak = "speechSynthesis" in globalThis;

/** "available", "downloadable", "downloading" or "unavailable". */
async function onDevice() {
  try { return await Recognition.available(options()); } catch { return "unavailable"; }
}
export async function canListen(deviceOnly) {
  return Boolean(Recognition) && (!deviceOnly || await onDevice() !== "unavailable");
}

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
const PATIENCE = 5000; // Milliseconds that the text may take after the last word.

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
  let recognition, local, text = "", began = false, sound = false, trouble, patience;
  let asking = true, finished = false, cancelled = false, over = false;
  const end = (why) => {
    if (over) return;
    over = true;
    clearTimeout(patience);
    done(cancelled ? "" : text.trim(), why);
  };
  const wait = () => {
    patience = setTimeout(() => {
      if (local === "available" && !text) failures = 2;
      end(local === "available" ? "The speech recognition on this computer does not answer." : TROUBLES.network);
      recognition?.abort();
    }, PATIENCE);
  };
  (async () => {
    try {
      // The question takes the keyboard, so nobody can go on holding a key.
      if (await asked() && held) return end("I can hear you now. Hold Option again and talk.");
    } catch ({ name }) { return end(name === "NotFoundError" ? TROUBLES["audio-capture"] : DENIED); }
    asking = false;
    if (cancelled) return end();
    if (finished) wait();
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
        if (!over) hears(text);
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
    finish() {
      if (finished) return;
      finished = true;
      recognition?.stop();
      if (!asking) wait();
    },
    /** Whether it did. */
    cancel() {
      cancelled = true;
      if (asking) return false;
      end();
      recognition?.abort();
      return true;
    },
  };
}
