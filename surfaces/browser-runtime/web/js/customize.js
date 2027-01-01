// Rendering-only Customize. The corner face alone owns interaction and presence.
import { bears, schemes } from "./babybear/catalog.js";
import { appearance } from "./babybear/selection.js";
import { Stage } from "./babybear/stage.js";
import { Stage3D, pictures } from "./babybear/bear-stage.js";
import { DEFAULT, ROUTE, avatarOf, bearOf, selectionOf, apply, broadcast } from "./babybear/looks.js";

export function customize({ bear, meet, stage, onNavigate = () => {} }) {
  const $ = id => document.getElementById(id), panel = $("customize");
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  let saved, draft, elsewhere, busy = false, frame, loading, painted, wanted;
  stage ??= new Stage3D($("look-preview"), () => paint());
  const portraits = new Map(); // 3D tiles already drawn, by scheme and bear
  const curtains = new Map(); // 2D drawing data URLs used as sliding stage curtains
  const curtainCanvas = document.createElement("canvas");
  curtainCanvas.width = curtainCanvas.height = 160;
  function curtainOf(bearId, scheme) {
    const key = `${scheme} ${bearId}`;
    if (!curtains.has(key)) {
      const tile = new Stage(curtainCanvas); tile.select({ bear: bearId, scheme });
      tile.draw(.5, true);
      const g = curtainCanvas.getContext("2d");
      g.save(); g.setTransform(1, 0, 0, 1, 0, 0); g.globalCompositeOperation = "destination-over";
      g.fillStyle = tile.look.colors.bg; g.fillRect(0, 0, 160, 160); g.restore();
      curtains.set(key, `url(${curtainCanvas.toDataURL()})`);
    }
    return curtains.get(key);
  }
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
    if (painted !== chosen.scheme) {
      painted = chosen.scheme;
      for (const [index, button] of [...$("look-avatar").children].entries()) {
        let frame = button.querySelector(".look-frame");
        if (!frame) {
          frame = document.createElement("span"); frame.className = "look-frame"; frame.setAttribute("aria-hidden", "true");
          const canvas = document.createElement("canvas"); canvas.width = canvas.height = 160;
          const curtain = document.createElement("span"); curtain.className = "look-curtain";
          curtain.innerHTML = '<i class="look-curtain-l"></i><i class="look-curtain-r"></i>';
          frame.append(canvas, curtain); button.prepend(frame);
        }
        const canvas = frame.querySelector("canvas");
        const curtain = frame.querySelector(".look-curtain");
        const bearId = bears[index].id;
        delete canvas.dataset.renderer;
        const cached = portraits.get(`${chosen.scheme} ${bearId}`);
        if (cached) {
          const g = canvas.getContext("2d");
          g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, 160, 160); g.drawImage(cached, 0, 0);
          canvas.dataset.renderer = "3d";
          delete button.dataset.loading;
        } else {
          canvas.getContext("2d").clearRect(0, 0, 160, 160);
          curtain.style.setProperty("--curtain", curtainOf(bearId, chosen.scheme));
          button.dataset.loading = "true";
        }
      }
    }
    enabled(); paint(); portray();
  }
  // Show split 2D-drawing curtains that slide apart once each 3D tile is rendered.
  function portray() {
    const scheme = painted;
    if (panel.hidden || document.hidden) { wanted = undefined; return; }
    if (wanted?.scheme === scheme) return;
    const run = wanted = { scheme };
    const active = () => wanted === run && !panel.hidden && !document.hidden;
    const put = (id, picture, solid) => {
      const button = $("look-avatar").children[bears.findIndex(b => b.id === id)];
      const canvas = button.querySelector("canvas");
      const g = canvas.getContext("2d");
      g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, 160, 160); g.drawImage(picture, 0, 0);
      canvas.dataset.renderer = solid ? "3d" : "compact";
      delete button.dataset.loading;
    };
    if (bears.every(b => portraits.has(`${scheme} ${b.id}`))) return bears.forEach(b => put(b.id, portraits.get(`${scheme} ${b.id}`), true));
    pictures(scheme, 160, (id, picture, solid) => {
      if (!active()) return false;
      if (solid) portraits.set(`${scheme} ${id}`, picture);
      put(id, picture, solid);
    }, active);
  }
  async function load() {
    busy = true; enabled(); say("Loading your Cogent's looks…");
    try {
      const answer = await fetch(ROUTE); if (!answer.ok) throw new Error();
      saved = newest({ ...DEFAULT, ...await answer.json() }); draft = { ...saved };
      apply(bear, saved); show(); say("");
    } catch { say("Could not load your Cogent's looks. Go back to Talk, then try Customize again."); }
    finally { busy = false; enabled(); }
  }
  async function tab(custom, settings = false, diary = false, log = false) {
    panel.hidden = !custom; $("talk-content").hidden = custom || settings || diary || log;
    const ownerPanel = $("settings");
    if (ownerPanel) ownerPanel.hidden = !settings;
    if ($("diary")) $("diary").hidden = !diary;
    if ($("activity-log")) $("activity-log").hidden = !log;
    document.body.classList.toggle("editing-settings", settings || diary || log);
    document.body.classList.toggle("customizing", custom);
    for (const [id, selected] of [["tab-talk", !custom && !settings && !diary && !log], ["tab-customize", custom], ["tab-settings", settings], ["tab-diary", diary], ["tab-log", log]].filter(([id]) => $(id))) {
      $(id).setAttribute("aria-selected", String(selected)); $(id).tabIndex = selected ? 0 : -1;
    }
    const fetched = await onNavigate(log ? "log" : diary ? "diary" : settings ? "settings" : custom ? "customize" : "talk");
    cancelAnimationFrame(frame);
    if (!custom) { wanted = undefined; return log ? fetched : undefined; }
    if (!draft) {
      if (!loading) loading = (async () => { if (await meet()) await load(); else say("Meet your Cogent in Talk first, then try again."); })().finally(() => { loading = undefined; });
      await loading;
    }
    paint(); if (draft) portray();
  }
  $("tab-talk").addEventListener("click", () => tab(false));
  bear.addEventListener("click", () => { if (!panel.hidden) tab(false); });
  $("tab-customize").addEventListener("click", () => tab(true));
  $("tab-settings")?.addEventListener("click", () => tab(false, true));
  $("tab-diary")?.addEventListener("click", () => tab(false, false, true));
  $("tab-log")?.addEventListener("click", () => tab(false, false, false, true));
  for (const id of ["tab-talk", "tab-customize", "tab-settings", "tab-diary", "tab-log"].filter(id => $(id))) $(id).addEventListener("keydown", event => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const tabs = ["tab-talk", "tab-customize", "tab-settings", "tab-diary", "tab-log"].filter(id => $(id) && !$(id).hidden);
    const index = event.key === "Home" ? 0 : event.key === "End" ? tabs.length - 1 :
      (tabs.indexOf(id) + (event.key === "ArrowLeft" ? -1 : 1) + tabs.length) % tabs.length;
    $(tabs[index]).focus(); tab(tabs[index] === "tab-customize", tabs[index] === "tab-settings", tabs[index] === "tab-diary", tabs[index] === "tab-log");
  });
  /** `choice`, or what another surface saved after it. */
  const newest = choice => elsewhere?.revision > choice.revision ? { ...DEFAULT, ...elsewhere } : choice;
  /** The account's looks changed on another surface. An unsaved draft keeps its old
   *  revision, so that saving it is refused once instead of overwriting them. */
  function syncRemote(choice) {
    elsewhere = choice;
    if (!draft || busy) return; // Opening Customize reads them. A load or Save takes the newest.
    if (changed()) return say("Your Cogent's looks changed elsewhere. Your draft is still here.");
    saved = { ...DEFAULT, ...choice }; draft = { ...saved }; show(); say("");
  }
  $("look-undo").addEventListener("click", () => { saved = newest(saved); draft = { ...saved }; stage.show("idle"); show(); say("Unsaved changes undone."); });
  $("look-save").addEventListener("click", async () => {
    busy = true; enabled(); say("Saving…");
    try {
      const payload = {
        avatar: draft.avatar, colors: draft.colors, outfit: draft.outfit,
        ...(typeof saved.revision === "number" ? { if_revision: saved.revision } : {}),
      };
      const answer = await fetch(ROUTE, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(payload) });
      if (answer.status === 409) {
        saved = { ...DEFAULT, ...await answer.json() }; show();
        say("Your Cogent's looks changed elsewhere. Your draft is still here; try Save again.");
        return;
      }
      if (!answer.ok) throw new Error();
      const kept = { ...DEFAULT, ...await answer.json() }; broadcast(kept);
      saved = newest(kept); draft = { ...saved }; apply(bear, saved); show(); say("Saved. Your Cogent keeps these looks.");
    } catch { say("Not saved. Your changes are still here; try Save again."); }
    finally { busy = false; enabled(); }
  });
  calm.addEventListener("change", paint);
  document.addEventListener("visibilitychange", () => { if (draft) portray(); });
  document.addEventListener("visibilitychange", paint);
  enabled();
  return { syncRemote, async navigate(where) {
    if (!["talk", "customize", "settings", "diary", "log"].includes(where) || (["settings", "diary", "log"].includes(where) && $(`tab-${where}`)?.hidden)) return false;
    const fetched = await tab(where === "customize", where === "settings", where === "diary", where === "log");
    return where === "log" ? fetched === true : true;
  } };
}
