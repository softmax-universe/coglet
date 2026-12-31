// The playground as a site that coglets can use: its page adapter, and the coglet that
// serves it (guests/page_bridge.rs).

/** `bear` is the page's `<coglet-babybear>`: both go by what it shows and does. */
export const pageAdapter = (bear) => ({
  describe: () => {
    let text = bear.page(false, false);
    const encoder = new TextEncoder();
    if (encoder.encode(text).length > 12 * 1024) {
      let room = 12 * 1024;
      text = [...text].filter(char => { room -= encoder.encode(char).length; return room >= 0; }).join("");
    }
    return { text };
  },
  async act({ payload_json }) {
    if (typeof payload_json !== "string" || new TextEncoder().encode(payload_json).length > 16 * 1024)
      throw new Error("payload_json exceeds 16 KiB");
    const { lines: wanted } = JSON.parse(payload_json);
    if (!Array.isArray(wanted)) throw new Error("payload_json needs a list of lines");
    const lines = wanted.filter((line) => typeof line === "string" && line.length <= 4096).slice(0, 40);
    const missed = await bear.act(lines);
    // Only the start of each missed line, so that the answer stays within its 16 KiB.
    return { payload_json: JSON.stringify({ did: lines.length - missed.length, missed: missed.map((line) => line.slice(0, 100)) }) };
  },
});

/** Runs the site coglet on each connection of an account whose Cogora knows page adapters,
 *  whichever face shows. `begun` resolves when `signedIn` can tell. */
export function serveSite({ watch, begun, signedIn }) {
  let tab; // the runtime that is connected now
  watch(async ({ event, runtime, features }) => {
    if (event === "disconnected" || event === "terminated" || event === "signed-out") tab = undefined;
    if (event !== "connected") return;
    tab = runtime;
    if (!features?.includes("page-adapter-v1")) return;
    await begun;
    if (!signedIn() || tab !== runtime) return;
    try {
      const response = await fetch(`/v1/runtimes/${runtime}/page`, { method: "POST", headers: { "content-type": "application/json" } });
      if (!response.ok) console.warn(`Coglets cannot use this page: ${response.status}`);
    } catch (error) { console.warn(`Coglets cannot use this page: ${error}`); }
  });
}
