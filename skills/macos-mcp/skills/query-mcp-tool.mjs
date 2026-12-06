// phrases: query mcp tool | read connected app
import { act, done, callArgs } from '../_toolbox.mjs';
export default function queryMcpTool(obs, mem, params) {
  if (mem.sent) return done();
  const matches = obs.catalog.tools.filter(t => t.server === params.server && t.tool === params.tool && t.effect === 'read');
  if (matches.length !== 1) return { outcome: 'refused' };
  return act('mcp.call', callArgs(params), { sent: true });
}
