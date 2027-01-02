// The page where a visitor plays with a Cogent that would like to be adopted, and the den
// where it lives once it is. pages/playground.html has the markup, playground/world.js the
// world, and Cogora's crates/cogorad/src/connect.rs the other side of /v1/connect.
import { activityLog } from "./activity-log.js";
import { diary } from "./diary.js";
import { settings } from "./settings.js";
import { customize } from "./customize.js";
import { follow, wear } from "./babybear/looks.js";
import { adopt, signIn } from "./adopt.js";
import "./babybear.js";
import { reconnect, registerPageAdapter, watch, watchAppearance, watchConnect } from "./coglet-runtime.js";
import { pageAdapter, serveSite } from "./playground/site.js";
import { Pointer } from "./playground/pointer.js";
import { growth } from "./playground/growth.js";
import { runTool } from "./playground/tools.js";
import { World } from "./playground/world.js";

// In a frame of another site there is only the small bear, and that site's rules hold.
if (top !== self) {
  location.replace("/runtime/connect.html");
  await new Promise(() => {});
}
const $ = (id) => document.getElementById(id);
const bear = document.querySelector("coglet-babybear");
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const connect = (method, path = "") => fetch(`/v1/connect${path}`, { method, headers: { "content-type": "application/json" } });
const world = new World(bear);
let looks;
const ownerSettings = settings({ navigate: where => looks?.navigate(where) ?? false, renamed: name => world.call(name) });
const ownerDiary = diary({ navigate: where => looks?.navigate(where) ?? false });
const ownerLog = activityLog({ navigate: where => looks?.navigate(where) ?? false });
const ownerGrowth = growth({ navigate: where => looks?.navigate(where) ?? false });
const ownerSession = who => { for (const each of [ownerSettings, ownerDiary, ownerLog, ownerGrowth]) each.session(who); };
const owners = () => [ownerSettings, ownerDiary, ownerLog, ownerGrowth].map(each => each.describe()).join("\n");
const pointer = new Pointer(() => world.state.place === "den");
if (location.hash) history.scrollRestoration = "manual";
let who = { state: "nobody" }; // what GET /v1/connect says

// ------------------------------------------------------------------------- the bear

// Who has the Softmax app or its Chrome extension has a bear already, and this one is not
// drawn (ADR-0072). It has nothing to adopt then, and the page is a place for their bear to
// play. That one uses the page as a person does, and writes actions into a field. The
// extension's can also speak for this page's Cogent. Then the papers stay, and the bear gets
// what the page shows and sends what the Cogent does.
let away; // whether that is so, undefined until known
/** What this page has to say about the papers, also while its bear is not drawn. */
const tell = (text) => { if (away) $("wrong").textContent = text; else bear.say(text); };
// Button inside a plain div (not a submit form) so the Chrome extension's batch barrier lets the bear press it.
$("act").querySelector("button").addEventListener("click", async () => {
  const lines = $("what").value.split("\n").map((line) => line.replace(/^[\s>-]+/, "").trim()).filter(Boolean).slice(0, 40);
  $("did").textContent = "";
  const missed = await bear.act(lines);
  $("did").textContent = `Did ${lines.length - missed.length} of ${lines.length}.${missed.length ? ` Not understood: ${missed.join("; ")}` : ""}`;
});
world.addEventListener("change", () => { if (away) $("how").textContent = world.guide(); });
bear.posed = ({ hx, hy, rot, sy }) => {
  $("hat").style.transform = `translate(${hx * 0.5}px, ${hy * 0.5 + (1 - sy) * 60}px) rotate(${rot}deg)`;
};
addEventListener("pointermove", ({ clientX, clientY }) => {
  const { left, right, top, bottom } = bear.head();
  const to = (v) => Math.max(-1, Math.min(1, v / 500));
  bear.look(to(clientX - (left + right) / 2), to(clientY - (top + bottom) / 2));
}, { passive: true });
/** The photos show the real bear. */
async function photos() {
  const [{ draw }, { default: expressions }, { Player }] = await Promise.all(
    ["draw", "expressions", "pose"].map((name) => import(`./babybear/${name}.js`)));
  const { PICTURES } = await import("./playground/art.js");
  for (const [id, { bear: face }] of Object.entries(PICTURES)) {
    if (!face) continue;
    const player = new Player(expressions);
    player.show(face, 0);
    draw(document.querySelector(`[data-thing=${id}] canvas`).getContext("2d"), player.pose(1, true));
  }
}

