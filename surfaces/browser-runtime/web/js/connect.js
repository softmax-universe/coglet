// Softmax Connect. Any page, on any site, includes this one script from Cogora's
// public host:
//
//   <script src="https://HOST/runtime/js/connect.js" async></script>
//
// It shows a frame in the corner with ../connect.html, where the visitor talks to
// their Cogent, or to one that would like to be adopted. The page around it cannot see
// into the frame, and is only told how much room it needs.
//
// The frame is told what the site calls itself, its icon, and whether the person is on the
// page, so that the cogent's presence knows of it (ADR-0079). Nothing else of the page.
(() => {
  const page = new URL("../connect.html", document.currentScript.src);
  const frame = document.createElement("iframe");
  frame.src = page;
  frame.title = "Your Cogent";
  // The page in it has the same color scheme. Otherwise its background is opaque.
  // Not in rem, which is whatever the site around it says.
  frame.style.cssText = `position: fixed; right: 0; bottom: 0; width: min(100vw, 304px); height: 0;
    max-height: 100vh; border: 0; z-index: 2147483000; background: none; color-scheme: light;`;
  const meta = (selector) => document.querySelector(selector)?.content.trim().slice(0, 64);
  /** The site's icon as a small PNG in base64, if the page may read it. */
  async function picture() {
    const link = document.querySelector('link[rel~="icon"], link[rel="apple-touch-icon"]');
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.src = link?.href || new URL("/favicon.ico", location.href).href;
    await image.decode();
    for (const side of [64, 32]) {
      const canvas = Object.assign(document.createElement("canvas"), { width: side, height: side });
      canvas.getContext("2d").drawImage(image, 0, 0, side, side);
      const png = canvas.toDataURL("image/png").split(",")[1];
      if (png.length <= 10924) return png;
    }
  }
  let icon, since, last, session;
  function report() {
    // Track actual focus independently of listener intervals. Starting or reconnecting
    // a listener must not make a page left focused on another computer look fresh.
    // `hasFocus` is true also while a frame in the page has the focus.
    const focused = !document.hidden && document.hasFocus();
    since = focused ? since ?? Date.now() : undefined;
    if (!session) return;
    const state = {
      cogent: "page", session, visible: !document.hidden, focused, icon,
      name: meta('meta[property="og:site_name"]') || meta('meta[name="application-name"]') || undefined,
    };
    const next = JSON.stringify([state, since]);
    if (next === last) return;
    last = next;
    frame.contentWindow?.postMessage({ ...state, focused_ms: focused ? Date.now() - since : 0 }, page.origin);
  }
  /** The frame listens now. It does again after it reloads. */
  function reports() {
    last = undefined;
    const mine = session;
    picture().then((png) => { if (session === mine) { icon = png; report(); } }, () => {});
    report();
  }
  // Observe focus even without a listener, but do not collect metadata or send reports.
  // Nothing tells a page that its window lost focus while a frame in it had it.
  report();
  const timer = setInterval(report, 1000);
  for (const type of ["focus", "blur"]) addEventListener(type, () => setTimeout(report));
  document.addEventListener("visibilitychange", report);
  addEventListener("message", ({ source, origin, data }) => {
    if (source !== frame.contentWindow || origin !== page.origin) return;
    if (data?.cogent === "page?") {
      session = typeof data.session === "string" && data.session ? data.session : undefined;
      icon = since = last = undefined;
      if (session) reports();
      else { clearInterval(timer); timer = undefined; }
    }
    if (data?.cogent === "hidden") {
      session = icon = since = last = undefined;
      clearInterval(timer);
      frame.remove();
    }
    if (Number.isFinite(data?.height)) frame.style.height = `${data.height}px`;
  });
  const show = () => document.body.append(frame);
  if (document.body) show(); else addEventListener("DOMContentLoaded", show);
})();
