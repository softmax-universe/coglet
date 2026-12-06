// Synthetic contract-shaped fixture, NOT a native engine transcript.
export const catalog = {
  items: ['copper', 'lead', 'metaglass', 'graphite', 'sand', 'coal', 'silicon'],
  contentBlocks: [
    ['core-shard', 3], ['mechanical-drill', 2], ['conveyor', 1], ['junction', 1], ['router', 1],
    ['copper-wall', 1], ['duo', 1], ['scatter', 2], ['salvo', 2], ['unloader', 1],
    ['combustion-generator', 1], ['power-node', 1], ['graphite-press', 2], ['silicon-smelter', 2], ['mender', 1],
  ].map(([name, size], i) => ({name, size, id: 100 + i, buildable: true})),
};
export function building(name, x, y, options = {}) {
  const size = catalog.contentBlocks.find(b => b.name === name)?.size ?? 1;
  return [x * 65536 + y, name, x, y, size, options.team ?? 1, options.health ?? 100,
    options.rotation ?? 0, 0, options.progress ?? 1, [], options.ammo ?? 0,
    options.config ?? [-1], 1, [], []];
}
export function snapshot(tick = 1, options = {}) {
  const tiles = [];
  for (let y = 0; y < 32; y++) for (let x = 0; x < 32; x++) tiles.push({
    tile: {x, y}, floor: 'stone', staticBlock: 'air', overlay:
      x >= 3 && x <= 4 && y >= 3 && y <= 4 ? 'ore-copper' :
      x >= 19 && x <= 20 && y >= 3 && y <= 4 ? 'ore-lead' :
      x >= 22 && x <= 23 && y >= 21 && y <= 22 ? 'ore-coal' : 'air',
  });
  return {summary: {version: 'v0', stateVersion: tick, coreInventory: {'0': 200, '1': 200, '3': 100, '5': 100},
    team: 1, controlled: 7},
  slice: {version: 'v0', stateVersion: tick, region: {x: 0, y: 0, width: 32, height: 32},
    buildings: [building('core-shard', 12, 12)], plans: [],
    units: [[7, 'alpha', 12, 12, 0, 100, 1, -1, -1, 0, 0, 1, 0, 0]], tiles},
  catalog: structuredClone(catalog), context: {}, ...options};
}
export function advance(s, tick) {
  const copy = structuredClone(s); copy.summary.stateVersion = copy.slice.stateVersion = tick; return copy;
}
export function receipt(dispatch, nativeStatus = 'accepted', tick = dispatch.stateVersion) {
  return {...dispatch, stateVersion: tick, status: nativeStatus === 'accepted' ? 'accepted' : 'failed',
    reasonCode: nativeStatus === 'accepted' ? 'ACCEPTED' : 'EXECUTION_ERROR', nativeStatus};
}
