// Babybear on a page of Cogora's host:
//
//   <script type="module" src="/runtime/js/babybear.js"></script>
//   <coglet-babybear coglet="demo/babybear"></coglet-babybear>
//
// The coglet runs in this tab and picks the expression. This draws it. `coglet`
// is the path of the stored coglet, below the user's own path unless it starts
// with a slash. While the Softmax app runs on this computer it shows Babybear
// itself, so the coglet is stopped and nothing is drawn.
import { draw } from "./babybear/draw.js";
import expressions from "./babybear/expressions.js";
import { Player } from "./babybear/pose.js";
import { watch } from "./coglet-runtime.js";
import { watchSoftmaxApp } from "./softmax-app.js";

const seconds = () => performance.now() / 1000;
const calm = matchMedia("(prefers-reduced-motion: reduce)");

class Babybear extends HTMLElement {
  #player = new Player(expressions);
  #button; #canvas; #next;
  #appRuns; // undefined until known
  #tab; // {runtime, path} while connected
  #coglet; // {id, url} while it runs here
  #busy = false;

  connectedCallback() {
    if (this.#button) return;
    this.hidden = true;
    // The page's adapter sends clicks on this element to the coglet, and puts
    // what the coglet renders in its text.
    this.dataset.cogletClick = this.dataset.cogletOutput = "babybear";
    this.attachShadow({ mode: "open" }).innerHTML = `<style>
      :host { display: inline-block; width: 12rem; aspect-ratio: 1; }
      :host([hidden]) { display: none; }
      button { all: unset; display: block; width: 100%; height: 100%; cursor: pointer; border-radius: 50%; }
      button:focus-visible { outline: 2px solid; }
      canvas { display: block; width: 100%; height: 100%; }
    </style><button type="button"><canvas></canvas></button>`;
    this.#button = this.shadowRoot.querySelector("button");
    this.#canvas = this.shadowRoot.querySelector("canvas");
    new MutationObserver(() => this.#show(this.textContent.trim())).observe(this, { childList: true });
    calm.addEventListener("change", () => this.#draw());
    watch((event) => this.#runtime(event));
    watchSoftmaxApp((runs) => { this.#appRuns = runs; this.#settle(); });
  }

  #runtime({ event, runtime, path, coglet }) {
    if (event === "connected") this.#tab = { runtime, path };
    else if (event === "disconnected" || event === "terminated") this.#tab = this.#coglet = undefined;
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
        const tab = this.#tab, wanted = tab && (this.#appRuns === false || this.#appRuns === null);
        if (Boolean(wanted) === Boolean(this.#coglet)) break;
        const change = wanted ? await this.#launch(tab) : await this.#stop();
        if (tab === this.#tab) this.#coglet = change;
        this.#reveal();
      }
    } finally { this.#busy = false; }
  }

  async #launch({ runtime, path }) {
    const named = this.getAttribute("coglet") ?? "demo/babybear";
    const source = named.startsWith("/") ? named : `${path.split("/").slice(0, 3).join("/")}/${named}`;
    const coglets = `/v1/runtimes/${runtime}/coglets`;
    try {
      const response = await fetch(coglets, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ source, name: "babybear" }),
      });
      const made = await response.json();
      if (response.ok) return { id: made.coglet_id, url: `${coglets}/babybear` };
      console.warn(`Babybear cannot run ${source}: ${made.error}`);
    } catch (error) { console.warn(`Babybear cannot run ${source}: ${error}`); }
    return { failed: true }; // Until this tab connects again.
  }

  async #stop() {
    const { url } = this.#coglet;
    if (url) await fetch(url, { method: "DELETE" }).catch(() => {});
  }

  #reveal() {
    this.hidden = !this.#coglet?.id || this.#appRuns === true;
    if (!this.hidden) this.#draw();
  }

  #show(name) {
    this.#player.show(name, seconds());
    this.#draw();
  }

  #draw() {
    clearTimeout(this.#next?.timer); cancelAnimationFrame(this.#next?.frame);
    if (this.hidden || !this.isConnected) return;
    const pixels = Math.round(this.clientWidth * devicePixelRatio);
    if (pixels && this.#canvas.width !== pixels) this.#canvas.width = this.#canvas.height = pixels;
    draw(this.#canvas.getContext("2d"), this.#player.pose(seconds(), calm.matches));
    this.#button.setAttribute("aria-label", `Babybear, ${this.#player.showing}`);
    const again = () => this.#draw();
    // Even a still face has to return from a poke.
    this.#next = calm.matches ? { timer: setTimeout(again, 500) } : { frame: requestAnimationFrame(again) };
  }
}
customElements.define("coglet-babybear", Babybear);