// ---------------------------------------------------------- what it says without a model

/** Once each, for what the person does. The Cogent itself answers what they say. */
const REMARKS = {
  "move ball": ["happy", "Good throw! I would fetch it, but then I would have to give it back."],
  "move honey": ["surprised", "Careful, that is the whole honey budget."],
  "move snail": ["surprised", "You picked up Gerald! It took him since Tuesday to get there."],
  "move star": ["starstruck", "Try it up in the sky. I think it is homesick."],
  "move gap": ["shy", "That frame is empty. I am keeping it for somebody."],
  wear: ["starstruck", "How do I look? Be honest. No, be kind."],
  "weather rain": ["surprised", "Rain! I should mention that my box is cardboard."],
  "weather snow": ["starstruck", "Snow! Square snow, but still."],
  "weather fireflies": ["love", "Fireflies! They like it best when the lamp is off."],
  "lamp true": ["lights", "Ah. Now I can see your face. Well, your cursor."],
  music: ["bop", "I know this one! I know three, and this is one of them."],
  sky: ["happy", "You just moved the sun. You did not even stretch first."],
};
const heard = new Set();
let acts = 0; // how many answers it is carrying out
const busy = () => acts > 0 || bear.engaged;
function remark({ what, thing, to }) {
  const key = [`${what} ${thing ?? to}`, what].find((k) => Object.hasOwn(REMARKS, k));
  if (!key || heard.has(key) || busy() || (what === "wear" && !thing) || to === "off") return false;
  heard.add(key);
  const [face, words] = REMARKS[key];
  bear.feel(face);
  bear.say(words);
  return true;
}

/** Now and then the Cogent says something of its own about what the person does. Each time
 *  costs an answer, so seldom. */
const NOTICES = 3;
let notices = 0, since = [], soon;
function notice(told) {
  since.push(told);
  clearTimeout(soon);
  if (away || !running || notices >= NOTICES || since.length < 4 * (notices + 1)) return;
  soon = setTimeout(() => {
    if (busy() || document.hidden) return;
    notices += 1;
    bear.notice(since.splice(0).slice(-6).join(". "));
  }, 5000);
}
world.addEventListener("did", ({ detail }) => {
  if (detail.who !== "you") return;
  if (away) return;
  touched = true;
  if (!remark(detail)) notice(detail.told);
});

// ------------------------------------------------------------------- the conversation

let running = false, touched = false;
const place = new Map([["world", "the world"], ["reading", "the text"], ["papers", "the adoption papers"], ["homes", "the part about homes"]]);
let seen = "the world";
new IntersectionObserver((entries) => {
  for (const { target, isIntersecting } of entries) if (isIntersecting) seen = place.get(target.id);
}, { rootMargin: "-45% 0px -45% 0px" }).observe($("world"));
for (const id of ["reading", "papers", "homes"]) new IntersectionObserver(([{ isIntersecting }]) => {
    document.body.classList.toggle(id, isIntersecting); // A phone has no room for both the papers and the words.
    if (isIntersecting) seen = place.get(id);
  },
  { rootMargin: "-45% 0px -45% 0px" }).observe($(id));

