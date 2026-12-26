// Softmax Connect. Any page, on any site, includes this one script from Cogora's
// public host:
//
//   <script src="https://HOST/runtime/js/connect.js" async></script>
//
// It shows a frame in the corner with ../connect.html, where the visitor talks to
// their Cogent, or to one that would like to be adopted. The page around it cannot see
// into the frame, and is only told how much room it needs.
(() => {
  const page = new URL("../connect.html", document.currentScript.src);
  const frame = document.createElement("iframe");
  frame.src = page;
  frame.title = "Your Cogent";
  // For talking on a page of Cogora's host. On other sites the bear does not listen.
  frame.allow = "microphone";
  // The page in it has the same color scheme. Otherwise its background is opaque.
  // Not in rem, which is whatever the site around it says.
  frame.style.cssText = `position: fixed; right: 0; bottom: 0; width: min(100vw, 304px); height: 0;
    max-height: 100vh; border: 0; z-index: 2147483000; background: none; color-scheme: light;`;
  addEventListener("message", ({ source, origin, data }) => {
    if (source !== frame.contentWindow || origin !== page.origin) return;
    if (data?.cogent === "hidden") frame.remove();
    if (Number.isFinite(data?.height)) frame.style.height = `${data.height}px`;
  });
  const show = () => document.body.append(frame);
  if (document.body) show(); else addEventListener("DOMContentLoaded", show);
})();
