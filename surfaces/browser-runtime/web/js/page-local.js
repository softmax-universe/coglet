// Current facts of a top-level runtime page. Collection and icon reads depend
// only on public page events, never on a private reporting interval.
export function localPage(publish, ownDocument = document) {
  let focused = ownDocument.hasFocus(), focusedAt = Date.now(), generation = 0;
  const facts = () => {
    const focus = ownDocument.hasFocus();
    if (focus && !focused) focusedAt = Date.now();
    focused = focus;
    return {
      site: location.origin,
      name: ownDocument.querySelector('meta[property="og:site_name"], meta[name="application-name"]')?.content?.slice(0, 128),
      visible: !ownDocument.hidden, focused, focused_at: focusedAt,
      browser: /Firefox\//.test(navigator.userAgent) ? "firefox" : /Chrome\//.test(navigator.userAgent) ? "chrome" : /Safari\//.test(navigator.userAgent) ? "safari" : "other",
      platform: /Mac/.test(navigator.platform) ? "mac" : "other",
    };
  };
  let cachedIcon, description;
  const describe = () => ({
    name: facts().name,
    icon: ownDocument.querySelector('link[rel~="icon"]')?.href,
  });
  const update = () => {
    description = describe();
    cachedIcon = undefined;
    const mine = ++generation;
    publish(facts());
    const icon = description.icon;
    if (!icon) return;
    const image = new Image();
    image.crossOrigin = "anonymous";
    const timer = setTimeout(() => { image.onload = image.onerror = null; }, 3000);
    image.onerror = () => clearTimeout(timer);
    image.onload = () => {
      clearTimeout(timer);
      if (mine !== generation) return;
      try {
        const canvas = ownDocument.createElement("canvas");
        canvas.width = canvas.height = 64;
        canvas.getContext("2d").drawImage(image, 0, 0, 64, 64);
        const png = canvas.toDataURL("image/png").split(",")[1];
        const size = png.length * 3 / 4 - (png.endsWith("==") ? 2 : png.endsWith("=") ? 1 : 0);
        if (size <= 8192) {
          cachedIcon = png;
          publish({ ...facts(), icon: cachedIcon });
        }
      } catch { /* An unavailable favicon leaves the first-letter tile. */ }
    };
    image.src = icon;
  };
  for (const type of ["focus", "blur", "pageshow"]) addEventListener(type, update);
  ownDocument.addEventListener("visibilitychange", update);
  new MutationObserver((records) => {
    const next = describe();
    if (!records || !description || next.icon !== description.icon) return update();
    if (next.name !== description.name) {
      description = next;
      publish({ ...facts(), icon: cachedIcon });
    }
  }).observe(ownDocument.head, {
    subtree: true, childList: true, attributes: true,
    attributeFilter: ["content", "href", "rel", "name", "property"],
  });
  update();
}