addEventListener("click", ({ target, clientX, clientY, detail }) => {
  if (!detail || !(target instanceof Element) || target.closest("coglet-babybear, #box")) return;
  const on = pointer.name(target, clientX, clientY);
  if (on && !on.thing) world.saw(`clicked on ${on.text}`, undefined, on.more); // The world tells about the rest.
});
bear.page = (unasked, voice) => {
  if (["activity-log", "diary", "settings"].some(id => !$(id).hidden)) return owners();
  const selection = getSelection();
  const privateSelection = [selection.anchorNode, selection.focusNode].some(node => (node?.nodeType === Node.ELEMENT_NODE ? node : node?.parentElement)?.closest("#diary, #settings, #activity-log, #growth"))
    // A selection can also begin and end outside Growth, with its private text in between.
    || (!$("growth").hidden && selection.containsNode($("growth"), true));
  const picked = unasked || privateSelection ? "" : String(selection).trim().slice(0, 500);
  return owners() + "\n" + world.describe(`The person looks at ${seen} now.${picked ? ` They have selected the words “${picked}”.` : ""} ${pointer.describe({ voice, quotes: !unasked })}`, !unasked);
};
let pageTurn = Promise.resolve();
bear.act = (lines, live = () => true) => {
  since = [];
  let stopped = document.hidden;
  const visibility = () => { stopped ||= document.hidden; };
  document.addEventListener("visibilitychange", visibility);
  const turn = pageTurn.then(async () => {
    acts += 1;
    try {
      const missed = [];
      let pending = [];
      const flush = async () => {
        if (pending.length) missed.push(...(stopped ? pending : await world.act(pending, live)));
        pending = [];
      };
      for (const line of lines) {
        if (/^(setting(?: |s-)|diary-|log-|growth-|navigate )/.test(line)) {
          await flush();
          const controller = line.startsWith("growth-") || line === "navigate growth" ? ownerGrowth : line.startsWith("log-") || line === "navigate log" ? ownerLog : line.startsWith("diary-") || line === "navigate diary" ? ownerDiary : ownerSettings;
          if (stopped || !live() || !await controller.act(line)) missed.push(line);
        } else pending.push(line);
      }
      await flush();
      return missed;
    } finally { acts -= 1; }
  }).finally(() => document.removeEventListener("visibilitychange", visibility));
  pageTurn = turn.catch(() => {});
  return turn;
};
// A Cogent that plans looks, acts and checks with these, one call at a time.
bear.tools = (name, args, live) => runTool(world, bear.act, name, args, live);
// The bubble must not claim completion before the live geometry check finishes.
bear.beforeAnswer = async (actions) => {
  const missed = await bear.act(actions);
  return missed.length ? "I could not complete every step. Please try again." : undefined;
};
bear.addEventListener("cogent-asked", () => { touched = true; clearTimeout(soon); });
/** Gets somebody new a Cogent, or connects again to the one they have. Resolves to whether
 *  they have one. */
let meeting;
const meet = () => meeting ??= greet().finally(() => { meeting = undefined; });
const again = () => { clearTimeout(later); location.reload(); return new Promise(() => {}); };
async function greet() {
  await begun;
  const met = await connect("POST").catch(() => undefined);
  if (met?.ok) {
    const before = who.cogent;
    who = await met.json();
    ownerSession(who);
    if (before && who.cogent !== before) return again(); // Signed out meanwhile. Nothing here is the new one's.
    if (world.home !== (who.state === "account")) return again(); // Before anything here replaces what that one has.
    const mine = saved();
    if (!before && mine) load(mine); else save(); // The first answer may never have come.
    reconnect();
    return true;
  }
  tried = false;
  bear.giveUp();
  bear.feel("sad");
  tell(met?.status === 429 ? "So many visitors at once! Please try again in a little while."
    : who.state === "nobody" ? "I cannot talk to anybody new right now. We can still play."
      : "I cannot find my words right now. Please ask me again in a moment.");
  return false;
}
/** Somebody spoke, and there is no Cogent yet, or not any more. */
let tried = false, patience;
bear.addEventListener("cogent-wanted", () => {
  running = false;
  bear.say("");
  clearTimeout(patience);
  patience = setTimeout(() => { if (bear.waits) bear.say("I am still fetching my words. One moment."); }, 8000);
  if (who.state === "nobody" || bear.lost) meet(); // Else it is on its way.
});
/** It cannot start. For a question that waits it tries once more. */
bear.addEventListener("cogent-lost", () => {
  running = false;
  if (away || !bear.waits || meeting) return;
  if (!tried) { tried = true; return void meet(); }
  tried = false;
  bear.giveUp();
  bear.feel("oops");
  bear.say("I cannot find my words right now. Please ask me again in a moment.");
});
bear.addEventListener("cogent-ready", async () => {
  running = true;
  tried = false;
  if (synced) { if (behind) leave(); return; } // It was away for a while.
  await begun;
  if (who.state !== "account") { synced = true; return; }
  let kept;
  try { kept = await bear.recall(); } catch { return; } // The next connection asks again.
  let there;
  try { there = JSON.parse(kept); } catch { /* It has kept nothing yet. */ }
  synced = true;
  if (there?.at > at) load(world.joined(there));
  else if (at && there?.at !== at) leave(); // The page went away before it could.
});
watch(({ event }) => { if (event === "signed-out") ownerSession(undefined); if (event === "disconnected" || event === "terminated") running = false; });
watchConnect(({ kind, revision }) => { // A hidden panel reads again when it is opened.
  if (kind === "settings" && !$("settings").hidden) ownerSettings.refresh({ background: true, revision });
  if (kind === "diary" && !$("diary").hidden) ownerDiary.refresh({ background: true });
});
for (const each of document.querySelectorAll("[data-actions]")) {
  each.addEventListener("click", async () => {
    touched = true;
    const missed = await bear.act(each.dataset.actions.split(";"));
    if (missed.length) tell("I could not complete every step. Please try the page controls.");
  });
}

