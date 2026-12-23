// Babybear on a page of Cogora's host:
//
//   <script type="module" src="/runtime/js/babybear.js"></script>
//   <coglet-babybear coglet="demo/babybear"></coglet-babybear>
//
// The coglet runs in this tab, holds the conversation and picks the expression.
// This draws it. `coglet` is the path of
// the stored coglet, below the user's own path unless it starts with a slash.
//
// With `cogent="PATH"`, a coglet that Cogora runs answers and holds the conversation
// (guests/cogent.rs). PATH is resolved as for `coglet`.
//
// A click opens a field to type in. Holding Option (Alt) listens, and letting go sends
// what was said, as in the app. With the attribute `on-device` nothing listens unless the
// browser recognizes speech on this computer (babybear/voice.js).
//
// With the attribute `floating` the bear is in the bottom right corner of the window, as
// the app's is on the screen. Otherwise it is where the element is.
//
// The bubble starts with the text of the attribute `greeting`, and `talk()` opens the
// field as a click does.
//
// Babybear shows in one place: in the Softmax app while that runs on this computer,
// else in the window that the Softmax extension opens, whose element has the
// attribute `window`, else here. Anywhere else the coglet is stopped and nothing drawn. An element
// with the attribute `always` shows in any case. Its page adds the attribute `words` while
// another face is there: then only the bubble and the field show, and it neither listens
// nor speaks.
import { draw } from "./babybear/draw.js";
import expressions from "./babybear/expressions.js";
import { Player } from "./babybear/pose.js";
import { takeTurn, watchTurn } from "./babybear/turn.js";
import { canListen, canSpeak, hush, listen, speak } from "./babybear/voice.js";
import { cogora, emit, watch } from "./coglet-runtime.js";
import { watchSoftmaxApp } from "./softmax-app.js";

const seconds = () => performance.now() / 1000;
/** Milliseconds that Option is held at least. Shorter is a slip. */
const HOLD = 250;
const calm = matchMedia("(prefers-reduced-motion: reduce)");

/** Around the floating bear, in the colors that the app has for the same. */
const GLOWS = { listening: "#f4f2f8cc", speaking: "#ff2d9a80", thinking: "#9c8fc280" };

class Babybear extends HTMLElement {
  static observedAttributes = ["words"];
  #player = new Player(expressions);
  #button; #canvas; #next;
  #appRuns; // undefined until known
  #inWindow; // whether the extension's window shows it; undefined until known
  #leave; // gives up this window's turn
  #tab; // {runtime, path} while connected
  #coglet; // {id, url} while it runs here
  #busy = false;
  #bubble; #form; #field; #mic; #sound;
  #listening; // {finish, cancel}
  #lost; // what to say once there is a connection again

