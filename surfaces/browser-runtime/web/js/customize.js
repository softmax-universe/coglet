// Rendering-only Customize. The corner face alone owns interaction and presence.
import { bears, schemes } from "./babybear/catalog.js";
import { appearance } from "./babybear/selection.js";
import { Stage } from "./babybear/stage.js";
import { DEFAULT, ROUTE, avatarOf, bearOf, selectionOf, apply } from "./babybear/looks.js";

export function customize({ bear, meet, stage = new Stage(document.getElementById("look-preview")) }) {
  const $ = id => document.getElementById(id), panel = $("customize");
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  let saved, draft, busy = false, frame, loading, painted;
  const say = text => { $("look-status").textContent = text; };
  const changed = () => JSON.stringify(draft) !== JSON.stringify(saved);
  function enabled() {
    panel.querySelectorAll("button[role=radio], #look-behaviors button").forEach(b => { b.disabled = busy || !draft; });
    for (const id of ["look-save", "look-undo"]) $(id).disabled = busy || !draft || !changed();
  }
  function paint() {
    cancelAnimationFrame(frame);
    if (panel.hidden || !draft || document.hidden) return;
    stage.draw(performance.now() / 1000, calm.matches);
    if (!calm.matches) frame = requestAnimationFrame(paint);
  }
  // Roving radio focus, with native button activation for Space/Enter.
  function radios(host, choices, choose) {
    for (const { value, name } of choices) {
      const button = document.createElement("button");
      button.type = "button"; button.role = "radio"; button.dataset.value = value;
      button.setAttribute("aria-label", name); button.textContent = name;
      button.addEventListener("click", () => { if (draft) choose(value); });
      host.append(button);
    }
    host.addEventListener("keydown", event => {
      const buttons = [...host.querySelectorAll("button")];
      const index = buttons.indexOf(document.activeElement);
      if (index < 0 || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
      event.preventDefault();
      const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 :
        (index + (["ArrowLeft", "ArrowUp"].includes(event.key) ? -1 : 1) + buttons.length) % buttons.length;
      if (!buttons[next].disabled) { buttons[next].focus(); buttons[next].click(); }
    });
  }
  radios($("look-avatar"), bears.map(b => ({ value: avatarOf(b), name: b.name })), value => {
    draft.avatar = value; show(); stage.show("hello"); paint(); say("Not saved yet.");
  });
  radios($("look-colors"), schemes.map(s => ({ value: s.name, name: s.label })), value => {
    draft.colors = value; show(); say("Not saved yet.");
  });
  for (const [name, label] of [["idle", "Resting"], ["happy", "Happy"], ["thinking", "Thinking"],
    ["speaking", "Speaking"], ["laughing", "Laughing"], ["hello", "Wave"], ["hug", "Hug"],
    ["dance", "Dance"], ["sleepy", "Sleepy"], ["surprised", "Surprised"]]) {
    const button = document.createElement("button"); button.type = "button"; button.textContent = label;
    button.addEventListener("click", () => { stage.show(name); paint(); });
    $("look-behaviors").append(button);
  }
  function show() {
    const chosen = selectionOf(draft), look = appearance(chosen);
    stage.select(chosen);
    $("look-preview").style.background = look.colors.bg;
    $("look-name").textContent = look.name;
    $("look-about").textContent = bearOf(draft.avatar) ? `Your ${look.kind} companion.` :
      `Your saved bear, ${draft.avatar}, is not available here. It stays saved.`;
    $("look-scheme").textContent = schemes.find(s => s.name === draft.colors)?.label ?? `${draft.colors} (unavailable)`;
    for (const [id, value] of [["look-avatar", draft.avatar === "classic" ? avatarOf(bears[0]) : draft.avatar], ["look-colors", draft.colors]]) {
      const buttons = [...$(id).children];
      for (const button of buttons) {
        const selected = button.dataset.value === value;
        button.setAttribute("aria-checked", String(selected)); button.tabIndex = selected ? 0 : -1;
      }
      if (!buttons.some(b => b.tabIndex === 0)) buttons[0].tabIndex = 0;
    }
    for (const button of $("look-colors").children) {
      const palette = appearance({ ...chosen, scheme: button.dataset.value }).colors;
      button.style.background = `linear-gradient(135deg, ${palette.main} 50%, ${palette.muzzle} 50%)`;
    }
    if (painted !== chosen.scheme) for (const [index, button] of [...$("look-avatar").children].entries()) {
      painted = chosen.scheme;
      const canvas = button.querySelector("canvas") ?? document.createElement("canvas");
      canvas.width = canvas.height = 160; canvas.setAttribute("aria-hidden", "true");
      const tile = new Stage(canvas); tile.select({ ...chosen, bear: bears[index].id });
      tile.draw(.5, true); button.prepend(canvas);
    }
    enabled(); paint();
  }
  async function load() {
    busy = true; enabled(); say("Loading your Cogent's looks…");
    try {
      const answer = await fetch(ROUTE); if (!answer.ok) throw new Error();
      saved = { ...DEFAULT, ...await answer.json() }; draft = { ...saved };
      apply(bear, saved); show(); say("");
    } catch { say("Could not load your Cogent's looks. Go back to Talk, then try Customize again."); }
    finally { busy = false; enabled(); }
  }
  async function tab(custom) {
    panel.hidden = !custom; $("talk-content").hidden = custom;
    document.body.classList.toggle("customizing", custom);
    for (const [id, selected] of [["tab-talk", !custom], ["tab-customize", custom]]) {
      $(id).setAttribute("aria-selected", String(selected)); $(id).tabIndex = selected ? 0 : -1;
    }
    cancelAnimationFrame(frame);
    if (!custom) return;
    if (!draft) {
      if (!loading) loading = (async () => { if (await meet()) await load(); else say("Meet your Cogent in Talk first, then try again."); })().finally(() => { loading = undefined; });
      await loading;
    }
    paint();
  }
  $("tab-talk").addEventListener("click", () => tab(false));
  bear.addEventListener("click", () => { if (!panel.hidden) tab(false); });
  $("tab-customize").addEventListener("click", () => tab(true));
  for (const id of ["tab-talk", "tab-customize"]) $(id).addEventListener("keydown", event => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const custom = event.key === "End" || (event.key !== "Home" && id === "tab-talk");
    $(custom ? "tab-customize" : "tab-talk").focus(); tab(custom);
  });
  $("look-undo").addEventListener("click", () => { draft = { ...saved }; stage.show("idle"); show(); say("Unsaved changes undone."); });
  $("look-save").addEventListener("click", async () => {
    busy = true; enabled(); say("Saving…");
    try {
      const answer = await fetch(ROUTE, { method: "PUT", headers: { "content-type": "application/json" }, 
        // A save is a choice: name today's bear, so that it is not taken for no choice.
        body: JSON.stringify(draft.avatar === DEFAULT.avatar ? { ...draft, avatar: avatarOf(bears[0]) } : draft) });
      if (!answer.ok) throw new Error();
      saved = await answer.json(); draft = { ...saved }; apply(bear, saved); show(); say("Saved. Your Cogent keeps these looks.");
    } catch { say("Not saved. Your changes are still here; try Save again."); }
    finally { busy = false; enabled(); }
  });
  calm.addEventListener("change", paint);
  document.addEventListener("visibilitychange", paint);
  enabled();
}
