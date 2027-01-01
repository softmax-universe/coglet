// API names map to the shared compact catalog; never normalize saved unknown names.
import { bears, schemes } from "./catalog.js";
export const DEFAULT = { avatar: "classic", colors: "original", outfit: null };
export const ROUTE = "/v1/connect/appearance";
/** The catalog ID that an API avatar stands for, or undefined if it is not known here. */
export function bearOf(avatar) {
  return avatar === "classic" ? 1 : bears.find(b => avatarOf(b) === avatar)?.id;
}
export const avatarOf = bear => bear.name.toLowerCase();
export function selectionOf(choice) {
  return { bear: bearOf(choice?.avatar) ?? 1,
    scheme: schemes.some(s => s.name === choice?.colors) ? choice.colors : "original",
    outfit: choice?.outfit ?? null };
}
// A newer account load/save invalidates reads already in flight for this face.
const revisions = new WeakMap();
// The newest revision of the account's looks on this face. Not the count of requests above.
const serverRevisions = new WeakMap();
export function apply(bear, choice) {
  if (!choice) return;
  if (typeof choice.revision === "number") {
    if (choice.revision < serverRevisions.get(bear)) return; // A slow read of older looks.
    serverRevisions.set(bear, choice.revision);
  }
  revisions.set(bear, (revisions.get(bear) ?? 0) + 1);
  bear.appearance = selectionOf(choice);
}
async function read() {
  const answer = await fetch(ROUTE).catch(() => undefined);
  if (answer?.ok) return answer.json().catch(() => undefined);
}
export async function wear(bear) {
  const revision = (revisions.get(bear) ?? 0) + 1;
  revisions.set(bear, revision);
  const choice = await read();
  if (revisions.get(bear) === revision) apply(bear, choice);
}
// Tabs of this browser tell each other at once, also without a runtime connection.
let channel;
const tabs = () => typeof BroadcastChannel === "function"
  ? channel ??= new BroadcastChannel("cogent-appearance-v1") : undefined;
export function broadcast(choice) { tabs()?.postMessage(choice); }
/** Wears looks saved elsewhere, unless this face has them or newer ones already. */
export function receiveAppearance(bear, choice, onRemote) {
  if (!choice || choice.revision <= (serverRevisions.get(bear) ?? -1)) return;
  apply(bear, choice);
  onRemote?.(choice);
}
/** Keeps a page's face up to date: by other tabs, by what Cogora pushes to the runtime
 *  (`coglet-runtime.js`), and by reading once connected, for what was missed meanwhile. */
export function follow(bear, { watch, watchAppearance }, onRemote) {
  const receive = choice => receiveAppearance(bear, choice, onRemote);
  const other = tabs();
  if (other) other.onmessage = ({ data }) => receive(data);
  watchAppearance(receive);
  watch(({ event }) => { if (event === "connected") void read().then(receive); });
}