// ----------------------------------------------------------------- what is remembered

const key = () => `playground ${who.cogent ?? "nobody"}`;
function saved() {
  try { return JSON.parse(localStorage.getItem(key())) ?? undefined; } catch { return undefined; }
}
/** When the world was last changed, in this browser or another. The Cogent's copy counts if
 *  it is newer. Until that is known, changes here do not make this one newer, and nothing
 *  replaces the copy. A visitor has only one browser. */
let at = 0, synced = false, ready = false, behind = false, later;
function save() {
  if (!ready) return; // Whose world it is, is not known yet.
  if (synced || who.state !== "account") at = Date.now();
  try { localStorage.setItem(key(), JSON.stringify({ ...world.state, at })); } catch { /* Keep the live world. */ }
  behind = true;
  clearTimeout(later);
  if (!away) later = setTimeout(leave, 8000);
}
/** Leaves a copy with the Cogent. What the person pasted stays in this browser, unless they
 *  talk about it. */
function leave() {
  clearTimeout(later);
  later = undefined;
  if (away || !running || !synced) return;
  behind = !bear.keep(world.copy(at));
}
function load(state) {
  at = Number(state?.at) || 0;
  world.load(state);
}
document.addEventListener("visibilitychange", () => { if (document.hidden && later) leave(); });
world.addEventListener("change", save);

// --------------------------------------------------------------------------- adopting

$("name").addEventListener("input", () => {
  const fine = world.call($("name").value);
  $("name").setAttribute("aria-invalid", !fine);
  $("wrong").textContent = fine ? "" : "Letters, digits, spaces, hyphens and apostrophes, at most 24.";
});
$("sign").addEventListener("click", async () => {
  if ($("name").ariaInvalid === "true") return $("name").focus();
  // It is this Cogent that they adopt, so they need one even if they never talked.
  if (who.state === "nobody" && !await meet()) return;
  save();
  leave();
  try { await adopt({ name: world.state.name }); } catch (error) { bear.feel("oops"); tell(error.message); }
});
$("have").addEventListener("click", () => { save(); signIn().catch((error) => tell(error.message)); });
$("tag").addEventListener("click", () => {
  $("papers").scrollIntoView({ behavior: calm.matches ? "auto" : "smooth", block: "center" });
  $("name").focus({ preventScroll: true });
});
for (const each of document.querySelectorAll("[data-over]")) each.addEventListener("click", async () => {
  // Said beside the button: with another bear here, `tell` writes on papers that a den hides.
  $("stayed").textContent = "";
  ownerSession(undefined);
  const left = await connect("POST", "/sign-out").catch(() => undefined);
  if (!left?.ok) { ownerSession(who); return void ($("stayed").textContent = "Signing out did not work, so you may still be signed in. Please try again."); }
  try { localStorage.removeItem("playground nobody"); } catch { /* Storage may be blocked. */ }
  location.replace(location.pathname);
});

/** Blocks in all of Softmax's colors, once. */
function party() {
  if (calm.matches) return;
  const colors = ["#ffc76b", "#80b359", "#128ab3", "#05d6a1", "#6680b3", "#b34d99", "#ff6b6b"];
  for (let i = 0; i < 90; i++) {
    const bit = document.createElement("i");
    bit.className = "bit";
    bit.style.cssText = `left: ${Math.random() * 100}vw; background: ${colors[i % colors.length]}`;
    document.body.append(bit);
    bit.animate([{ transform: "translateY(-5vh)" }, { transform: `translate(${Math.random() * 20 - 10}vw, 105vh) rotate(${Math.random() * 4 - 2}turn)` }],
      { duration: 2200 + Math.random() * 2600, delay: Math.random() * 900, easing: "cubic-bezier(.3,.2,.7,1)" }).finished.then(() => bit.remove());
  }
}