  connectedCallback() {
    if (this.#button) return;
    this.hidden = true;
    // The page's adapter sends clicks on this element to the coglet, and puts
    // what the coglet renders in its text.
    this.dataset.cogletClick = this.dataset.cogletOutput = "babybear";
    this.attachShadow({ mode: "open" }).innerHTML = `<style>
      :host { display: inline-block; width: 12rem; font: 1rem/1.4 system-ui, sans-serif; }
      [hidden], :host([hidden]) { display: none !important; }
      #bear { all: unset; display: block; width: 100%; aspect-ratio: 1; cursor: pointer; border-radius: 50%; }
      :host([words]) :is(#mic, #sound) { display: none !important; }
      :host([words]) #bear { visibility: hidden; }
      :focus-visible { outline: 2px solid; }
      canvas { display: block; width: 100%; height: 100%; }
      #bubble { margin: 0 0 .5rem; padding: .5rem .75rem; border: 1px solid; border-radius: .75rem;
        max-height: 14rem; overflow: auto; overflow-wrap: anywhere; white-space: pre-line; }
      #bubble:empty { display: none; }
      form { display: flex; gap: .25rem; margin-top: .5rem; }
      input { font: inherit; flex: 1; min-width: 0; padding: .25rem .5rem; }
      form button { font: inherit; padding: .25rem .4rem; }
      :host([floating]) { position: fixed; right: .5rem; bottom: .5rem; z-index: 2147483000; width: min(18rem, 100vw - 1rem);
        display: flex; flex-direction: column; align-items: flex-end; pointer-events: none; }
      :host([floating]) > * { pointer-events: auto; }
      :host([floating]) #bear { order: 1; width: 120px; pointer-events: auto; filter: drop-shadow(0 0 3px var(--glow, #9c8fc21a)) drop-shadow(0 7px 12px #0006); }
      :host([floating]) canvas { transform: scale(1.12); }
      :host([floating]) :is(#bubble, form) { box-sizing: border-box; max-width: 100%; border: 0; border-radius: .75rem;
        background: Canvas; color: CanvasText; box-shadow: 0 .1rem .8rem #0005; }
      :host([floating]) form { width: 100%; margin: 0 0 .5rem; padding: .4rem; }
    </style>
    <p id="bubble" aria-live="polite"></p>
    <button id="bear" part="bear" type="button"><canvas></canvas></button>
    <form hidden>
      <input aria-label="Say something to Babybear" placeholder="Talk to me" maxlength="4000" autocomplete="off">
      <button id="mic" type="button" aria-label="Speak" aria-pressed="false" hidden>🎤</button>
      <button id="sound" type="button" aria-label="Answers aloud">🔊</button>
    </form>`;
    const find = (selector) => this.shadowRoot.querySelector(selector);
    [this.#button, this.#canvas, this.#bubble] = [find("#bear"), find("canvas"), find("#bubble")];
    [this.#form, this.#field, this.#mic, this.#sound] = [find("form"), find("input"), find("#mic"), find("#sound")];
    this.#converse();
    new MutationObserver(() => this.#told(this.textContent)).observe(this, { childList: true });
    calm.addEventListener("change", () => this.#draw());
    watch((event) => this.#runtime(event));
    this.attributeChangedCallback();
    if (this.hasAttribute("always")) return;
    if (this.hasAttribute("window")) this.#inWindow = false; // This is that window.
    else watchTurn((taken) => { this.#inWindow = taken; this.#settle(); });
    watchSoftmaxApp((runs) => { this.#appRuns = runs; this.#settle(); });
  }

  attributeChangedCallback() {
    if (!this.#button) return; // Not on the page yet.
    if (this.#onlyWords) {
      this.#quiet();
      this.#form.hidden = false; // There is no bear to click.
    }
    this.#draw();
  }

  get #onlyWords() { return this.hasAttribute("words"); }

  #converse() {
    this.#button.addEventListener("click", () => {
      if (this.#form.hidden) return this.talk();
      this.#form.hidden = true;
      this.#quiet();
    });
    // The rest of the page takes a click in here for one on the bear.
    this.#form.addEventListener("click", (event) => event.stopPropagation());
    this.#form.addEventListener("submit", (event) => {
      event.preventDefault();
      this.#ask(this.#field.value, false);
      this.#field.value = "";
    });
    this.shadowRoot.addEventListener("keydown", (event) => { if (event.key === "Escape") this.#quiet(); });
    this.#mic.addEventListener("click", () => {
      if (this.#listening) return this.#listening.finish();
      this.#listen(false);
    });
    this.#holdToTalk();
    this.#sound.hidden = !canSpeak;
    const aloud = (now) => {
      localStorage.setItem("babybear-aloud", now);
      this.#sound.setAttribute("aria-pressed", now);
      this.#sound.textContent = now ? "🔊" : "🔇";
      if (!now) this.#quiet();
    };
    aloud(localStorage.getItem("babybear-aloud") !== "false");
    this.#sound.addEventListener("click", () => aloud(this.#sound.ariaPressed !== "true"));
  }

  async talk() {
    this.#form.hidden = false;
    this.#field.focus();
    this.#mic.hidden = !await canListen(this.hasAttribute("on-device"));
  }

  #listen(held) {
    this.#quiet();
    const before = this.#bubble.textContent;
    const hears = (text) => {
      this.#bubble.textContent = text;
      if (!text) this.#show("listening");
    };
    const mine = this.#listening = listen({ held, deviceOnly: this.hasAttribute("on-device") }, hears, (text, trouble) => {
      if (this.#listening !== mine) return;
      if (!text) this.#bubble.textContent = trouble ?? before;
      this.#listening = undefined;
      this.#mic.setAttribute("aria-pressed", "false");
      this.#show(text ? "thinking" : "idle");
      this.#ask(text, true);
    });
    this.#mic.setAttribute("aria-pressed", "true");
    return mine;
  }

  /** Any other key or a click means that Option was not meant for Babybear. It listens
   *  only once the key was held for a moment, so that no slip reaches the microphone. */
  #holdToTalk() {
    let hold; // {timer, listening} from when Option goes down until it is let go
    const drop = (why) => {
      if (!hold) return;
      const { timer, listening } = hold;
      hold = undefined;
      clearTimeout(timer);
      if (!listening || this.#listening !== listening) return;
      if (listening.cancel()) this.#bubble.textContent = `I stopped listening, because ${why}.`;
    };
    addEventListener("keydown", (event) => {
      if (event.key !== "Alt" || event.ctrlKey || event.metaKey || event.shiftKey) {
        return drop(`the key ${event.key} was pressed`);
      }
      if (event.repeat || hold || this.#onlyWords) return;
      const mine = hold = {};
      mine.timer = setTimeout(async () => {
        const deviceOnly = this.hasAttribute("on-device"), can = await canListen(deviceOnly);
        if (hold !== mine || !this.isConnected || this.hidden || this.#onlyWords) return;
        if (can) mine.listening = this.#listen(true);
        else if (!deviceOnly) this.#bubble.textContent = "This browser cannot turn speech into text. Click me to type.";
      }, HOLD);
    }, true);
    addEventListener("keyup", (event) => {
      if (event.key !== "Alt" || !hold) return;
      const { listening } = hold;
      if (!listening) return drop();
      hold = undefined;
      event.preventDefault(); // Elsewhere than on a Mac it would open the browser's menu.
      if (this.#listening !== listening) return;
      this.#show("thinking");
      listening.finish();
    }, true);
    addEventListener("pointerdown", () => drop("of a click"), true);
    addEventListener("blur", () => drop("something else took the keyboard"));
  }

  #ask(text, voice) {
    if (!text.trim() || !this.#coglet?.id) return;
    this.#quiet();
    const time = new Date().toLocaleString("en-US", { dateStyle: "full", timeStyle: "long" });
    emit("page.submit", { target: "babybear", text: JSON.stringify({ text, voice, time, cogent: this.#cogent }) });
  }

  /** Stop talking and listening. */
  #quiet() {
    hush();
    this.#listening?.cancel();
  }

  /** What the coglet rendered. */
  #told(json) {
    let told;
    try { told = JSON.parse(json); } catch { return; }
    if (typeof told?.show === "string") return this.#show(told.show);
    const text = told?.say ?? told?.trouble;
    if (typeof text !== "string") return;
    this.#bubble.textContent = text;
    if (this.#listening) return; // The person has the word.
    this.#show("idle");
    if (told.say === undefined) this.#show("oops");
    else if (canSpeak && !this.#onlyWords && this.#sound.ariaPressed === "true") {
      speak(text, (now) => this.#show(now ? "speaking" : "idle"));
    }
  }

  #runtime({ event, runtime, path, coglet }) {
    if (event === "connected") this.#tab = { runtime, path };
    else if (event === "disconnected" || event === "terminated") {
      this.#tab = this.#coglet = undefined;
      if (this.#listening) this.#lost = "I lost the connection while you were talking. Please say it again.";
      this.#quiet();
    }
    else if (event === "fault" && coglet === this.#coglet?.id) this.#coglet = { failed: true };
    else return;
    this.#settle();
  }

  /** Make the coglet run here exactly while it should, one request at a time. */
  async #settle() {
    this.#reveal();
    if (this.#busy) return;
    this.#busy = true;
    try {
      for (;;) {
        const tab = this.#tab, wanted = tab && this.#mayShow();
        if (Boolean(wanted) === Boolean(this.#coglet)) break;
        const change = wanted ? await this.#launch(tab) : await this.#stop();
        if (tab === this.#tab) this.#coglet = change;
        this.#reveal();
      }
    } finally { this.#busy = false; }
  }

  /** `named` below the path of the tab's user, unless it starts with a slash. */
  #resolve(named) {
    return named?.startsWith("/") === false ? `${this.#tab.path.split("/").slice(0, 3).join("/")}/${named}` : named;
  }

  get #cogent() { return this.#resolve(this.getAttribute("cogent") ?? undefined); }

  async #launch({ runtime }) {
    const source = this.#resolve(this.getAttribute("coglet") ?? "demo/babybear"), cogent = this.#cogent;
    const coglets = new URL(`/v1/runtimes/${runtime}/coglets`, cogora);
    try {
      const response = await fetch(coglets, {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ source, name: "babybear", route_targets: cogent ? [cogent] : [] }),
      });
      const made = await response.json();
      this.#show("idle");
      this.#bubble.textContent = this.#lost ?? this.getAttribute("greeting") ?? "";
      this.#lost = undefined;
      if (response.ok) return { id: made.coglet_id, url: `${coglets}/babybear` };
      console.warn(`Babybear cannot run ${source}: ${made.error}`);
    } catch (error) { console.warn(`Babybear cannot run ${source}: ${error}`); }
    return { failed: true }; // Until this tab connects again.
  }

  async #stop() {
    this.#quiet();
    const { url } = this.#coglet;
    if (url) await fetch(url, { method: "DELETE", credentials: "include" }).catch(() => {});
  }

  #mayShow() {
    if (this.hasAttribute("always")) return true;
    return this.#appRuns !== undefined && !this.#appRuns && this.#inWindow === false;
  }

  #reveal() {
    this.hidden = !this.#coglet?.id || !this.#mayShow();
    if (this.hasAttribute("window") && this.hidden === Boolean(this.#leave)) {
      this.#leave = this.hidden ? this.#leave() : takeTurn();
    }
    if (!this.hidden) this.#draw();
  }

  #show(name) {
    this.#player.show(name, seconds());
    this.#draw();
  }

  #draw() {
    clearTimeout(this.#next?.timer); cancelAnimationFrame(this.#next?.frame);
    if (this.hidden || !this.isConnected || this.#onlyWords) return;
    const pixels = Math.round(this.#button.clientWidth * devicePixelRatio);
    if (pixels && this.#canvas.width !== pixels) this.#canvas.width = this.#canvas.height = pixels;
    draw(this.#canvas.getContext("2d"), this.#player.pose(seconds(), calm.matches));
    const { showing } = this.#player;
    this.#button.setAttribute("aria-label", `Babybear, ${showing}`);
    this.#button.style.setProperty("--glow", GLOWS[showing] ?? "");
    const again = () => this.#draw();
    // Even a still face has to return from a poke.
    this.#next = calm.matches ? { timer: setTimeout(again, 500) } : { frame: requestAnimationFrame(again) };
  }
}
customElements.define("coglet-babybear", Babybear);
