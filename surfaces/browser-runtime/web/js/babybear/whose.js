/** The path of the person's own Cogent as Cogora says it: `/v1/connect/cogent` behind Access,
 *  and `/v1/connect` on the public host. `otherwise` where Cogora names none. */
export async function whose(cogora, otherwise) {
  for (const route of ["/v1/connect/cogent", "/v1/connect"]) {
    try {
      const answer = await fetch(new URL(route, cogora), { credentials: "include", signal: AbortSignal.timeout(5000) });
      if (!answer.ok) continue;
      const said = await answer.json();
      const path = said.path ?? said.cogent;
      if (typeof path === "string" && path.startsWith("/")) return path;
    } catch { /* Not there, or not from Cogora. */ }
  }
  return otherwise;
}
