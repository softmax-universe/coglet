// Softmax Connect. Any page, on any site, includes this one script from Cogora's
// public host:
//
//   <script src="https://HOST/runtime/js/connect.js" async></script>
//
// It shows a frame in the corner with ../connect.html, where the visitor talks to
// their Cogent, or to one that would like to be adopted. The page around it cannot see
// into the frame, and is only told how much room it needs.
//
// A site can let the Cogent read the page, with `data-look` on the script:
//
//   <script src="https://HOST/runtime/js/connect.js" data-look async></script>
//
// Then, when the visitor asks something, the frame asks for a look at the page, and this
// script gives it one (look.js). Without the attribute nothing of the page goes into the
// frame. The site learns when a look is asked for, and nothing of what is said.
//
// Site presence collection is disabled pending a privacy-safe handshake (ADR-0079).
(() => {
  const script = document.currentScript;
  const page = new URL("../connect.html", script.src);
  const reads = script.dataset?.look !== undefined && /^https?:/.test(location.origin);
  // The frame takes a look only from this origin.
  if (reads) page.hash = `look=${encodeURIComponent(location.origin)}`;
  const frame = document.createElement("iframe");
  frame.src = page;
  frame.title = "Your Cogent";
  // The page in it has the same color scheme. Otherwise its background is opaque.
  // Not in rem, which is whatever the site around it says.
  frame.style.cssText = `position: fixed; right: 0; bottom: 0; width: min(100vw, 304px); height: 0;
    max-height: 100vh; border: 0; z-index: 2147483000; background: none; color-scheme: light;`;
  let loaded; // look.js, once somebody asks
  const load = () => loaded ??= new Promise((resolve, reject) => {
    const look = document.createElement("script");
    look.src = new URL("look.js", script.src);
    look.onload = resolve;
    look.onerror = () => { loaded = undefined; look.remove(); reject(); };
    document.head.append(look);
  });
  addEventListener("message", ({ source, origin, data }) => {
    if (source !== frame.contentWindow || origin !== page.origin) return;
    if (data?.cogent === "hidden") frame.remove();
    if (Number.isFinite(data?.height)) frame.style.height = `${data.height}px`;
    if (!reads || data?.cogent !== "look" || typeof data.id !== "string") return;
    // If it cannot be loaded, the frame goes on without.
    load().then(() => frame.contentWindow?.postMessage({ cogent: "look", id: data.id, page: softmaxLook(document.body, frame) }, page.origin), () => {});
  });
  const show = () => document.body.append(frame);
  if (document.body) show(); else addEventListener("DOMContentLoaded", show);
})();
