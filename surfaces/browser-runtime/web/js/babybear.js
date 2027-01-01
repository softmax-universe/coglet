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
// (guests/cogent.rs). PATH is resolved as for `coglet`, but `cogent` alone is the person's own
// Cogent, wherever Cogora says it is (babybear/whose.js).
//
// A click opens a field to type in. A picture pasted there shows next to it, to be removed
// or sent with the next question, typed or spoken (babybear/picture.js). Holding Option
// (Alt) listens, and letting go sends what was said, as in the app. Both the voice and the
// ears are Cogora's (babybear/voice.js).
// Without them the bear's mouth is zipped if it cannot speak, and a line says what is missing.
// With the attribute `on-device` nothing listens, so that no sound leaves this computer.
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
//
// For a page that plays along with its cogent:
//
// - With the attribute `look` the cogent gets a read-only look at the page with each
//   question (look.js), so that the page need not describe itself. A `page` function goes first.
// - With the attribute `early` the bear shows before its coglet runs, for somebody who has
//   no session yet. What they say then waits, and the element fires `cogent-wanted`, so
//   that the page can get them one.
// - With the attribute `no-key` Option is left to another face.
// - `page`, a function, returns what the page shows and what can be done on it. It gets
//   whether the person said nothing, so that it can leave out what is private, and
//   whether they spoke, or `{from, to}`, when they did, in milliseconds as of `Date.now()`.
//   The answer's actions come with the event `cogent-answer`, `{say, do: [TEXT, ...]}`. They
//   come from a model that has read whatever is on the page, so the page checks each.
// - `tools`, an async function `(name, args, live)`, runs one page tool for a cogent that
//   plans (guests/planner.rs). `live()` turns false once the person asks something else or
//   stops it. Without it the cogent answers in one go and writes actions.
// - `feel(NAME)` shows an expression, `say(TEXT)` puts words into the bubble, `ask(TEXT)`
//   asks, `notice(TEXT)` tells what the person did, unless it is `engaged`, and `look(x, y)`, from -1 to 1, turns
//   the eyes. `head()` is where the bear is in the window, and `posed`, a function, gets
//   every pose that is drawn, for something it wears.
// - `engaged` is whether the person talks to it, waits for an answer or hears one. Each
//   question fires `cogent-asked`. `waits` is whether one waits for the coglet, and
//   `giveUp()` forgets it. `cogent-lost` says that the coglet does not run, because it could
//   not start or a step of it failed, and `lost` is whether that is so. It is started again
//   if that may help, and else when the page connects again.
// - `theirs` is whether another face is there instead of this one, undefined until that is
//   known. `yours` is whether that one speaks for the Cogent of this page's session, and
//   `cogent-turn` says that one of the two changed. Such a face gets what `page` returns, and
//   what its Cogent wants to do goes to `act`, a function that resolves to the actions that
//   made no sense. Both wait for `prepared`, a promise, if the page sets one.
// - `keep(TEXT)` leaves a text with the cogent, and `recall()` gets it, in any browser. It
//   resolves to "" if there is none, and fails if the cogent did not say.
import { FaceStage } from "./babybear/face-stage.js";
import expressions from "./babybear/expressions.js";
import { prepare } from "./babybear/picture.js";
import { CompactPlayer } from "./babybear/compact.js";
import { appearance, load, save, picker } from "./babybear/selection.js";
import { takeTurn, watchTurn } from "./babybear/turn.js";
import { whose } from "./babybear/whose.js";
import { offer } from "./babybear/stream.js";
import { follow, offer as offerVoice, speaks, warm } from "./babybear/aloud.js";
import { canListen, canSpeak, early, hush, listen, soundHeld, speak } from "./babybear/voice.js";
import { check, cogora, emit, joinFace, leaveFace, watch, watchFace } from "./coglet-runtime.js";
import "./look.js"; // softmaxLook
import { watchSoftmaxApp } from "./softmax-app.js";

const seconds = () => performance.now() / 1000;
/** Milliseconds that Option is held at least. Shorter is a slip, and nobody hears it. */
const HOLD = 250;
/** Milliseconds that an answer may take. The chat adapter waits half of it for the model. */
const PATIENCE = 60_000;
/** Milliseconds after which a coglet that could not start is tried again, at first and at most. */
const RETRY = 2000, LONGEST_RETRY = 60_000;
/** The most a page may submit, in bytes. A runtime takes 16 KiB of text in one field. */
const MOST_SUBMITTED = 16_000;
/** Of what a page says, for another bear, in bytes. A cogent takes 12 KiB. */
const MOST_LENT = 12_000;
/** What is said while Cogora's voice, its ears or both are missing. */
const NO_VOICE = "Voice is not available. You can type to me.";
const NO_SPEECH = "I cannot speak right now. You can type, and read my answers.";
const NO_HEARING = "Voice input is not available. You can type to me.";
const CLICK_FOR_SOUND = "Click the page to turn the sound on.";
/** What goes with a picture without words. An older coglet drops a question without them. */
const WHAT_IS_IT = "What is in this picture?";
/** For an answer that does not say that the picture was seen. */
const NOT_SEEN = "I cannot look at pictures yet, so I did not see yours.";
/** Characters of a picture in one submit. */
const PIECE = 15_000;
const calm = matchMedia("(prefers-reduced-motion: reduce)");

/** Around the floating bear, in the colors that the app has for the same. */
const GLOWS = { listening: "#f4f2f8cc", speaking: "#ff2d9a80", thinking: "#9c8fc280" };

// Only drawable tab elements retain this page's participation.
const faces = new Set();

