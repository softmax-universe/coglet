// Whether the Softmax Mac app is running on this computer. A page cannot see
// that. The Softmax extension for Chrome can, because the app connects to it, and
// it tells pages of Cogora's host.
const EXTENSION = "cknfnngnbjjibipdknkkbgiknfnjjkep";

/** Calls `listener` with true, false, or null when nobody here can tell: in
 *  another browser, without the extension, or before the app is set up with it.
 *  When Chrome ends the extension's worker, the last answer stays for the few seconds
 *  until it runs again. */
export function watchSoftmaxApp(listener, extension = EXTENSION) {
  let running, silent = 0; // tries in a row without an answer
  const tell = (now) => { if (now !== running) listener(running = now); };
  function ask() {
    let answered = false, port;
    const ended = () => {
      if (!answered && (++silent >= 3 || running === undefined)) tell(null);
      // Chrome ends an idle extension worker after 30 s. Asking starts it again,
      // so without a running app, ask no more often than it looks for one.
      setTimeout(ask, running ? 1000 : 30_000);
    };
    try { port = globalThis.chrome.runtime.connect(extension, { name: "softmax-app" }); } catch { return ended(); }
    port.onMessage.addListener((message) => { answered = true; silent = 0; tell(message.running); });
    port.onDisconnect.addListener(() => {
      void globalThis.chrome.runtime.lastError; // Reading it marks it as handled.
      ended();
    });
  }
  ask();
}
