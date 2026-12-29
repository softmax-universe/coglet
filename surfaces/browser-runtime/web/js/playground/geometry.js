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
    const landmarks = { player: "player", string: "line", lamp: "lamp", window: "sky" };
    const id = Object.hasOwn(landmarks, name ?? "") ? landmarks[name] : undefined;
    const element = id ? document.getElementById(id) : Object.hasOwn(this.things, name ?? "") ? this.things[name] : undefined;
    return visible(element) ? element : undefined;
  }
  point(x, y) {
    const r = box(this.world);
    return [(x - r.left) / r.width * 100, (y - r.top) / r.height * 100];
  }
  snapshot(signs = []) {
    const entries = [];
    const add = (name, element, role, text = "", state = "") => {
      if (!visible(element) || entries.length >= 32) return;
      const r = box(element), a = this.point(r.left, r.top), b = this.point(r.right, r.bottom);
      entries.push({ name, role, text: text.slice(0, 100), state, box: [...a, ...b].map(n => +n.toFixed(2)) });
    };
    for (const name of ["player", "string", "lamp", "window"]) {
      if (name === "window" && this.world.dataset.place !== "den") continue;
      const e = this.target(name);
      add(name, e, name === "player" || name === "lamp" ? "button" : "landmark", "", name === "lamp" ? (this.world.classList.contains("lit") ? "on" : "off") : name === "player" ? (this.world.classList.contains("music") ? "playing" : "off") : "");
    }
    for (const [name, e] of Object.entries(this.things)) add(name, e, "button", "", e.classList.contains("worn") ? "worn" : e.getAttribute("aria-description") ?? "");
    // Caller supplies privacy-filtered text, not textContent from the live sign.
    for (const [name, e, text] of signs) add(name, e, "sign", text);
    return JSON.stringify(entries);
  }
  // A point on the actual SVG path, transformed through its live screen matrix.
  stringPoint(fraction) {
    const path = this.target("string")?.querySelector("path");
    if (!path) return;
    const p = path.getPointAtLength(path.getTotalLength() * fraction);
    return new DOMPoint(p.x, p.y).matrixTransform(path.getScreenCTM());
  }
  goal(thing, relation, target) {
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
    if (relation === "on") return this.point(t.left + t.width / 2, t.top - r.height / 2);
  }
}