class Babybear extends HTMLElement {
  static observedAttributes = ["words", "on-device", "arbitration-suspended"];
  #player = new CompactPlayer(expressions);
  #appearance; #visible = () => this.#draw();
  #button; #canvas; #next; #stage; #intersection; #onscreen = false;
  #appRuns; // undefined until known
  #inWindow; // whether the extension's window shows it; undefined until known
  #elsewhere = false; // whether Cogora chose another face; undefined while it first decides
  #unwatchFace;
  #leave; // gives up this window's turn
  #own; // the path of the person's own Cogent, once asked
  #tab; // {runtime, path} while connected
  #coglet; // {id, url} while it runs here
  #busy = false;
  #bubble; #form; #field; #mic; #sound; #notice;
  #zipped = false; // whether it cannot speak, and says so
  #listening; // {finish, cancel}
  #meanwhile; // the answer that came while somebody had the word
  #lost; // what to say once there is a connection again
  #waiting; // {text, voice, since, timer} of the last #ask, while no coglet runs
  #asked; // the same of the question whose answer may still come
  #reading; // {stop, speech} while an answer is read before it is whole
  #retry = RETRY;
  #preview; #small; #picture; // the pasted picture that goes with the next question
  #pictured = false; // whether the unanswered question had one, also after nobody waits
  #pasting; // the same while it is made ready, resolves to whether it could be
  #down = false; // whether the runtime gave up
  #faulted = false; // whether a step of it failed on this connection, with no answer since
  #yours = false; // see `yours`
  #turn; // what `theirs` was last
  #awaits = 0; // until when an answer may still come, in milliseconds
  #speaks = false;
  #recalled; // resolves recall()
  #answer = 0; // goes up when an answer that waits for its page is out of date
  #checking = false; // whether one waits
  #gaze = { x: 0, y: 0, toX: 0, toY: 0 };
  #chosen; // account appearance overrides per-origin defaults
  #planning; // the question whose page tools run now
  #halted = false; // whether the person stopped the last question of a face with tools
  page; posed; tools; // set by the page

