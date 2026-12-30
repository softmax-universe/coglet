// API names map to the shared compact catalog; never normalize saved unknown names.
import { bears, schemes } from "./catalog.js";
export const DEFAULT = { avatar: "classic", colors: "original", outfit: null };
export const ROUTE = "/v1/connect/appearance";
export function selectionOf(choice) {
  const id = choice?.avatar === "classic" ? 1 : Number(choice?.avatar);
  return { bear: bears.some(b => String(b.id) === choice?.avatar) ? id : 1,
    scheme: schemes.some(s => s.name === choice?.colors) ? choice.colors : "original" };
}
export function apply(bear, choice) { bear.appearance = selectionOf(choice); }
export async function wear(bear) {
  const answer = await fetch(ROUTE).catch(() => undefined);
  if (!answer?.ok) return;
  const choice = await answer.json().catch(() => undefined);
  if (choice) apply(bear, choice);
}
