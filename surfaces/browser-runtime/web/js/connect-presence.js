// No UI, account creation, adoption, look, audio or bear imports. Install the
// collector before the asynchronous account check so early local facts survive.
import "./page-presence.js";

if (parent !== window && parent === top) {
  let runtime, checking = false, stopped = false;
  async function check() {
    if (checking || stopped || runtime) return;
    checking = true;
    try {
      // GET is observational. In particular never POST /v1/connect: that can
      // create a visitor session or provision a Cogent.
      const response = await fetch("/v1/connect", { cache: "no-store", credentials: "include" });
      if (!response.ok || (await response.json()).state !== "account" || stopped) return;
      runtime = await import("./coglet-runtime.js");
      if (stopped) { runtime.close(); return; }
      runtime.reportPage();
      runtime.watch(({ event }) => {
        if (event === "signed-out") location.reload();
      });
    } catch { /* Silent, including browsers that block third-party cookies. */ }
    finally { checking = false; }
  }
  // Public lifecycle only; no message, height or DOM change reveals the result.
  addEventListener("online", check);
  addEventListener("pageshow", ({ persisted }) => { if (persisted) location.reload(); else check(); });
  addEventListener("message", ({ source, origin, data }) => {
    if (source === parent && /^https?:\/\//.test(origin) && data?.cogent === "page") check();
  });
  document.addEventListener("visibilitychange", () => { if (!document.hidden) check(); });
  addEventListener("pagehide", () => { stopped = true; runtime?.close(); });
  await check();
}
