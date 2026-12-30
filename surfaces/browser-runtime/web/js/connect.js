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
  const presenceOnly = script.dataset?.presenceOnly !== undefined;
  const page = new URL(presenceOnly ? "../presence.html" : "../connect.html", script.src);
  const reads = !presenceOnly && script.dataset?.look !== undefined && /^https?:/.test(location.origin);
  // The frame takes a look only from this origin.
  if (reads) page.hash = `look=${encodeURIComponent(location.origin)}`;
  const frame = document.createElement("iframe");
  frame.src = page;
  frame.title = "Your Cogent";
  // The page in it has the same color scheme. Otherwise its background is opaque.
  // Not in rem, which is whatever the site around it says.
  frame.style.cssText = `position: fixed; right: 0; bottom: 0; width: min(100vw, 304px); height: 0;
    max-height: 100vh; border: 0; z-index: 2147483000; background: none; color-scheme: light;`;
  if (presenceOnly) {
    frame.title = "";
    frame.tabIndex = -1;
    frame.setAttribute("aria-hidden", "true");
    // Keep a live document (not display:none), without pixels or a focus target.
    frame.style.cssText = "position: fixed; width: 0; height: 0; border: 0; pointer-events: none;";
  }
  let loaded; // look.js, once somebody asks
  const load = () => loaded ??= new Promise((resolve, reject) => {
    const look = document.createElement("script");
    look.src = new URL("look.js", script.src);
    look.onload = resolve;
    look.onerror = () => { loaded = undefined; look.remove(); reject(); };
    document.head.append(look);
  });
  addEventListener("message", ({ source, origin, data }) => {
    if (presenceOnly || source !== frame.contentWindow || origin !== page.origin) return;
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
  // The chosen asset must itself be a bounded, static PNG, not just something
  // the browser can rasterize. Neither its address nor failed bytes leave here.
  const chosenIcon = async (address) => {
    const url = new URL(address, document.baseURI);
    if (!["https:", "http:", "data:"].includes(url.protocol)) throw new Error("icon scheme");
    const response = await fetch(url, { credentials: "omit", signal: AbortSignal.timeout(3000) });
    if (!response.ok || !response.body) throw new Error("icon unavailable");
    const reader = response.body.getReader(), chunks = [];
    let size = 0;
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.length;
        if (size > 8192) throw new Error("icon size");
        chunks.push(value);
      }
    } finally { await reader.cancel(); }
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
    const view = new DataView(bytes.buffer);
    if (size < 33 || view.getUint32(0) !== 0x89504e47 || view.getUint32(4) !== 0x0d0a1a0a ||
        view.getUint32(8) !== 13 || view.getUint32(12) !== 0x49484452 ||
        view.getUint32(16) < 1 || view.getUint32(16) > 128 ||
        view.getUint32(20) < 1 || view.getUint32(20) > 128) throw new Error("icon PNG bounds");
    for (let at = 8; at < size;) {
      if (at + 12 > size) throw new Error("icon chunk");
      const length = view.getUint32(at), kind = view.getUint32(at + 4);
      if (length > size - at - 12 || kind === 0x6163544c) throw new Error("icon chunk/animation");
      at += length + 12;
    }
    return URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
  };
  const rasterIcon = (icon) => new Promise((resolve, reject) => {
    const image = new Image();
    image.crossOrigin = "anonymous";
    const timer = setTimeout(() => reject(new Error("icon timeout")), 3000);
    image.onerror = () => { clearTimeout(timer); reject(new Error("icon decode")); };
    image.onload = () => {
      clearTimeout(timer);
      try {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 64;
        canvas.getContext("2d").drawImage(image, 0, 0, 64, 64);
        const png = canvas.toDataURL("image/png").split(",")[1];
        const size = png.length * 3 / 4 - (png.endsWith("==") ? 2 : png.endsWith("=") ? 1 : 0);
        if (size > 8192) throw new Error("icon output size");
        resolve(png);
      } catch (error) { reject(error); }
    };
    image.src = icon;
  });
  let icon, description;
  const describe = () => ({
    name: facts().name,
    // Base changes can change a relative configured choice as well.
    icon: JSON.stringify([script.dataset?.icon, script.dataset?.icon ? document.baseURI : undefined,
      document.querySelector('link[rel~="icon"]')?.href]),
  });
  const publish = async () => {
    description = describe();
    icon = undefined;
    const mine = ++generation;
    frame.contentWindow?.postMessage(facts(), page.origin);
    // Read on the same public events, never on a private listener interval edge.
    let png, chosen;
    try {
      if (script.dataset?.icon) {
        chosen = await chosenIcon(script.dataset.icon);
        png = await rasterIcon(chosen);
      }
    } catch { /* Missing, blocked or invalid choice falls back to the favicon. */ }
    finally { if (chosen) URL.revokeObjectURL(chosen); }
    if (mine !== generation) return;
    if (!png) {
      const favicon = document.querySelector('link[rel~="icon"]')?.href;
      if (favicon) try { png = await rasterIcon(favicon); } catch { /* Use a first-letter tile. */ }
    }
    if (png && mine === generation) {
      icon = png;
      frame.contentWindow?.postMessage({ ...facts(), icon }, page.origin);
    }
  };
  frame.addEventListener("load", publish);
  for (const type of ["focus", "blur", "pageshow"]) addEventListener(type, publish);
  document.addEventListener("visibilitychange", publish);
  new MutationObserver((records) => {
    // Compare selected inputs, not every head edit (titles/styles/scripts).
    // A record-less callback retains the explicit full-refresh seam.
    const next = describe();
    if (!records || !description || next.icon !== description.icon) return publish();
    if (next.name !== description.name) {
      description = next;
      frame.contentWindow?.postMessage({ ...facts(), icon }, page.origin);
    }
  }).observe(document.head, {
    subtree: true, childList: true, attributes: true,
    attributeFilter: ["content", "href", "rel", "name", "property", "data-icon"],
  });
  const show = () => document.body.append(frame);
  if (document.body) show(); else addEventListener("DOMContentLoaded", show);
})();
