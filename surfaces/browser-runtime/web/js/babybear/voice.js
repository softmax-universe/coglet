// What a browser offers in place of the Softmax app's voice: its own speech for the
// answers, and its own speech recognition. That runs on this computer if the browser
// can do it there. Otherwise the browser sends the sound to its maker, in Chrome to
// Google. A page that does not want this asks for recognition on the device only.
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
const TROUBLES = {
  "not-allowed": DENIED, "service-not-allowed": DENIED,
  "audio-capture": "I cannot find a microphone.",
  network: "I cannot reach the service that turns speech into text.",
};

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
 *  `done` gets the text, or "" and maybe what the person should know. `finish` ends it
 *  with the text so far, and `cancel` without any. */
export function listen({ held, deviceOnly }, done) {
  let recognition, text = "", trouble, ended = false, wanted = true;
  (async () => {
    try {
      // The question takes the keyboard, so nobody can go on holding a key.
      if (await asked() && held) return done("", "I can hear you now. Hold Option again and talk.");
    } catch ({ name }) { return done("", name === "NotFoundError" ? TROUBLES["audio-capture"] : DENIED); }
    try {
      let local = await onDevice();
      if (local !== "available" && local !== "unavailable") {
        // The browser first has to download the language. The next time it is there.
        const ready = Recognition.install(options());
        if (deviceOnly) { await ready; local = "available"; } else ready.catch(() => {});
      }
      if (deviceOnly && local !== "available") return done("", TROUBLES.network);
      if (ended) return done("");
      recognition = new Recognition();
      recognition.lang = navigator.language;
      recognition.continuous = held;
      if (local === "available") recognition.processLocally = true;
      recognition.onresult = ({ results }) => { text = [...results].map(([best]) => best.transcript).join(""); };
      recognition.onerror = ({ error }) => { trouble = TROUBLES[error]; };
      recognition.onend = () => done(wanted ? text.trim() : "", wanted ? trouble : undefined);
      recognition.start();
    } catch { done(""); }
  })();
  const finish = () => { ended = true; recognition?.stop(); };
  return { finish, cancel() { wanted = false; ended = true; recognition?.abort(); } };
}
