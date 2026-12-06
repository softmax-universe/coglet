// phrases: show the whiteboard photo | find my photo | show an asset
import { act, rows, unique, assetQuery } from '../_toolbox.mjs';
export default function* findAndShowAsset(obs, mem) {
  const query = assetQuery(obs.request, obs.today);
  let found = yield act('assets_search', query);
  if (!rows(found).length) {
    const { query: _, limit: __, ...window } = query;
    found = yield act('assets_recent', window);
  }
  const asset = unique(found);
  if (!asset) return { status: rows(found).length ? 'needs_selection' : 'not_found', spoken: rows(found).length ? 'Several files match. Which one?' : 'No matching file was found in search or recent files.' };
  const detail = yield act('assets_get', { id: asset.id });
  if (['too_large', 'deferred_disk'].includes(detail.state)) return { status: 'unavailable', spoken: 'The file arrived, but its bytes were not kept.' };
  if (detail.receipt.status !== 'completed') return { status: detail.receipt.status, spoken: 'The file retrieval is queued or unconfirmed; nothing was displayed.' };
  const displays = yield act('displays.list');
  const name = obs.request.display;
  const candidates = rows(displays).filter(d => d.available === true && d.locked !== true && d.headless !== true &&
    d.audience === 'owner' && !d.inMeeting);
  const target = name ? candidates.find(d => d.name?.toLowerCase() === name.toLowerCase())
    : candidates.find(d => d.id === obs.surface.requesterDisplay) ?? candidates.find(d => d.ownerDefault === true);
  if (!target) return { status: 'display_unavailable', spoken: 'No eligible private screen matches; nothing was opened.' };
  yield act('assets_show', { id: asset.id, on: target.id });
  return { spoken: 'Display requested.' };
}
