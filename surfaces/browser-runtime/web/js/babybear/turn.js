// Which page of this browser shows Babybear: the window that the Softmax extension
// opens goes before every tab. It holds a lock while its bear shows, which the
// browser releases if the window closes.
const NAME = "babybear-window";
const channel = new BroadcastChannel(NAME);

/** Take the turn for this window. Returns a function that gives it up. */
export function takeTurn() {
  const { promise, resolve } = Promise.withResolvers();
  navigator.locks.request(NAME, () => { channel.postMessage("taken"); return promise; });
  return () => resolve();
}

/** Calls `listener` with whether the window shows Babybear, now and on every change. */
export function watchTurn(listener) {
  async function look() {
    const { held } = await navigator.locks.query();
    const taken = held.some((lock) => lock.name === NAME && lock.mode === "exclusive");
    listener(taken);
    if (taken) navigator.locks.request(NAME, { mode: "shared" }, () => {}).then(look);
  }
  channel.addEventListener("message", look);
  look();
}