// ------------------------------------------------------------------------------ begin

const wait = (seconds) => new Promise((resolve) => setTimeout(resolve, seconds * 1000));
let knows;
const begun = new Promise((resolve) => { knows = resolve; });
bear.prepared = begun;
// Coglets use this page as Babybear does, through `bear.page` and `bear.act` above.
registerPageAdapter(pageAdapter(bear, bear.tools));
serveSite({ watch, begun, signedIn: () => who.state === "account" });
let came;
async function begin() {
  came = location.hash.slice(1);
  if (came) history.replaceState(null, "", location.pathname);
  who = await connect("GET").then((r) => r.json()).catch(() => who);
  ownerSession(who);
  world.home = who.state === "account";
  if (came === "adopted" && !saved()) {
    // They had only played before they signed in, and their Cogent is as new as the account.
    try {
      localStorage.setItem(key(), localStorage.getItem("playground nobody"));
      localStorage.removeItem("playground nobody");
    } catch { /* Keep any visitor copy if it could not be moved. */ }
  }
  const before = saved();
  // Who just adopted it, or came to find it, meets it in its den.
  load(before && came ? { ...before, place: "den" } : before);
  if (came) scrollTo(0, 0);
  if (world.home) {
    await connect("POST").catch(() => {}); // Their Cogent gets new code if there is some.
    ownerGrowth.refresh();
  }
  ready = true;
  knows();
  wear(bear);
  looks = customize({ bear, meet, onNavigate: where => where === "settings" ? ownerSettings.refresh() : where === "diary" ? ownerDiary.refresh() : where === "log" ? ownerLog.refresh() : undefined });
  follow(bear, { watch, watchAppearance }, choice => looks.syncRemote(choice));
  if (world.home) { $("tab-talk").textContent = "Home"; $("tab-customize").textContent = "Avatar"; }
  looks.route(); // A reload stays on its page.
  document.body.classList.add("ready");
  photos().catch(() => {}); // The page works without, and may be left before they are there.
  await known;
  if (!away) hello();
}
/** Its first words here, once. */
let greeted = false;
async function hello() {
  if (greeted) return;
  greeted = true;
  const { name, deeds } = world.state;
  await wait(0.6);
  if (away) { greeted = false; return; } // It says hello when it is back.
  if (touched) return;
  if (came === "adopted") {
    party();
    bear.feel("love");
    return bear.say(`You signed it! I am yours now${name ? `, and I am ${name}` : ""}. Come in, this is my den. I brought everything along, ${deeds.length ? `and I still know that we ${deeds.at(-1)[0].toLowerCase()}${deeds.at(-1).slice(1)}` : "even the honey"}.`);
  }
  if (came === "not-yet") return bear.say("No hurry. The papers keep, and the honey does too.");
  bear.feel("hello");
  if (world.home) return bear.say(came === "welcome-back" ? "There you are! We already know each other." : "You came back! Shall we go outside, or stay in?");
  if (who.state === "visitor") return bear.say("You came back! I kept everything where you left it.");
  bear.say("Oh, a visitor! Hello. I live in this box, but I hope that it is temporary.");
  await wait(7);
  if (touched || away || document.hidden) return;
  bear.say("Look, I can reach anything on this page. Catch!");
  await world.act(["move ball 52 90", "hop ball"]);
}
/** That bear speaks for the Cogent of this session, which may be newer than this page. */
async function current() {
  const now = await connect("GET").then((r) => r.ok ? r.json() : who).catch(() => who);
  ownerSession(now);
  if (now.state === who.state && now.cogent === who.cogent) return;
  if (now.state === "nobody") again(); else meet();
}
const known = new Promise((resolve) => {
  const turn = () => {
    if (bear.theirs === undefined) return;
    away = bear.theirs;
    document.body.dataset.bear = away ? "theirs" : "ours";
    document.body.toggleAttribute("data-yours", bear.yours);
    world.guest(away, bear.yours);
    resolve();
    if (away) { clearTimeout(soon); $("how").textContent = world.guide(); if (bear.yours && ready) current(); return; }
    if (behind) leave();
    if (bear.waits && bear.lost) meet();
    if (ready) hello();
  };
  bear.addEventListener("cogent-turn", turn);
  turn();
});
begin();