  connectedCallback() {
    if (this.#button) { document.addEventListener("visibilitychange", this.#visible); this.#intersection.observe(this.#button); this.#joinFace(); this.#settle(); return; }
    this.hidden = true;
    // The page's adapter sends clicks on this element to the coglet, and puts
    // what the coglet renders in its text.
    this.dataset.cogletClick = this.dataset.cogletOutput = "babybear";
    this.attachShadow({ mode: "open" }).innerHTML = `<style>
      :host { display: inline-block; width: 12rem; font: 1rem/1.4 system-ui, sans-serif; }
      [hidden], :host([hidden]) { display: none !important; }
      details { pointer-events: auto; font-size: .8rem; background: Canvas; color: CanvasText; border-radius: .5rem; padding: .25rem; }
      details label { display: block; }
      #bear { all: unset; display: block; width: 100%; aspect-ratio: 1; cursor: pointer; border-radius: 50%; }
      :host([words]) :is(#mic, #sound) { display: none !important; }
      :host([words]) #bear { visibility: hidden; }
      :focus-visible { outline: 2px solid; }
      canvas { display: block; width: 100%; height: 100%; }
      #bubble { margin: 0 0 .5rem; padding: .5rem .75rem; border: 1px solid; border-radius: .75rem;
        max-height: 14rem; overflow: auto; overflow-wrap: anywhere; white-space: pre-line; }
      #bubble:empty { display: none; }
      #voice { margin: 0; font-size: .85em; text-align: center; }
      #voice:not(:empty) { margin: .25rem 0; }
      #bubble::after { content: "▾ more"; display: block; height: 1.5em; margin-top: -1.5em; position: sticky; bottom: -.75rem;
        text-align: right; font-weight: 600; background: inherit; visibility: hidden; pointer-events: none; }
      #bubble.more::after { visibility: visible; }
      form { display: flex; gap: .25rem; margin-top: .5rem; }
      input { font: inherit; flex: 1; min-width: 0; padding: .25rem .5rem; }
      form button { font: inherit; padding: .25rem .4rem; }
      #picture { display: flex; align-items: center; gap: .25rem; }
      #picture canvas { width: auto; height: 2rem; max-width: 4rem; }
      :host([floating]) { position: fixed; right: .5rem; bottom: .5rem; z-index: 2147483000; width: min(18rem, 100vw - 1rem);
        display: flex; flex-direction: column; align-items: flex-end; pointer-events: none; }
      :host([floating]) > * { pointer-events: auto; }
      :host([floating]) #bear { order: 1; width: 120px; pointer-events: auto; filter: drop-shadow(0 0 3px var(--glow, #9c8fc21a)) drop-shadow(0 7px 12px #0006); }
      :host([floating]) canvas { transform: scale(1.12); }
      :host([floating]) :is(#bubble, #voice:not(:empty), form) { box-sizing: border-box; max-width: 100%; border: 0; border-radius: .75rem;
        background: Canvas; color: CanvasText; box-shadow: 0 .1rem .8rem #0005; }
      :host([floating]) #voice:not(:empty) { margin: 0 0 .5rem; padding: .25rem .6rem; }
      :host([floating]) form { width: 100%; margin: 0 0 .5rem; padding: .4rem; }
    </style>
    <p id="bubble" part="bubble" aria-live="polite"></p>
    <button id="bear" part="bear" type="button"><canvas></canvas></button>
    <p id="voice" part="voice" role="status"></p>
    <form part="form" hidden>
      <span id="picture" part="picture" hidden><canvas role="img" aria-label="Pasted picture"></canvas><button id="remove" type="button" aria-label="Remove the picture">✕</button></span>
      <input part="field" aria-label="Say something to Babybear" placeholder="Talk to me" maxlength="4000" autocomplete="off">
      <button id="mic" part="mic" type="button" aria-label="Speak" aria-pressed="false" hidden>🎤</button>
      <button id="sound" part="sound" type="button" aria-label="Answers aloud" hidden>🔊</button>
    </form>`;
    const find = (selector) => this.shadowRoot.querySelector(selector);
    [this.#button, this.#canvas, this.#bubble] = [find("#bear"), find("canvas"), find("#bubble")];
    [this.#form, this.#field, this.#mic, this.#sound] = [find("form"), find("input"), find("#mic"), find("#sound")];
    let storage;
    try { storage = localStorage; } catch { /* Sandboxed frame. */ }
    const chosen = this.#chosen ?? load(storage);
    const choose = value => {
      this.#appearance = appearance(value);
      this.#stage.select(value);
      this.#player.select(value.bear);
      this.#draw();
    };
    this.#stage = new FaceStage(this.#canvas, () => this.#draw());
    this.#intersection = new IntersectionObserver(entries => {
      this.#onscreen = entries.at(-1).isIntersecting; this.#draw();
    });
    this.#intersection.observe(this.#button);
    choose(chosen);
    picker(this.shadowRoot, chosen, value => { if (!this.#chosen) choose(save(storage, value)); });
    if (this.#chosen) this.shadowRoot.querySelector("details").hidden = true;
    document.addEventListener("visibilitychange", this.#visible);
    this.#notice = find("#voice");
    [this.#preview, this.#small] = [find("#picture"), find("#picture canvas")];
    this.#form.addEventListener("paste", (event) => this.#paste(event));
    find("#remove").addEventListener("click", () => { this.#hold(); this.#field.focus(); });
    this.#converse();
    addEventListener("babybear-voice", () => this.#voice());
    if (this.hasAttribute("early")) this.#open();
    // Many systems show no scroll bar until somebody scrolls.
    const more = () => this.#bubble.classList.toggle("more", this.#bubble.scrollHeight - this.#bubble.scrollTop - this.#bubble.clientHeight > 8);
    this.#bubble.addEventListener("scroll", more, { passive: true });
    new MutationObserver(() => { this.#bubble.scrollTop = 0; more(); }).observe(this.#bubble, { childList: true });
    new ResizeObserver(more).observe(this.#bubble);
    new MutationObserver(() => this.#told(this.textContent)).observe(this, { childList: true });
    calm.addEventListener("change", () => this.#draw());
    watch((event) => this.#runtime(event));
    this.attributeChangedCallback();
    if (this.hasAttribute("always")) { this.#settle(); return; }
    if (this.hasAttribute("window")) this.#inWindow = false; // This is that window.
    else {
      watchTurn((taken) => { this.#inWindow = taken; this.#settle(); });
      // That window goes before every tab, so only tabs take part in Cogora's choice.
      this.#joinFace();
    }
    watchSoftmaxApp((runs, yours) => {
      const changed = yours !== this.#yours;
      this.#appRuns = runs;
      this.#yours = yours;
      this.#settle();
      if (changed) this.dispatchEvent(new CustomEvent("cogent-turn"));
    }, { answer: (message) => this.#lend(message) });
  }

  #joinFace() {
    if (this.hasAttribute("always") || this.hasAttribute("window") || this.#unwatchFace) return;
    if (!faces.size) joinFace("web");
    faces.add(this);
    this.#unwatchFace = watchFace(({ theirs }) => { this.#elsewhere = theirs; this.#settle(); });
  }

  attributeChangedCallback() {
    if (!this.#button) return; // Not on the page yet.
    if (this.#onlyWords) {
      this.#drop();
      this.#quiet();
    }
    if (this.hasAttribute("words")) this.#form.hidden = false; // There is no bear to click.
    this.#voice();
    this.#draw();
  }

  feel(name) { this.#show(name); }
  /** Saved account choice takes precedence over this origin's optional picker. */
  set appearance(value) {
    this.#chosen = value; this.#appearance = appearance(value);
    this.#player.select(value.bear);
    this.#stage?.select(value);
    const picker = this.shadowRoot?.querySelector("details");
    if (picker) picker.hidden = true;
    if (this.#button) this.#draw();
  }
  /** Words that no model made. They are not read aloud. */
  say(text) { if (!this.#listening) this.#bubble.textContent = text; }
  ask(text) { this.#ask(text, false); }
  notice(text) { if (!this.engaged) this.#ask(text, false, true); }
  get engaged() { return Boolean(this.#listening || this.#waiting || this.#checking || this.#speaks || this.#picture || this.#pasting || this.#field?.value.trim() || performance.now() < this.#awaits); }
  get waits() { return Boolean(this.#waiting); }
  get lost() { return this.#down || Boolean(this.#coglet?.failed); }
  giveUp() { this.#wait(undefined); }
  /** Whether another bear is there instead, or undefined until that is known. When it
   *  changes, `cogent-turn` fires. */
  get theirs() {
    if (this.hasAttribute("always")) return false;
    // What this browser knows about a higher face counts whatever Cogora says.
    if (this.#appRuns || this.#inWindow || this.#elsewhere) return true;
    return [this.#appRuns, this.#inWindow, this.#elsewhere].includes(undefined) ? undefined : false;
  }
  /** Whether that one speaks for the Cogent of this page's session. */
  get yours() { return this.#yours && Boolean(this.theirs); }
  /** Another bear works with this page: it asks what the page shows, for the question that
   *  somebody asked it, and then sends what its Cogent wants to do here. The page does not
   *  hear what they said. */
  async #lend({ wants, from, to, do: actions }) {
    if (window.top !== window) return undefined;
    await this.prepared;
    if (!this.theirs) return undefined;
    if (wants === "page" && this.page) {
      const voice = Number.isFinite(from) && Number.isFinite(to) && { from, to };
      const page = new TextEncoder().encode(this.page(false, voice).toWellFormed()).slice(0, MOST_LENT);
      return { page: new TextDecoder().decode(page).replace(/\uFFFD$/, "") };
    }
    if (!Array.isArray(actions) || !this.act) return undefined;
    actions = actions.filter((action) => typeof action === "string" && action.length <= 4096).slice(0, 40);
    const missed = await this.act(actions);
    return { did: actions.length - missed.length, missed };
  }
  head() { return this.#button.getBoundingClientRect(); }
  look(x, y) { Object.assign(this.#gaze, { toX: x, toY: y }); }
  /** Whether it could. */
  keep(text) { if (this.#coglet?.id) this.#submit({ keep: text }); return Boolean(this.#coglet?.id); }
  recall() {
    if (!this.#coglet?.id) return Promise.reject(new Error("it does not run"));
    return new Promise((resolve, reject) => {
      this.#recalled = resolve;
      setTimeout(reject, 10_000, new Error("no answer"));
      this.#submit({ recall: true });
    });
  }

  get #onlyWords() { return this.hasAttribute("words") || this.hasAttribute("arbitration-suspended") || !this.isConnected || this.theirs !== false; }

  #converse() {
    this.#button.addEventListener("click", () => {
      if (this.#form.hidden) return this.talk();
      this.#form.hidden = true;
      // Closing the field stops a plan that has begun, not an answer that is on its way.
      if (this.#asked?.planned) this.#halt();
      else this.#drop();
      this.#quiet();
    });
    // The rest of the page takes a click in here for one on the bear.
    this.#form.addEventListener("click", (event) => event.stopPropagation());
    this.#form.addEventListener("submit", (event) => {
      event.preventDefault();
      this.#send();
    });
    this.shadowRoot.addEventListener("keydown", (event) => { if (event.key !== "Escape") return;
      this.#halt();
      this.#quiet();
    });
    this.#mic.addEventListener("click", () => {
      if (this.#listening) return this.#listening.finish();
      this.#listen(false);
    });
    this.#holdToTalk();
    const aloud = (now) => {
      try { localStorage.setItem("babybear-aloud", now); } catch { /* Optional preference. */ }
      this.#sound.setAttribute("aria-pressed", now);
      this.#sound.textContent = now ? "🔊" : "🔇";
      if (!now) this.#quiet();
      this.#voice();
    };
    let spoken = true;
    try { spoken = localStorage.getItem("babybear-aloud") !== "false"; } catch { /* Use the default. */ }
    aloud(spoken);
    this.#sound.addEventListener("click", () => aloud(this.#sound.ariaPressed !== "true"));
  }

  /** Takes a picture from what is pasted. Text is pasted as ever. What has text with a layout
   *  too, such as cells of a table, is text, though it may come with a picture of itself. */
  #paste(event) {
    const data = event.clipboardData;
    const file = [...(data?.files ?? [])].find((file) => file.type.startsWith("image/"));
    const text = file && data.getData("text/plain");
    if (!file || (text && data.getData("text/html"))) return;
    if (!text || text === file.name) event.preventDefault();
    this.#hold();
    const mine = this.#pasting = prepare(file).then((picture) => {
      if (this.#pasting !== mine) return false; // Another came, or it was removed.
      this.#hold(picture);
      return true;
    }, (error) => {
      if (this.#pasting !== mine) return false;
      this.#pasting = undefined;
      this.say(error.message);
      return false;
    });
  }

  /** Keeps `picture` for the next question and shows it, or none. */
  #hold(picture) {
    this.#picture = picture;
    this.#pasting = undefined;
    this.#preview.hidden = !picture;
    if (!picture) return;
    // A canvas, not an image of a data: address, which a page may forbid.
    const small = this.#small;
    small.width = picture.canvas.width;
    small.height = picture.canvas.height;
    small.getContext("2d").drawImage(picture.canvas, 0, 0);
  }

  /** The picture for a question, which is then no longer held. */
  #take() {
    const picture = this.#picture;
    if (!picture) return undefined;
    this.#hold();
    return { type: picture.type, data: picture.data };
  }

  /** What the field holds, once a pasted picture is ready. */
  #send() {
    if (this.#pasting) return void this.#pasting.then((ready) => ready && this.#send());
    const image = this.#take();
    const text = image && !this.#field.value.trim() ? WHAT_IS_IT : this.#field.value;
    this.#field.value = "";
    this.#ask(text, false, false, undefined, image);
  }

  async talk() {
    this.#open();
    this.#field.focus();
  }

  #open() {
    this.#form.hidden = false;
    this.#voice();
  }

  /** Shows what there is of Cogora's voice and ears. Nothing is said while that is being
   *  found out, and that it cannot speak not to somebody who turned the sound off. */
  #voice() {
    const speaks = canSpeak(), hears = canListen(this.hasAttribute("on-device"));
    this.#sound.hidden = !speaks;
    this.#mic.hidden = !hears;
    const known = speaks !== undefined && hears !== undefined && !this.#onlyWords;
    const zipped = known && !speaks && this.#sound.getAttribute("aria-pressed") === "true";
    const deaf = known && !hears;
    const held = known && speaks && soundHeld() && this.#sound.getAttribute("aria-pressed") === "true";
    const notice = zipped ? (deaf ? NO_VOICE : NO_SPEECH)
      : [held && CLICK_FOR_SOUND, deaf && NO_HEARING].filter(Boolean).join(" ");
    if (this.#notice.textContent !== notice) this.#notice.textContent = notice;
    if (this.#zipped === zipped) return;
    this.#zipped = zipped;
    this.#draw();
  }

  /** For the first `slip` milliseconds an answer goes on being read, in case that nobody
   *  means to talk. */
  #listen(held, slip = 0) {
    if (this.#onlyWords || !this.isConnected) return;
    if (!slip) this.#quiet();
    const before = this.#bubble.textContent;
    this.#meanwhile = undefined;
    const hears = (text) => {
      this.#bubble.textContent = text;
      if (!text) this.#show("listening");
      if (this.#aloud) warm(); // The browser may not allow it once the microphone is off.
    };
    const mine = this.#listening = listen({ held, deviceOnly: this.hasAttribute("on-device") }, hears, (text, trouble) => {
      if (this.#listening !== mine) return;
      this.#listening = undefined;
      if (!text) this.#bubble.textContent = this.#meanwhile ?? trouble ?? before;
      this.#mic.setAttribute("aria-pressed", "false");
      this.#show(text ? "thinking" : this.#speaks ? "speaking" : "idle");
      this.#spoken(text);
    });
    this.#mic.setAttribute("aria-pressed", "true");
    if (slip) {
      setTimeout(() => {
        if (this.#listening !== mine) return;
        hush();
        this.#speaks = false;
        this.#show(mine.finished ? "thinking" : "listening");
      }, slip);
    }
    return mine;
  }

  /** Any other key or a click means that Option was not meant for Babybear. It listens
   *  only once the key was held for a moment. Where the sound first stays in the page, it
   *  begins a little earlier, so that the first word is not lost (babybear/voice.js), but
   *  not while it listens or an answer may come: a slip would lose what was said. */
  #holdToTalk() {
    let hold; // {since, timer, listening} from when Option goes down until it is let go
    const slip = () => performance.now() - hold.since < HOLD;
    const drop = (why) => {
      if (!hold) return;
      const { timer, listening } = hold, slipped = slip();
      hold = undefined;
      clearTimeout(timer);
      if (!listening || this.#listening !== listening) return;
      if (listening.cancel() && !slipped && this.#meanwhile === undefined) this.#bubble.textContent = `I stopped listening, because ${why}.`;
    };
    addEventListener("keydown", (event) => {
      if (event.key !== "Alt" || event.ctrlKey || event.metaKey || event.shiftKey) {
        return drop(`the key ${event.key} was pressed`);
      }
      if (event.repeat || hold || this.#onlyWords || this.hasAttribute("no-key")) return;
      const mine = hold = { since: performance.now() };
      const deviceOnly = this.hasAttribute("on-device");
      const sooner = this.#listening || performance.now() < this.#awaits ? 0 : early(deviceOnly);
      mine.timer = setTimeout(() => {
        if (hold !== mine || !this.isConnected || this.hidden || this.#onlyWords) return;
        // Without ears the line about the voice says so already, and the answer stays.
        if (canListen(deviceOnly)) mine.listening = this.#listen(true, sooner);
      }, HOLD - sooner);
    }, true);
    addEventListener("keyup", (event) => {
      if (event.key !== "Alt" || !hold) return;
      const { listening } = hold;
      if (!listening || slip()) return drop();
      hold = undefined;
      event.preventDefault(); // Elsewhere than on a Mac it would open the browser's menu.
      if (this.#listening !== listening) return;
      this.#show("thinking");
      listening.finish();
    }, true);
    addEventListener("pointerdown", () => drop("of a click"), true);
    addEventListener("blur", () => drop("something else took the keyboard"));
  }

  /** Like typed submission, keep the words back until their picture is ready. */
  #spoken(text) {
    if (!text?.trim()) return;
    if (this.#pasting) return void this.#pasting.then((ready) => ready && this.#spoken(text));
    this.#ask(text, true, false, undefined, this.#take());
  }

  #ask(text, voice, seen = false, since = performance.now(), image = undefined) {
    if (!text.trim()) return;
    if (!seen) this.dispatchEvent(new CustomEvent("cogent-asked"));
    this.#drop();
    this.#halted = false;
    if (!this.#coglet?.id) {
      if (seen) return;
      this.#wait({ text, voice, since, image });
      this.#show("thinking");
      return void this.dispatchEvent(new CustomEvent("cogent-wanted"));
    }
    this.#quiet();
    this.#settled();
    const time = new Date().toLocaleString("en-US", { dateStyle: "full", timeStyle: "long" });
    this.#awaits = performance.now() + PATIENCE;
    if (!seen) {
      const timer = setTimeout(() => this.#sorry("I got no answer. Please ask me again."), PATIENCE);
      this.#asked = { text, voice, since, timer, image };
    }
    this.#pictured = Boolean(image);
    const asked = this.#asked;
    const send = (page) => {
      // More than one submit takes, so it goes first, in pieces.
      for (let at = 0; at * PIECE < (image?.data.length ?? 0); at++) {
        const image_part = { at, data: image.data.slice(at * PIECE, (at + 1) * PIECE) };
        emit("page.submit", { target: "babybear", text: JSON.stringify({ image_part }) });
      }
      if (!seen && asked) Object.assign(asked, { sent: true, tooled: Boolean(this.tools) });
      this.#submit({ text, voice, time, seen, page, news: true, ...(this.tools && !seen && { tools: true }), ...(image && { image: { type: image.type } }) });
      if (seen) return;
      check(); // Else nobody would know that it went nowhere.
      // An answer about a picture is not read early: an older cogent's is not to be heard.
      // Nor if something else was asked while the page was looked at.
      if (!image && asked === this.#asked && this.#cogent && speaks()) this.#read({ said: text.trim().toWellFormed(), time });
    };
    const page = this.page ? this.page(seen, voice) : this.#see(seen);
    if (!page?.then) return send(page);
    // The page around a frame takes a moment. Another coglet asks again, with a new look.
    const { id } = this.#coglet;
    const ready = (there) => { if (this.#coglet?.id === id && (seen || asked === this.#asked)) send(there); };
    Promise.resolve(page).then(ready, () => ready(undefined));
  }

  /** Runs the page tools that the cogent asked for, and sends back what they returned. */
  async #use(calls) {
    const asked = this.#asked, answer = this.#answer;
    if (!this.tools || !asked?.sent || this.#planning === asked) return;
    const live = () => this.#asked === asked && this.#answer === answer && this.isConnected && !this.#onlyWords;
    this.#planning = asked;
    asked.planned = true;
    clearTimeout(asked.timer); // Working is no silence.
    this.#awaits = performance.now() + PATIENCE;
    this.#show("thinking");
    const results = [];
    let room = MOST_SUBMITTED - 4000;
    for (const { id, name, args } of calls) {
      let result;
      try { result = live() ? await this.tools(name, args, live) : { error: "the person stopped this" }; }
      catch (error) { console.warn("a page tool failed:", error); result = { error: "the page could not do that" }; }
      const size = new TextEncoder().encode(JSON.stringify(result) ?? "").length;
      if (size > room) result = { error: "too long to pass on; ask for less at once" };
      else room -= size;
      results.push({ id, result });
    }
    if (!live()) return; // Then `#drop` or the next question sees to `#planning`.
    this.#planning = undefined;
    asked.timer = setTimeout(() => this.#sorry("I got no answer. Please ask me again."), PATIENCE);
    this.#awaits = performance.now() + PATIENCE;
    this.#submit({ tool_result: { results } });
  }

  /** With the attribute `look`, a page that has no words of its own is read when somebody
   *  asks something. Not while another face is there, which has tools of its own. */
  #see(seen) {
    return !seen && this.hasAttribute("look") && !this.#onlyWords ? softmaxLook(document.body, this) : undefined;
  }

  /** Shows and says the answer while the model writes it. What the coglet renders at the end
   *  is the one that counts. */
  #read(question) {
    // Pages with checked actions release speech only after their completion hook.
    if (this.beforeAnswer) return;
    if (this.#aloud) warm();
    const mine = this.#reading = { stop: follow(question, (now) => {
      if (this.#reading !== mine || this.#listening) return;
      this.#bubble.textContent = now.trimEnd();
      if (this.#aloud) (mine.speech ??= this.#speak())?.write(now);
    }) };
  }

  /** Keeps a question until a coglet runs here, but not for longer than somebody waits. */
  #wait(question) {
    clearTimeout(this.#waiting?.timer);
    this.#waiting = question;
    if (!question) return;
    const left = question.since + PATIENCE - performance.now();
    question.timer = setTimeout(() => this.#sorry("I cannot reach my Cogent right now. Please ask me again in a moment."), left);
  }
  /** No answer comes any more, or here it is. Returns the question if there was one. */
  #settled() {
    const asked = this.#asked;
    clearTimeout(asked?.timer);
    this.#reading?.stop();
    this.#asked = this.#reading = undefined;
    this.#awaits = 0;
    return asked;
  }
  /** An answer that waits for its page is not shown or said any more. What the page does
   *  for it goes on. */
  #drop() {
    this.#answer += 1;
    if (this.#planning) { // Nothing more is run or sent for it.
      this.#planning = undefined;
      this.#show("idle");
    }
    if (!this.#checking) return;
    this.#checking = false;
    this.#show("idle");
  }
  /** The person stops it. A question that may bring page tools is given up, also before
   *  the first of them has come: no tool runs for it, and its answer is ignored. */
  #halt() {
    this.#drop();
    const asked = this.#asked, waits = this.tools && this.#waiting;
    const stops = asked && (asked.tooled ?? Boolean(this.tools));
    if (!stops && !waits) return;
    if (waits) this.#wait(undefined);
    if (stops) this.#settled();
    this.#halted = true;
    this.#show("idle");
  }
  /** Says why there is no answer. */
  #sorry(why) {
    this.#wait(undefined);
    this.#settled();
    if (this.#listening) return; // Then they ask again already.
    this.#quiet();
    this.#bubble.textContent = why;
    this.#show("oops");
  }

  get #aloud() { return !this.#onlyWords && this.#sound.ariaPressed === "true"; }
  #speak() { return speak((now) => { this.#speaks = now; this.#show(now ? "speaking" : "idle"); }); }

  #submit(what) {
    // Half an emoji, where something was cut, or a longer page would keep it from arriving.
    const whole = (_, value) => typeof value === "string" ? value.toWellFormed() : value;
    const made = (page) => JSON.stringify({ ...what, avatar: this.avatarSession?.scope(), page, cogent: this.#cogent }, whole);
    let page = what.page ?? undefined, over;
    while (page && (over = new TextEncoder().encode(made(page)).length - MOST_SUBMITTED) > 0) {
      page = page.slice(0, -Math.ceil(over / 3));
    }
    emit("page.submit", { target: "babybear", text: made(page) });
  }

  /** Stop talking and listening. */
  #quiet() {
    hush();
    this.#speaks = false;
    this.#listening?.cancel();
  }

  /** What the coglet rendered. */
  async #told(json) {
    let told;
    try { told = JSON.parse(json); } catch { return; }
    if (typeof told?.show === "string") return this.#show(told.show);
    if (Array.isArray(told?.tools)) return this.#use(told.tools);
    if (typeof told?.place === "string") return this.#recalled?.(told.place);
    if (typeof told?.news === "string") return this.#news(told.news);
    let text = told?.say ?? told?.trouble;
    if (typeof text !== "string") return;
    // Until this question is sent, any answer belongs to an earlier submission.
    // It must not clear the pending look, its timeout, or its picture tracking.
    if (this.#asked && !this.#asked.sent) return;
    if (this.#halted && !told.late) return;
    // A late form notification does not answer the current question or stop its tracking.
    const speech = told.late ? undefined : this.#reading?.speech;
    const pictured = !told.late && this.#pictured;
    if (!told.late) {
      this.#settled();
      this.#pictured = false; // Answered.
    }
    // It answered the words alone, so what it says and does is not about the picture.
    if (pictured && told.say !== undefined && !told.saw) told = { trouble: text = NOT_SEEN };
    this.#faulted = false; // It works, so the next failed step is the first again.
    this.#retry = RETRY;
    const actions = Array.isArray(told.do) ? told.do.filter((action) => typeof action === "string") : [];
    this.#drop(); // A newer answer counts.
    const answer = this.#answer;
    if (this.beforeAnswer) {
      this.#checking = true;
      try { text = await this.beforeAnswer(actions) ?? text; }
      catch { text = "I could not check the result. Please try again."; }
    }
    // Direct private callback, never an externally dispatchable DOM event.
    if (answer !== this.#answer) return;
    if (!told.late && told.avatar) this.avatarSession?.deliver(told.avatar);
    const { avatar: privateAvatar, ...publicTold } = told;
    this.dispatchEvent(new CustomEvent("cogent-answer", { detail: { ...publicTold, do: actions } }));
    if (answer !== this.#answer) return; // Asked again, stopped or gone meanwhile.
    this.#checking = false;
    if (this.#listening) { // The person has the word.
      this.#bubble.textContent = this.#meanwhile = text;
      return;
    }
    const all = text;
    this.#bubble.textContent = all;
    if (told.say !== undefined && this.#aloud && speech?.write(all, true)) return; // It goes on, unless somebody stopped it.
    hush();
    this.#show(told.say === undefined ? "oops" : "idle");
    if (told.say !== undefined && all && this.#aloud) this.#speak()?.write(all, true);
  }

  /** A standalone update, never saved for or spoken with another answer. */
  #news(text) {
    this.#bubble.textContent = text;
    if (this.#listening) { this.#meanwhile = text; return; }
    if (this.#asked || !this.#aloud) return;
    hush();
    this.#speak()?.write(text, true);
  }

  #runtime({ event, runtime, path, coglet }) {
    if (event === "signed-out" || event === "failed") {
      this.#drop();
      this.#down = true;
      if (this.#waiting && !this.hasAttribute("early")) this.#sorry("I cannot reach my Cogent any more. Please reload this page.");
      return void this.dispatchEvent(new CustomEvent("cogent-lost"));
    }
    if (event === "connected" || event === "terminated") this.#down = false;
    if (event === "connected") this.#tab = { runtime, path };
    else if (event === "disconnected" || event === "terminated") {
      this.#drop();
      this.#tab = this.#coglet = undefined;
      this.#faulted = false;
      const asked = this.#settled();
      if (this.#listening) this.#lost = "I lost the connection while you were talking. Please say it again.";
      this.#quiet();
      if (asked) {
        // The answer would go to the coglet that was here. The next one asks again.
        this.#wait(asked);
        this.#bubble.textContent = "I lost the connection for a moment. I will ask again.";
        this.#show("thinking");
      }
    }
    else if (event === "fault" && coglet === this.#coglet?.id) {
      // Cogora may still hold its name, which the next one needs.
      fetch(this.#coglet.url, { method: "DELETE", credentials: "include" }).catch(() => {});
      this.#drop();
      this.#coglet = { failed: true, again: true };
      this.#faulted = true;
      if (performance.now() < this.#awaits) this.#sorry("I lost my train of thought. Please ask me again.");
      this.#later(this.#coglet);
      this.dispatchEvent(new CustomEvent("cogent-lost"));
    }
    else return;
    this.#settle();
  }

  /** Make the coglet run here exactly while it should, one request at a time. */
  async #settle() {
    this.#reveal();
    // Loss (including an unknown winner) quiesces input and sound before any await.
    // #onlyWords keeps late output silent until this face is permitted again.
    this.attributeChangedCallback();
    if (this.theirs !== this.#turn) {
      this.#turn = this.theirs;
      this.dispatchEvent(new CustomEvent("cogent-turn"));
    }
    if (this.#busy) return;
    this.#busy = true;
    try {
      for (;;) {
        const tab = this.#tab, wanted = tab && this.#mayShow();
        if (Boolean(wanted) === Boolean(this.#coglet)) break;
        const change = wanted ? await this.#launch(tab) : await this.#stop();
        if (tab === this.#tab) this.#coglet = change;
        this.#reveal();
        if (this.#coglet?.failed) {
          if (this.#coglet.again) this.#later(this.#coglet);
          this.dispatchEvent(new CustomEvent("cogent-lost"));
        }
        if (this.#coglet?.id && this.#mayShow()) {
          const wanted = () => Boolean(this.isConnected && this.#coglet?.id && this.#mayShow() && !this.hasAttribute("on-device"));
          // Starting says little about a coglet whose step failed: the wait goes on growing.
          if (!this.#faulted) this.#retry = RETRY;
          if (wanted()) offer(wanted);
          offerVoice();
          this.dispatchEvent(new CustomEvent("cogent-ready"));
          const waiting = this.#waiting;
          this.#wait(undefined);
          if (waiting) this.#ask(waiting.text, waiting.voice, false, waiting.since, waiting.image);
        }
      }
    } finally { this.#busy = false; }
  }

  /** Starts the coglet again, unless something else happens until then. */
  #later(failed) {
    setTimeout(() => {
      if (this.#coglet !== failed) return;
      this.#coglet = undefined;
      this.#settle();
    }, this.#retry);
    this.#retry = Math.min(2 * this.#retry, LONGEST_RETRY);
  }

  /** `named` below the path of the tab's user, unless it starts with a slash. */
  #resolve(named) {
    return named?.startsWith("/") === false ? `${this.#tab.path.split("/").slice(0, 3).join("/")}/${named}` : named;
  }

  get #cogent() {
    const named = this.getAttribute("cogent") ?? undefined;
    return named === "cogent" && this.#own ? this.#own : this.#resolve(named);
  }

  async #launch({ runtime }) {
    const source = this.#resolve(this.getAttribute("coglet") ?? "demo/babybear");
    if (this.getAttribute("cogent") === "cogent") this.#own = await whose(cogora, this.#resolve("cogent"));
    const cogent = this.#tab && this.#cogent;
    const coglets = new URL(`/v1/runtimes/${runtime}/coglets`, cogora);
    let again = true; // Whether it may go better later, for example after a restart.
    try {
      const response = await fetch(coglets, {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ source, name: "babybear", route_targets: cogent ? [cogent] : [] }),
      });
      again = response.status >= 500;
      const made = await response.json();
      if (!this.#waiting) this.#show("idle");
      const stays = this.hasAttribute("early") || this.#waiting || this.#faulted; // What it says stays.
      const greeting = stays ? this.#bubble.textContent : this.getAttribute("greeting");
      this.#bubble.textContent = this.#lost ?? greeting ?? "";
      this.#lost = undefined;
      if (response.ok) return { id: made.coglet_id, url: `${coglets}/babybear` };
      console.warn(`Babybear cannot run ${source}: ${made.error}`);
    } catch (error) { console.warn(`Babybear cannot run ${source}: ${error}`); }
    return { failed: true, again }; // If not, until this tab connects again.
  }

  async #stop() {
    this.#drop();
    this.#quiet();
    const { url } = this.#coglet;
    if (this.#settled()) this.#lost = "I had to go before I could answer. Please ask me again.";
    this.#coglet = undefined; // What is asked from now on waits for the next one.
    if (url) await fetch(url, { method: "DELETE", credentials: "include" }).catch(() => {});
  }

  #mayShow() { return this.isConnected && this.theirs === false; }

  #reveal() {
    this.hidden = !(this.#coglet?.id || this.#waiting || this.#faulted || this.hasAttribute("early")) || !this.#mayShow();
    if (this.hasAttribute("window") && this.hidden === Boolean(this.#leave)) {
      this.#leave = this.hidden ? this.#leave() : takeTurn();
    }
    if (!this.hidden) this.#draw();
  }

  disconnectedCallback() {
    this.#unwatchFace?.(); this.#unwatchFace = undefined;
    // DOM moves disconnect and reconnect synchronously. Keep their participation;
    // a genuinely removed last consumer leaves at the microtask checkpoint.
    queueMicrotask(() => {
      if (this.isConnected) return;
      if (faces.delete(this) && !faces.size) leaveFace();
      this.#settle();
    });
    // Visibility belongs to this DOM attachment, not the previous placement.
    this.#onscreen = false;
    this.#intersection?.disconnect(); this.#stage?.dispose();
    this.#quiet(); // Input and late audio are gated by isConnected immediately.
    document.removeEventListener("visibilitychange", this.#visible);
    clearTimeout(this.#next?.timer); cancelAnimationFrame(this.#next?.frame);
  }

  #show(name) {
    // A beat returns to the state before it, and after a failure nothing is thought about.
    if (name === "oops") this.#player.show("idle", seconds());
    this.#player.show(name, seconds());
    this.#draw();
  }

  #draw() {
    clearTimeout(this.#next?.timer); cancelAnimationFrame(this.#next?.frame);
    if (this.hidden || document.hidden || !this.isConnected || this.#onlyWords || !this.#onscreen) { this.#stage?.pause(); return; }
    const pixels = Math.min(360, Math.round(this.#button.clientWidth * Math.min(2, devicePixelRatio)));
    if (pixels && this.#canvas.width !== pixels) this.#canvas.width = this.#canvas.height = pixels;
    const pose = this.#player.pose(seconds(), calm.matches, this.#listening ? "listening" : this.#speaks ? "speaking" : undefined), gaze = this.#gaze;
    gaze.x = calm.matches ? 0 : gaze.x + (gaze.toX - gaze.x) * 0.12;
    gaze.y = calm.matches ? 0 : gaze.y + (gaze.toY - gaze.y) * 0.12;
    pose.gx += 5 * gaze.x;
    pose.gy += 4 * gaze.y;
    pose.yaw += 0.22 * gaze.x;
    pose.zip = this.#zipped;
    pose.appearance = this.#appearance;
    this.#stage.draw(seconds(), calm.matches, pose, { name: this.#player.rendering, instance: this.#player.instance, gaze: calm.matches ? [0, 0] : [gaze.x, gaze.y] });
    this.posed?.(pose);
    const { showing } = this.#player;
    this.#button.setAttribute("aria-label", `Babybear, ${showing}`);
    this.#button.style.setProperty("--glow", GLOWS[showing] ?? "");
    const again = () => this.#draw();
    // Even a still face has to return from a poke.
    this.#next = { timer: setTimeout(again, calm.matches ? 500 : 1000 / 24) };
  }
}
customElements.define("coglet-babybear", Babybear);
