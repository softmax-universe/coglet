// phrases: stage mcp write | change connected app
import { act, done, callArgs } from '../_toolbox.mjs';
export default function stageMcpWrite(obs, mem, params) {
  if (!mem.phase) return act('mcp.call', callArgs(params.lookup), { phase: 'looked_up' });
  if (mem.phase === 'looked_up') return act('mcp.write_call', callArgs(params.write), { phase: 'written' });
  return done();
}
