// The looks that a person can choose for their Cogent. Cogora keeps the choice
// (/v1/connect/appearance, crates/cogorad/src/connect/appearance.rs): an avatar, colors and
// an outfit, each by name. A name that is not known here draws as today's Babybear does,
// and stays saved.

/** Only today's bear can be drawn here yet, and there are no outfits. */
export const AVATARS = [{ id: "classic", name: "Babybear" }];

/** By role, never by bear. `brow` contrasts with `main`, so that a face on dark fur shows. */
const colors = (main, ear, inner, muzzle, nose, pad, iris, blush, brow) =>
  ({ main, ear, inner, muzzle, nose, pad, iris, blush, brow });
export const COLORS = [
  { id: "original", name: "Original" },
  { id: "tuxedo", name: "Tuxedo", colors: colors(0x29292d, 0x29292d, 0xdcdcda, 0xf8f8f6, 0x101012, 0xe9e9e7, 0x4c4c55, 0x8a6469, 0xf0f0ee) },
  { id: "panda", name: "Panda", colors: colors(0xf4f4f1, 0x252528, 0x55555b, 0xffffff, 0x141416, 0x8a8a90, 0x2a2a2e, 0xe9b3b3, 0x2b2b2f) },
  { id: "cocoa", name: "Hot cocoa", colors: colors(0x7a4a30, 0x7a4a30, 0xe2ab84, 0xfbead0, 0x2c1812, 0xe2ab84, 0x6a3a1e, 0xd97e66, 0xf0d0a4) },
  { id: "blossom", name: "Blossom", colors: colors(0xf5b3c4, 0xf5b3c4, 0xee8ba6, 0xfff4f0, 0x8a3a55, 0xee8ba6, 0x5a2238, 0xf2708e, 0xb85a7c) },
  { id: "mint", name: "Mint chip", colors: colors(0xa3d3c0, 0xa3d3c0, 0xf7ad98, 0xfbfaf0, 0x4a3228, 0xf7ad98, 0x2c2a22, 0xf59a8a, 0x3f7862) },
  { id: "midnight", name: "Midnight", colors: colors(0x2f3f78, 0x2f3f78, 0xf2c25c, 0xf3ecd8, 0x171c3a, 0xf2c25c, 0x4a62c0, 0xd9789a, 0xc3cdf2) },
  { id: "sunshine", name: "Sunshine", colors: colors(0xf6c544, 0xf6c544, 0xf58f4e, 0xfff6dc, 0x5a2f18, 0xf58f4e, 0x3a2010, 0xf58a5c, 0xa8641a) },
];

export const DEFAULT = { avatar: "classic", colors: "original", outfit: null };

/** What the bear is drawn with, or undefined for its own. */
export const paletteOf = (choice) => COLORS.find(({ id }) => id === choice?.colors)?.colors;

/** Whether fur of this color is so dark that dark lines would not show on it. */
export const dark = (rgb) => 0.3 * (rgb >> 16 & 255) + 0.59 * (rgb >> 8 & 255) + 0.11 * (rgb & 255) < 100;

export const ROUTE = "/v1/connect/appearance";

/** Gives `bear`, a <coglet-babybear>, the colors that were saved. It keeps its own if
 *  nothing was, or if it cannot be asked. */
export async function wear(bear) {
  const answer = await fetch(ROUTE).catch(() => undefined);
  if (answer?.ok) bear.colors = paletteOf(await answer.json().catch(() => undefined));
}
