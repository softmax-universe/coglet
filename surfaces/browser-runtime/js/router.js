// The tab's authenticated link to the Coglet router, on behalf of the user who
// is signed in to the server that served this file.
//
// The browser makes its own device key. The server, which knows the user, asks
// the router for a one-use invite bound to that key. After that the router
// knows the device by its key and no web session is involved in the link.
import init, { Link, device_id, generate_key } from "../net/coglet_browser_net.js";

const HEALTH_MS = 20_000; // The router calls a device degraded after 30 s.
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const settled = (request) => new Promise((resolve, reject) => {
  request.onsuccess = () => resolve(request.result);
  request.onerror = () => reject(request.error);
});

/** Device keys, one per user. Any script on this origin could read them. */
async function keys(mode, use) {
  const open = indexedDB.open("coglet-device", 1);
  open.onupgradeneeded = () => open.result.createObjectStore("keys");
  const db = await settled(open);
  try {
    return await settled(use(db.transaction("keys", mode).objectStore("keys")));
  } finally { db.close(); }
}

export const forgetDevice = (user) => keys("readwrite", (store) => store.delete(user));

async function connect({ user, router, relay, invite }) {
  let device = await keys("readonly", (store) => store.get(user));
  if (!device) {
    device = { secret: generate_key(), invited: false };
    await keys("readwrite", (store) => store.put(device, user));
  }
  if (device.invited) {
    try {
      return await Link.connect(device.secret, router, relay);
    } catch (error) {
      // Any other failure says nothing about enrollment, so keep the record.
      if (!error.message.endsWith("unauthenticated")) throw error;
    }
  }
  const secret = await invite(device_id(device.secret));
  // Recorded first: if the reply to a used invite is lost, the router already
  // knows this device, and the next attempt must not need another invite.
  await keys("readwrite", (store) => store.put({ ...device, invited: true }, user));
  return Link.connect(device.secret, router, relay, secret);
}

/**
 * Keep one link open until `signal` aborts. Only one tab of a browser holds the
 * device at a time. The others stand by and take over when that tab closes.
 */
export async function keepLinked(session, notify, signal) {
  await init();
  const lock = `coglet-device:${session.user}`;
  await navigator.locks.request(lock, { ifAvailable: true }, (held) => held || notify("router-standby"));
  await navigator.locks.request(lock, { signal }, async () => {
    const began = performance.now();
    for (let delay = 1000; !signal.aborted; delay = Math.min(2 * delay, 30_000)) {
      let link;
      try {
        link = await connect(session);
        notify("router-connected", { version: link.version });
        delay = 500;
        while (!signal.aborted) {
          const { quota = 0, usage = 0 } = await navigator.storage.estimate();
          await link.health(performance.now() - began, Math.max(0, quota - usage));
          await Promise.race([wait(HEALTH_MS), new Promise((r) => signal.addEventListener("abort", r, { once: true }))]);
        }
      } catch (error) {
        if (error.signedOut) throw error;
        notify("router-lost", { error: error.message });
      } finally { link?.close(); }
      if (!signal.aborted) await wait(delay);
    }
  });
}
