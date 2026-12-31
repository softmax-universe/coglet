// Stable IDs shared with BearKit. Storage is optional (embedded/private pages may deny it).
import { bears, schemes } from "./catalog.js";
import { outfits } from "./wear.js";
export const KEY = "babybear-appearance-v1";
export function selection(value = {}) {
  return {
    bear: bears.some(b => b.id === value?.bear) ? value.bear : 1,
    scheme: schemes.some(s => s.name === value?.scheme) ? value.scheme : "original",
    ...(value && Object.hasOwn(value, "outfit") ? { outfit: value.outfit } : {}),
  };
}
export function load(storage) {
  try { return selection(JSON.parse(storage.getItem(KEY))); } catch { return selection(); }
}
export function save(storage, value) {
  // Partial palette/bear saves must not erase a newer client's outfit name.
  const previous = load(storage);
  const chosen = selection({ ...previous, ...value });
  try { storage.setItem(KEY, JSON.stringify(chosen)); } catch { /* Still usable without storage. */ }
  return chosen;
}
export function appearance(value) {
  const chosen = selection(value), bear = bears.find(b => b.id === chosen.bear);
  const scheme = schemes.find(s => s.name === chosen.scheme);
  const colors = { ...bear.palette, ...scheme.colors };
  // A scheme's body color also owns limbs unless it supplies an explicit contrast.
  for (const role of ["ear", "arm", "foot"]) colors[role] = scheme.colors?.[role] ?? scheme.colors?.main ?? bear.palette[role];
  return { ...bear, colors, legacy: chosen.bear === 1 && chosen.scheme === "original" };
}
/** Native selects keep keyboard and screen-reader behavior, with no preview canvases. */
export function picker(host, chosen, change) {
  const box = document.createElement("details");
  box.setAttribute("part", "appearance");
  // Retargeted shadow clicks would otherwise poke the bear through the page adapter.
  box.addEventListener("click", event => event.stopPropagation());
  const summary = document.createElement("summary");
  summary.textContent = "Bear appearance";
  box.append(summary);
  for (const [key, label, values] of [["bear", "Bear", bears.map(b => [b.id, b.name])],
    ["scheme", "Palette", schemes.map(s => [s.name, s.label])],
    ["outfit", "Outfit", [["", "None"], ...outfits,
      ...(chosen.outfit && !outfits.some(([n]) => n === chosen.outfit) ? [[chosen.outfit, `${chosen.outfit} (unavailable)`]] : [])]]]) {
    const row = document.createElement("label"), select = document.createElement("select");
    row.textContent = `${label} `;
    select.setAttribute("aria-label", label);
    for (const [value, text] of values) {
      const option = document.createElement("option");
      option.value = value; option.textContent = text;
      select.append(option);
    }
    select.value = chosen[key] ?? "";
    select.addEventListener("change", () => {
      chosen = selection({ ...chosen, [key]: key === "bear" ? Number(select.value) : key === "outfit" ? select.value || null : select.value });
      change(chosen);
    });
    row.append(select); box.append(row);
  }
  host.append(box);
  return chosen;
}
