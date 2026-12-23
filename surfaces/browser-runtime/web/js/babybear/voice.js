// What a browser offers in place of the Softmax app's voice: its own speech for the
// answers, and a microphone only if it can recognize speech on this computer.
// Otherwise the browser would send the sound to its maker, so there is none.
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

export async function canListen() {
  try {
    return await Recognition.available(options()) !== "unavailable";
  } catch { return false; }
}

/** Listen to one utterance. `done` gets its text, or "" if there was none.
 *  `finish` ends it with the text so far, and `cancel` without any. */
export function listen(done) {
  let recognition, text = "", ended = false, wanted = true;
  (async () => {
    try {
      // The first time, the browser may have to download the language.
      if (await Recognition.available(options()) !== "available") await Recognition.install(options());
      if (ended) return done("");
      recognition = new Recognition();
      recognition.lang = navigator.language;
      recognition.processLocally = true;
      recognition.onresult = ({ results }) => { text = [...results].map(([best]) => best.transcript).join(""); };
      recognition.onend = () => done(wanted ? text.trim() : "");
      recognition.start();
    } catch { done(""); }
  })();
  const finish = () => { ended = true; recognition?.stop(); };
  return { finish, cancel() { wanted = false; finish(); } };
}
