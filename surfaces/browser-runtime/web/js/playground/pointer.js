// What the person points at, so that their Cogent knows what "this" is. Only what is on
// this page counts, it is never stored, and it goes to the Cogent only with a question or
// a remark, as a few words.
import { PICTURES, TOYS } from "./art.js";

const LONG = 60_000, MOST = 40;
const THINGS = { ...TOYS, ...PICTURES };
const quote = (text, most = 60) => { const all = text.replace(/\s+/g, " ").trim(); return `“${all.length > most ? `${all.slice(0, most).toWellFormed()}…` : all}”`; };
const inside = (element, x, y) => {
  const { left, right, top, bottom } = element?.getBoundingClientRect() ?? {};
  return x >= left && x <= right && y >= top && y <= bottom;
};

/** The word of a text below a point, with a few around it. */
function words(x, y) {
  const found = document.caretPositionFromPoint?.(x, y);
  const [node, at] = found ? [found.offsetNode, found.offset] : (({ startContainer, startOffset } = {}) => [startContainer, startOffset])(document.caretRangeFromPoint?.(x, y) ?? undefined);
  if (node?.nodeType !== Node.TEXT_NODE) return "";
  const text = node.data, from = text.lastIndexOf(" ", Math.max(0, at - 1)) + 1, to = (text.indexOf(" ", at) + 1 || text.length + 1) - 1;
  const word = text.slice(from, to).trim();
  return word ? `, at the word ${quote(word)} in ${quote(text.slice(Math.max(0, from - 40), to + 40), 120)}` : "";
}

export class Pointer {
  #world = document.getElementById("world"); #on = []; #spoke; #home;

  /** `home()` says whether this is the den. */
  constructor(home) {
    this.#home = home;
    let next;
    const at = (event) => { next ??= requestAnimationFrame(() => { next = undefined; this.#moved(event); }); };
    addEventListener("pointermove", at, { passive: true });
    addEventListener("pointerdown", (event) => this.#moved(event), { passive: true, capture: true });
    document.documentElement.addEventListener("pointerleave", () => this.#left());
    // Option is held while they speak. What counts is what they point at then.
    addEventListener("keydown", ({ key, repeat }) => { if (key === "Alt" && !repeat) this.#spoke = { from: performance.now(), to: Infinity }; }, true);
    addEventListener("keyup", ({ key }) => { if (key === "Alt" && this.#spoke) this.#spoke.to = performance.now(); }, true);
  }

  #left() { const last = this.#on.at(-1); if (last) last.to = Math.min(last.to, performance.now()); }
  #moved({ clientX: x, clientY: y }) {
    const element = document.elementFromPoint(x, y);
    // On its way to the bear and its field, the pointer still means what it was on before.
    const what = !element || element.closest("coglet-babybear, #box") ? undefined : this.name(element, x, y);
    const last = this.#on.at(-1);
    if (what && last?.to === Infinity && last.key === what.key) { Object.assign(last, what); return; }
    this.#left();
    if (!what) return;
    this.#on.push({ ...what, from: performance.now(), to: Infinity });
    if (this.#on.length > MOST) this.#on.shift();
  }

  /** What is at a point: `key` is the same for the same thing, `text` says it, `more` what
   *  words are there, and `thing` is whether the page tells about clicks on it already. */
  name(element, x, y) {
    const on = (selector) => element.closest(selector);
    if (on("#diary, #settings, #activity-log, #growth")) return undefined; // Never retain private owner text in pointer history.
    const thing = on("[data-thing]")?.dataset.thing;
    if (thing) return { key: thing, text: `${thing} (${THINGS[thing].about})`, thing: true };
    if (on("#lamp")) return { key: "lamp", text: "the lamp", thing: true };
    if (on("#player")) return { key: "player", text: "the record player", thing: true };
    const control = on("#controls .control");
    if (control) {
      const button = on("button[value]");
      const text = `the control ${quote(control.querySelector("span").textContent)}${button ? `, ${button.value}` : ""}`;
      return { key: text, text, thing: true };
    }
    const button = on("button, a");
    if (button) return { key: button.textContent, text: "a button", more: ` ${quote(button.textContent)}`, thing: true };
    if (on("#own")) return { key: "own", text: "their own text" };
    if (on("#text")) return { key: "text", text: "the text that is open", more: words(x, y) };
    const said = on("#notes li, h1, h2, h3, p, label, li");
    if (said) return { key: said.textContent, text: on("#notes") ? "a note of yours" : "words of the page", more: ` ${quote(said.textContent)}` };
    if (on("#world")) {
      const { left, top, width, height } = this.#world.getBoundingClientRect();
      const X = Math.round((x - left) / width * 100), Y = Math.round((y - top) / height * 100);
      const place = inside(this.#world.querySelector(".orb"), x, y) ? `the ${this.#world.dataset.orb ?? "sun"}`
        : !this.#home() && inside(document.getElementById("tree"), x, y) ? "the tree"
          : this.#home() ? Y < 60 ? "the wall" : "the floor" : Y < 60 ? "the sky, where nothing is" : "the grass, where nothing is";
      return { key: place, text: `${place}, at ${X} ${Y}` };
    }
    return undefined;
  }

  /** `voice` is whether they spoke, or `{from, to}`, when. In words, for a question that was spoken, or typed, or for a remark. Without
   *  `quotes` it has no words of the page, which may be made of a text of the person. */
  describe({ voice = false, quotes = true } = {}) {
    const now = performance.now(), say = ({ text, more }) => `${text}${quotes && more ? more : ""}`;
    const ago = ({ to }) => to >= now ? "now" : `${Math.max(1, Math.round((now - to) / 1000))} s ago`;
    const spoke = voice?.to ? { from: voice.from - Date.now() + now, to: voice.to - Date.now() + now }
      : voice && now - (this.#spoke?.to ?? 0) < 15_000 ? this.#spoke : undefined; // Not with the microphone's button.
    let meant = [], before = this.#on.filter(({ to }) => now - to < LONG);
    if (spoke) {
      meant = before.filter(({ from, to }) => to >= spoke.from - 300 && from <= spoke.to);
      // What it only passed on the way to something else is not meant.
      const stayed = meant.filter(({ from, to }) => Math.min(to, spoke.to, now) - Math.max(from, spoke.from) > 150);
      if (stayed.length) meant = stayed;
    } else if (before.length) meant = [before.at(-1)];
    if (!meant.length) return "The person's pointer is on nothing here.";
    before = before.filter((each) => each.from < meant[0].from && each.to - each.from > 300 && each.key !== meant[0].key).slice(-5);
    return [
      spoke ? `While the person spoke, their pointer was on ${meant.slice(-4).map(say).join(", then on ")}.`
        : `The person's pointer is on ${say(meant[0])} (${ago(meant[0])}).`,
      before.length ? `Before that it was on ${before.map((each) => `${say(each)} (${ago(each)})`).join(", ")}.` : "",
    ].filter(Boolean).join(" ");
  }
}
