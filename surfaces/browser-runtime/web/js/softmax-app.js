// Whether the Softmax Mac app is running on this computer. A page cannot see
// that. The Softmax extension for Chrome can, because the app connects to it, and
// it tells pages of Cogora's host.
const EXTENSION = "cknfnngnbjjibipdknkkbgiknfnjjkep";

/** Calls `listener` with true, false, or null when nobody here can tell: in
 *  another browser, without the extension, or before the app is set up with it.
 *  When Chrome ends the extension's worker, the last answer stays for the few seconds
 *  until it runs again.
 *
 *  Its second argument is whether the bear there speaks for the Cogent of this page's
 *  session. Such a bear can also ask the page something: `answer(message)` resolves to what
 *  is sent back with the message's `id`, or to nothing. */
export function watchSoftmaxApp(listener, { answer, extension = EXTENSION } = {}) {
  let running, yours = false, silent = 0; // tries in a row without an answer
  const tell = (now, its = false) => {
    if (now === running && its === yours) return;
    yours = its;
    listener(running = now, yours);
  };
  function ask() {
    let answered = false, port;
    const ended = () => {
      if (!answered && (++silent >= 3 || running === undefined)) tell(null);
      // Chrome ends an idle extension worker after 30 s. Asking starts it again,
      // so without a running app, ask no more often than it looks for one.
      setTimeout(ask, running ? 1000 : 30_000);
    };
    try { port = globalThis.chrome.runtime.connect(extension, { name: "softmax-app" }); } catch { return ended(); }
    port.onMessage.addListener(async (message) => {
      answered = true;
      silent = 0;
      if ("running" in message) return tell(message.running, Boolean(message.running) && message.yours === true);
      const said = await answer?.(message);
      // The extension may have gone meanwhile.
      if (said) try { port.postMessage({ ...said, id: message.id }); } catch { /* Nobody waits for it. */ }
    });
    port.onDisconnect.addListener(() => {
      void globalThis.chrome.runtime.lastError; // Reading it marks it as handled.
      ended();
    });
  }
  ask();
}
