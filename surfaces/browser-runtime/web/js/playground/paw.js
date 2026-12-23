// The bear's paw, which reaches out of its corner to do what the bear says it does.
import { PAW } from "./art.js";

const calm = matchMedia("(prefers-reduced-motion: reduce)");
export class Paw {
  #element; #at; #home;
  constructor() {
    this.#element = Object.assign(document.createElement("i"), { className: "paw", innerHTML: PAW, hidden: true });
    this.#element.setAttribute("aria-hidden", "true");
    document.body.append(this.#element);
  }
  #turn([x, y]) { return Math.atan2(x - this.#home[0], this.#home[1] - y) * 0.6; }
  #style([x, y], size = 1) { return { transform: `translate(${x}px, ${y}px) translate(-50%, -30%) rotate(${this.#turn([x, y])}rad) scale(${size})` }; }
  async #go(to, seconds, easing = "cubic-bezier(.3,.1,.2,1)") {
    if (calm.matches) { this.#at = to; return; }
    await this.#element.animate([this.#style(this.#at), this.#style(to)], { duration: seconds * 1000, easing, fill: "forwards" }).finished;
    this.#at = to;
  }
  /** From the bear, or from where the paw is, to the middle of `target`. */
  async reach(bear, target, pace) {
    const head = bear.head();
    this.#home = [(head.left + head.right) / 2, head.bottom];
    if (this.#element.hidden) { this.#at = this.#home; this.#element.hidden = calm.matches; }
    const { left, top, width, height } = target.getBoundingClientRect();
    const to = [left + width / 2, top + height / 2];
    await this.#go(to, pace * Math.min(0.9, 0.3 + Math.hypot(to[0] - this.#at[0], to[1] - this.#at[1]) / 1600));
  }
  carry(to, seconds) { return this.#go(to, seconds, "ease-in-out"); }
  async press() {
    if (calm.matches) return;
    await this.#element.animate([this.#style(this.#at), this.#style(this.#at, 0.8), this.#style(this.#at)], { duration: 200 }).finished;
  }
  async rest() {
    if (this.#element.hidden) return;
    await this.#go(this.#home, 0.5);
    this.#element.hidden = true;
  }
}
