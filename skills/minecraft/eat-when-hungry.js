// Adapted from coworld-minecraft/game-pack/skills/eat-when-hungry.js; MIT: THIRD_PARTY_NOTICES.md.
// phrases: eat | i am hungry
import { T, FOOD, once } from './survival-toolbox.js';
export function policy(o, m) {
  if (m._tag) return once(o, m);
  if (o.own.food === undefined) return { failed: 'unsupported observation: food; configure survival sensor' };
  if (o.own.food >= (T.P(o).below ?? 15)) return { done: true };
  const item = Object.keys(o.items).find(k => FOOD.test(k) && o.items[k] > 0);
  return item ? once(o, m, { kind: 'eat', item, timeout: 30 }) : { failed: 'no food: run get-food' };
}
