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
    scheme: schemes.some(s => s.name === choice?.colors) ? choice.colors : "original" };
}
// The service answers the default also where nobody chose: this origin's pick stays then.
export function apply(bear, choice) {
  if (choice && (choice.avatar !== DEFAULT.avatar || choice.colors !== DEFAULT.colors)) bear.appearance = selectionOf(choice);
}
export async function wear(bear) {
  const answer = await fetch(ROUTE).catch(() => undefined);
  if (!answer?.ok) return;
  const choice = await answer.json().catch(() => undefined);
  apply(bear, choice);
}
