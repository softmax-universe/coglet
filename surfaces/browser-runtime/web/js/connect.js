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
// frame as page content. Current presence display facts still go to the frame
// locally (below). The site learns when a look is asked for, not what is said.
//
// Presence facts go only to the frame, on a schedule independent of listeners.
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
  // Never react to listener state. In particular there is no page? handler.
  let focused = document.hasFocus(), focusedAt = Date.now(), generation = 0;
  const facts = () => {
    const focus = document.hasFocus();
    if (focus && !focused) focusedAt = Date.now();
    focused = focus;
    return {
      cogent: "page", visible: !document.hidden, focused, focused_at: focusedAt,
      name: document.querySelector('meta[property="og:site_name"], meta[name="application-name"]')?.content?.slice(0, 128),
      browser: /Firefox\//.test(navigator.userAgent) ? "firefox" : /Chrome\//.test(navigator.userAgent) ? "chrome" : /Safari\//.test(navigator.userAgent) ? "safari" : "other",
      platform: /Mac/.test(navigator.platform) ? "mac" : "other",
    };
  };
  const publish = () => {
    const mine = ++generation;
    frame.contentWindow?.postMessage(facts(), page.origin);
    // Read the site's icon at each publication, not at a private interval edge.
    const icon = document.querySelector('link[rel~="icon"]')?.href;
    if (!icon) return;
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.onload = () => {
      if (mine !== generation) return;
      try {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 64;
        canvas.getContext("2d").drawImage(image, 0, 0, 64, 64);
        const png = canvas.toDataURL("image/png").split(",")[1];
        if (png.length <= 10924) frame.contentWindow?.postMessage({ ...facts(), icon: png }, page.origin);
      } catch { /* A tainted or oversized icon is absent, not a URL to fetch elsewhere. */ }
    };
    image.src = icon;
  };
  frame.addEventListener("load", publish);
  for (const type of ["focus", "blur", "pageshow"]) addEventListener(type, publish);
  document.addEventListener("visibilitychange", publish);
  new MutationObserver(publish).observe(document.head, {
    subtree: true, childList: true, attributes: true, attributeFilter: ["content", "href", "rel"],
  });
  const show = () => document.body.append(frame);
  if (document.body) show(); else addEventListener("DOMContentLoaded", show);
})();
