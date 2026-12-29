import { localPage } from "./page-local.js";

// Only this runtime page knows the private reporting interval. Nothing here
// sends to an embedding page, including during start, stop or reconnect.
export function pagePresence(send, ownDocument = document) {
  let enabled = false, session, latest;
  const report = () => {
    if (!enabled || !session || !latest) return;
    const { focused_at, ...page } = latest;
    send({ type: "page", session, page: {
      ...page, visible: page.visible && !ownDocument.hidden,
      focused_ms: Math.max(0, Date.now() - focused_at),
    } });
  };
  addEventListener("message", ({ source, origin, data }) => {
    if (parent === globalThis || source !== parent || !/^https?:\/\//.test(origin) || data?.cogent !== "page") return;
    // No URLs, titles, content or parent-supplied site identity cross this seam.
    latest = {
      site: origin,
      name: typeof data.name === "string" ? data.name.slice(0, 128) : undefined,
      icon: typeof data.icon === "string" && data.icon.length <= 10924 ? data.icon : undefined,
      visible: data.visible === true, focused: data.focused === true,
      focused_at: Number.isFinite(data.focused_at) ? Math.min(Date.now(), data.focused_at) : Date.now(),
      browser: ["chrome", "safari", "firefox"].includes(data.browser) ? data.browser : "other",
      platform: data.platform === "mac" ? "mac" : "other",
    };
    report();
  });
  if (parent !== globalThis) ownDocument.addEventListener("visibilitychange", report);
  return {
    enable() {
      if (enabled) return;
      if (parent === globalThis && /^https?:$/.test(location.protocol)) {
        localPage((facts) => { latest = facts; report(); }, ownDocument);
      }
      enabled = true;
      send({ type: "page-ready" }); report();
    },
    interval(value) { session = typeof value === "string" && value.length > 0 && value.length <= 128 ? value : undefined; report(); },
    reset() { session = undefined; },
    ready() { if (enabled) send({ type: "page-ready" }); },
  };
}

// Installed as the Connect frame module loads, before asynchronous sign-in work.
export const presence = pagePresence((message) => deliver?.(message));
let deliver;
export function pageSink(send) { deliver = send; }
