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
export function apply(bear, choice) {
  if (!choice) return;
  revisions.set(bear, (revisions.get(bear) ?? 0) + 1);
  bear.appearance = selectionOf(choice);
}
export async function wear(bear) {
  const revision = (revisions.get(bear) ?? 0) + 1;
  revisions.set(bear, revision);
  const answer = await fetch(ROUTE).catch(() => undefined);
  if (!answer?.ok) return;
  const choice = await answer.json().catch(() => undefined);
  if (revisions.get(bear) === revision) apply(bear, choice);
}
