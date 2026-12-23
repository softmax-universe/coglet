// Whether the Softmax Mac app is running on this computer. A page cannot see
// that. The Softmax extension for Chrome can, because the app connects to it, and
// it tells pages of Cogora's host.
const EXTENSION = "cknfnngnbjjibipdknkkbgiknfnjjkep";

/** Calls `listener` with true, false, or null when nobody here can tell: in
 *  another browser, without the extension, or before the app is set up with it. */
export function watchSoftmaxApp(listener, extension = EXTENSION) {
  let running;
  const tell = (now) => { if (now !== running) listener(running = now); };
  function ask() {
    let heard = false, port;
    try { port = globalThis.chrome.runtime.connect(extension, { name: "softmax-app" }); } catch { return tell(null); }
    port.onMessage.addListener((message) => { heard = true; tell(message.running); });
    port.onDisconnect.addListener(() => {
      void globalThis.chrome.runtime.lastError; // Reading it marks it as handled.
      if (!heard) tell(null);
      // Chrome ends an idle extension worker after 30 s. Asking starts it again,
      // so without a running app, ask no more often than it looks for one.
      setTimeout(ask, running ? 1000 : 30_000);
    });
  }
  ask();
}
