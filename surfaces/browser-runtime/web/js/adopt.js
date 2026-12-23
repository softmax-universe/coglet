// Adopting the visitor's Cogent: Softmax's own page, in a window of its own, signs them in
// or creates the account.

/** Resolves once the browser has the account's session. Throws with what to tell them.
 *  Only a click may open a window, so call it from one. */
export async function adopt({ name = "" } = {}) {
  void name; // Nothing on the way shows it yet.
  const call = (path, body) => fetch(`/v1/connect${path}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: body && JSON.stringify(body),
  });
  const shown = open("", "softmax-connect", "popup,width=480,height=720");
  if (!shown) throw new Error("Please allow this page to open a window, and try again.");
  const before = await (await fetch("/v1/connect")).json();
  const asked = await call("/sign-in").catch(() => undefined);
  if (!asked?.ok) { shown.close(); throw new Error("I cannot reach Softmax right now. Please try again."); }
  shown.location = (await asked.json()).url;
  await new Promise((resolve, reject) => addEventListener("message", async function claims({ origin, data }) {
    if (origin !== location.origin || typeof data?.connected !== "string") return;
    removeEventListener("message", claims);
    if ((await call("/claim", { ticket: data.connected })).ok) resolve();
    else reject(new Error("That did not work. Please try again."));
  }));
  const now = await (await fetch("/v1/connect")).json();
  location.hash = now.cogent === before.cogent ? "adopted" : "welcome-back";
  location.reload();
}
