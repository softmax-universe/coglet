// The playground's page tools: what a planner calls to look, act and check, instead of
// writing every action blind. The Cogent's face runs them (guests/planner.rs), and the site
// coglet takes the same calls. guests/page-tools.json says what the model is told of them.
import { PICTURES, TOYS } from "./art.js";
import { TEXTS } from "./texts.js";

const MOST_BYTES = 5000, MOST_TEXT = 4000;
const bytes = (value) => new TextEncoder().encode(JSON.stringify(value)).length;

const area = (x, y) => [y < 60 ? "sky" : "ground", x < 35 ? "left" : x > 65 ? "right" : "center"];

/** Everything on the page that can be asked about, as it is now. */
export function things(world) {
  const { state } = world, spots = world.spots();
  const all = Object.entries({ ...TOYS, ...PICTURES }).map(([id, { about }]) => {
    const worn = state.hat === id, [x, y] = state.things[id].map(Math.round), placed = state.placements[id];
    const near = Object.entries({ ...state.things, ...spots })
      .filter(([other]) => other !== id && other !== state.hat)
      .map(([other, [a, b]]) => [other, Math.hypot(a - x, b - y)])
      .filter(([, far]) => far < 12).sort(([, a], [, b]) => a - b)[0]?.[0];
    return {
      id, kind: Object.hasOwn(TOYS, id) ? "toy" : "photo", what: about, ...(worn ? {} : { x, y }),
      area: worn ? ["head"] : area(x, y), size: state.sizes[id] ?? "normal",
      ...(placed && { [placed.relation]: placed.target }), ...(near && !worn && { near }),
      ...(worn || state.resting[id] ? { state: worn ? "worn" : "resting" } : {}),
      actions: ["move", "place", "size", "hop", "wear"],
    };
  });
  for (const [id, [x, y]] of Object.entries(spots)) all.push({ id, kind: "landmark", x: Math.round(x), y: Math.round(y), area: area(x, y) });
  const control = (id, value, actions) => all.push({ id, kind: "control", state: String(value), actions });
  control("sky", state.hour, ["sky"]);
  control("weather", state.weather, ["weather"]);
  control("lamp-switch", state.lamp ? "on" : "off", ["lamp"]);
  control("record", state.tune, ["music"]);
  for (const [id, words] of world.signs()) all.push({ id, kind: "sign", what: words.slice(0, 200), actions: ["write"] });
  return all;
}

function query(world, { kind, name, area: where, state, offset } = {}) {
  const has = (text, part) => String(text ?? "").toLowerCase().includes(String(part).toLowerCase());
  // A model may well write "toys".
  const one = (word) => String(word).toLowerCase().replace(/s$/, "");
  const found = things(world).filter((thing) => (!kind || thing.kind === one(kind))
    && (!name || has(thing.id, name) || has(thing.what, name))
    && (!where || thing.area?.includes(String(where).toLowerCase()))
    && (!state || has(thing.state, state) || thing.size === state));
  const from = Number.isInteger(offset) && offset > 0 ? offset : 0, shown = [];
  for (const thing of found.slice(from)) {
    if (shown.length && bytes([...shown, thing]) > MOST_BYTES) break;
    shown.push(thing);
  }
  return { total: found.length, shown: shown.length, things: shown };
}

const settings = ({ state }) => ({
  place: state.place, hour: state.hour, weather: state.weather, lamp: state.lamp ? "on" : "off", music: state.tune,
  wearing: state.hat ?? "nothing", open_text: state.text, marks: state.marks.length, notes: state.notes.length,
  rewritten: Object.keys(state.words).length, name: state.name,
});

/** Carries out `lines` with `act`, and says what is different afterwards. */
async function acting(world, act, { lines } = {}, live) {
  if (!Array.isArray(lines) || !lines.every((line) => typeof line === "string")) return { error: "lines must be a list of action lines" };
  const wanted = lines.map((line) => line.replace(/^[\s>]+/, "").slice(0, 4096)).filter(Boolean).slice(0, 16);
  const snapshot = () => new Map([...things(world).filter((t) => t.kind !== "landmark"), { id: "settings", ...settings(world) }]
    .map((thing) => [thing.id, thing]));
  const before = snapshot(), failed = await act(wanted, live), after = snapshot();
  const changed = [...after.values()]
    .filter((thing) => JSON.stringify({ ...thing, near: 0 }) !== JSON.stringify({ ...before.get(thing.id), near: 0 }))
    .map(({ actions: _, what: __, ...thing }) => thing);
  return { done: wanted.length - failed.length, failed: failed.slice(0, 16).map((line) => line.slice(0, 100)),
    ...(lines.length > wanted.length && { not_run: lines.length - wanted.length }), changed };
}

/** One call of a tool. `act(lines, live)` resolves to the lines that failed, and `live()`
 *  says whether the person still wants this. */
export async function runTool(world, act, name, args, live = () => true) {
  switch (name) {
    case "page_describe": {
      const counts = {};
      for (const { kind } of things(world)) counts[kind] = (counts[kind] ?? 0) + 1;
      return { ...settings(world), counts, texts: [...Object.keys(TEXTS), "own"], actions: world.actions };
    }
    case "page_query": return query(world, args);
    case "page_look": {
      const thing = things(world).find(({ id }) => id === args?.id);
      return thing ?? { error: "there is nothing with that id; use page_query" };
    }
    case "page_act": return acting(world, act, args, live);
    case "page_read": {
      const id = args?.id;
      if (id === "signs") return { id, signs: Object.fromEntries(world.signs()) };
      if (id === "notes") return { id, notes: world.state.notes };
      const read = world.textOf(id);
      if (!read) return { error: `there is no text ${String(id).slice(0, 40)}` };
      const text = read.text.slice(0, MOST_TEXT).toWellFormed();
      return { id, title: read.title, text, ...(text.length < read.text.length && { cut: `${read.text.length - text.length} more characters are not shown` }) };
    }
    default: return { error: "there is no such tool" };
  }
}
