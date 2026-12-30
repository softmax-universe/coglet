// The Customize tab of the public page. This is a picture, not another face: no talk
// key, microphone, speech or runtime. ADR-0072 still chooses the one active face.
import { draw } from "./babybear/draw.js";
import { Player } from "./babybear/pose.js";
import expressions from "./babybear/expressions.js";
import { AVATARS, COLORS, DEFAULT, ROUTE, paletteOf, wear } from "./babybear/looks.js";

export function customize({ bear, meet }) {
  const $ = (id) => document.getElementById(id);
  const panel = $("customize"), canvas = $("look-preview"), status = $("look-status");
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  let saved, draft, busy = false, frame, end = 0;
  const player = new Player(expressions);
  const say = (text) => { status.textContent = text; };
  for (const [id, choices] of [["look-avatar", AVATARS], ["look-colors", COLORS]]) {
    for (const { id: value, name } of choices) $(id).add(new Option(name, value));
  }
  function unknown(id, value) {
    const select = $(id);
    for (const option of [...select.options]) if (option.dataset.unknown) option.remove();
    if (![...select.options].some((option) => option.value === value)) {
      const option = new Option(`${value} (not available here)`, value);
      option.dataset.unknown = "true";
      select.add(option);
    }
    select.value = value;
  }
  function paint() {
    cancelAnimationFrame(frame);
    if (panel.hidden || !draft || document.hidden) return;
    const still = calm.matches || bear.theirs !== false || performance.now() >= end;
    draw(canvas.getContext("2d"), { ...player.pose(still ? 0.5 : performance.now() / 1000, still), colors: paletteOf(draft) });
    // Idle is a still picture. Only an explicit Try animates, briefly, and never beside
    // the app's/extension's face or with Reduce Motion. The existing renderer does it.
    if (!still) frame = requestAnimationFrame(paint);
  }
  function show() {
    unknown("look-avatar", draft.avatar);
    unknown("look-colors", draft.colors);
    $("look-outfit").textContent = draft.outfit ? `Saved outfit: ${draft.outfit}. This renderer has no outfits yet.` : "Outfits will appear when an avatar pack includes them.";
    paint();
  }
  function enabled() {
    for (const id of ["look-avatar", "look-colors", "look-save", "look-undo", "look-try", "look-behavior"]) $(id).disabled = busy || !draft;
  }
  async function load() {
    busy = true; enabled(); say("Loading your Cogent's looks…");
    try {
      const answer = await fetch(ROUTE);
      if (!answer.ok) throw new Error();
      saved = { ...DEFAULT, ...await answer.json() };
      draft = { ...saved }; show(); say("");
    } catch { say("Could not load your Cogent's looks. Go back to Talk, then try Customize again."); }
    finally { busy = false; enabled(); }
  }
  const tab = async (custom) => {
    panel.hidden = !custom;
    $("talk-content").hidden = custom;
    for (const [id, selected] of [["tab-talk", !custom], ["tab-customize", custom]]) {
      $(id).setAttribute("aria-selected", String(selected));
      $(id).tabIndex = selected ? 0 : -1;
    }
    if (!custom) { cancelAnimationFrame(frame); return; }
    if (!draft) {
      if (!await meet()) return say("Meet your Cogent in Talk first, then try again.");
      await load();
    } else paint();
  };
  $("tab-talk").addEventListener("click", () => tab(false));
  $("tab-customize").addEventListener("click", () => tab(true));
  for (const id of ["tab-talk", "tab-customize"]) $(id).addEventListener("keydown", (event) => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const custom = event.key === "End" || (event.key !== "Home" && id === "tab-talk");
    $(custom ? "tab-customize" : "tab-talk").focus(); tab(custom);
  });
  for (const [id, part] of [["look-avatar", "avatar"], ["look-colors", "colors"]]) $(id).addEventListener("change", () => {
    draft[part] = $(id).value; paint(); say("Not saved yet.");
  });
  $("look-undo").addEventListener("click", () => { draft = { ...saved }; show(); say("Unsaved changes undone."); });
  $("look-save").addEventListener("click", async () => {
    busy = true; enabled(); say("Saving…");
    try {
      const answer = await fetch(ROUTE, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(draft) });
      if (!answer.ok) throw new Error();
      saved = await answer.json(); draft = { ...saved }; show();
      await wear(bear); say("Saved. Your Cogent keeps these looks.");
    } catch { say("Not saved. Your changes are still here; try Save again."); }
    finally { busy = false; enabled(); }
  });
  $("look-try").addEventListener("click", () => {
    player.show($("look-behavior").value, calm.matches || bear.theirs !== false ? 0 : performance.now() / 1000);
    end = performance.now() + 2400; paint();
  });
  for (const event of ["cogent-turn"]) bear.addEventListener(event, paint);
  calm.addEventListener("change", paint);
  document.addEventListener("visibilitychange", paint);
  enabled();
}
