import {readFile} from 'node:fs/promises';
import bootstrap from './skills/bootstrap-extraction.mjs';
import belt from './skills/route-conveyor-belt.mjs';
import defense from './skills/build-defense-perimeter.mjs';
import ammo from './skills/supply-turret-ammo.mjs';
import repair from './skills/repair-damaged-base.mjs';
import power from './skills/advance-power-and-silicon.mjs';

const skills = new Map([
  ['advance-power-and-silicon', power], ['bootstrap-extraction', bootstrap],
  ['build-defense-perimeter', defense], ['repair-damaged-base', repair],
  ['route-conveyor-belt', belt], ['supply-turret-ammo', ammo],
]);
const normalize = text => text.normalize('NFKC').toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
// Fixed imports bound the editable index to this pack; user text is never an import path.
export const phraseIndex = Object.freeze((await Promise.all([...skills].map(async ([name]) => {
  const source = await readFile(new URL(`./skills/${name}.mjs`, import.meta.url), 'utf8');
  const phrases = source.match(/^\/\/ phrases:\s*(.+)$/m)?.[1].split(';').map(normalize) ?? [];
  return phrases.map(phrase => Object.freeze({name, phrase}));
}))).flat().sort((a, b) => b.phrase.length - a.phrase.length || a.name.localeCompare(b.name, 'en')));

export function recall(text, mem = {}) {
  if (typeof text !== 'string' || text.length > 4096) return null;
  const words = ` ${normalize(text)} `;
  const hit = phraseIndex.find(({phrase}) => words.includes(` ${phrase} `));
  if (!hit) return null;
  const parameters = {};
  if (hit.name === 'bootstrap-extraction') parameters.item = ['copper', 'lead', 'coal'].find(v => words.includes(` ${v} `));
  if (hit.name === 'build-defense-perimeter') parameters.direction = ['north', 'south', 'east', 'west'].find(v => words.includes(` ${v} `));
  if (hit.name === 'supply-turret-ammo' && words.includes(' scatters ')) parameters.turret = 'scatter';
  return {name: hit.name, skill: skills.get(hit.name), mem: {...mem, ...parameters}};
}
