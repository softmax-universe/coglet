// Read only the room's fixed landmarks and offered things, never arbitrary selectors or
// descendant text. In particular, pasted text and private rewrites are not DOM input.
const box = (element) => element.getBoundingClientRect();
const visible = (element) => {
  if (!element || !element.checkVisibility()) return false;
  const r = box(element);
  return r.width > 0 && r.height > 0;
};
export class Geometry {
  constructor(world, things, pictures) { Object.assign(this, { world, things, pictures }); }
  target(name) {
    if (name === "window" && this.world.dataset.place !== "den") return;
    const landmarks = { player: "player", string: "line", lamp: "lamp", window: "sky" };
    const id = Object.hasOwn(landmarks, name ?? "") ? landmarks[name] : undefined;
    const element = id ? document.getElementById(id) : Object.hasOwn(this.things, name ?? "") ? this.things[name] : undefined;
    return visible(element) ? element : undefined;
  }
  point(x, y) {
    const r = box(this.world);
    return [(x - r.left) / r.width * 100, (y - r.top) / r.height * 100];
  }
  /** `name role left top right bottom [state]` of each, in whole world X Y. It is short,
   *  because the Cogent reads only so much of a page. `signs` are `[name, element]`: their
   *  words are elsewhere in the page's description, without the private ones. */
  snapshot(signs = []) {
    const entries = [];
    const add = (name, element, role, state) => {
      if (!visible(element) || entries.length >= 32) return;
      const r = box(element), at = [...this.point(r.left, r.top), ...this.point(r.right, r.bottom)];
      entries.push([name, role, ...at.map(Math.round), state].filter((part) => part !== undefined && part !== "").join(" "));
    };
    const on = (name) => this.world.classList.contains(name);
    const states = { lamp: on("lit") ? "on" : "off", player: on("music") ? "playing" : "off" };
    for (const name of ["player", "string", "lamp", "window"]) {
      if (name === "window" && this.world.dataset.place !== "den") continue;
      add(name, this.target(name), Object.hasOwn(states, name) ? "button" : "landmark", states[name]);
    }
    for (const [name, e] of Object.entries(this.things)) add(name, e, "button", e.classList.contains("worn") ? "worn" : undefined);
    for (const [name, e] of signs) add(name, e, "sign");
    return entries.join("; ");
  }
  // A point on the actual SVG path, transformed through its live screen matrix.
  stringPoint(fraction) {
    const path = this.target("string")?.querySelector("path");
    if (!path) return;
    const p = path.getPointAtLength(path.getTotalLength() * fraction);
    return new DOMPoint(p.x, p.y).matrixTransform(path.getScreenCTM());
  }
  // Contact anchors belong to the drawing, not its padded button/viewBox. Live SVG
  // matrices include responsive scaling and the depth/size of a movable support.
  anchor(element, kind) {
    const mark = element.querySelector(`[data-${kind}]`);
    if (!mark) return;
    const [x, y] = mark.dataset[kind].split(" ").map(Number);
    if (element.classList.contains("thing") && mark.tagName.toLowerCase() === "svg") {
      // Ignore decorative bob/hover while planning contact; resting stops them.
      const r = box(element), v = mark.viewBox.baseVal;
      return { x: r.left + x / v.width * r.width, y: r.top + y / v.height * r.height };
    }
    return new DOMPoint(x, y).matrixTransform(mark.getScreenCTM());
  }
  goal(thing, relation, target) {
    // The window is descriptive, not a shelf: do not offer impossible contact above it.
    if (target === "window") return;
    const e = this.things[thing], dest = this.target(target);
    if (!e || !dest || e === dest) return;
    const r = box(e), t = box(dest);
    if (target === "string") {
      if (relation !== "on" || !this.pictures.includes(thing)) return;
      const p = this.stringPoint(0.1 + 0.8 * this.pictures.indexOf(thing) / Math.max(1, this.pictures.length - 1));
      if (!p) return;
      // Tape's centre is at 50%, 1.5% of the photo, about which the photo tilts.
      const photo = e.querySelector(".photo"), h = photo.offsetHeight * r.width / e.offsetWidth;
      const angle = parseFloat(photo.style.getPropertyValue("--tilt")) * Math.PI / 180;
      const dx = -Math.sin(angle) * h * 0.075, dy = Math.cos(angle) * h * 0.075 - h * 0.06;
      return this.point(p.x - dx, p.y + r.height / 2 - dy);
    }
    if (relation === "beside") return this.point(t.right + r.width / 2 + 8, t.bottom - r.height / 2);
    if (relation === "on") {
      const support = this.anchor(dest, "support") ?? { x: t.left + t.width / 2, y: t.top };
      const foot = this.anchor(e, "foot") ?? { x: r.left + r.width / 2, y: r.bottom };
      return this.point(support.x - (foot.x - r.left - r.width / 2), support.y - (foot.y - r.top - r.height / 2));
    }
  }
}
