// phrases: open and extract; extract text; extract tables; extract links
import { act, initialPage, uniqueControl, batchAct, snapshotAct, keepAct,
  terminal, waiting, finishWaiting, failedBatch } from '../_toolbox.mjs';

export default function openAndExtract(obs, mem = {}, params = {}) {
  const start = initialPage(obs, mem, params);
  if (start) return start;
  if (mem.phase === 'waiting') return finishWaiting(mem);
  if (mem.phase === 'kept') return terminal('completed', 'extraction_complete');
  const mode = params.mode === 'text' ? 'article' : (params.mode || 'article');
  const maxPages = params.maxPages ?? 1;
  if (!Number.isSafeInteger(maxPages) || maxPages < 1 || maxPages > 100) return terminal('refused', 'invalid_page_budget');
  if (mem.phase === 'ready' || mem.phase === 'page-ready') {
    return act('browser.extract', { tab_id: obs.snapshot.tab_id, mode, max_bytes: params.maxBytes ?? 65536 },
      { phase: 'extracted', page: mem.page || 1, previousText: mem.previousText });
  }
  if (mem.phase === 'extracted') {
    if (!obs.receipt.text.trim()) return waiting(obs.snapshot.tab_id, 'empty_extraction', 'The host returned no extraction data. Review the retained page.', 'no_progress');
    if (obs.receipt.truncated) return waiting(obs.snapshot.tab_id, 'extraction_truncated', 'The host extraction was truncated. Narrow the page or choose explicit pagination.');
    if (mem.page > 1 && mem.previousText === obs.receipt.text) {
      return waiting(obs.snapshot.tab_id, 'pagination_no_progress', 'Pagination returned unchanged content. Review the retained page.', 'no_progress');
    }
    // There is no wire cursor. Pagination is an explicitly named visible control.
    if (params.nextLabel && mem.page < maxPages) {
      const candidates = obs.snapshot.nodes.filter(n => n.name.toLowerCase() === params.nextLabel.toLowerCase() && n.interactive && !n.disabled);
      if (candidates.length) return batchAct(obs.snapshot,
        [{ kind: 'click', ref: uniqueControl(obs.snapshot, params.nextLabel).ref }], { phase: 'next-page', page: mem.page + 1, previousText: obs.receipt.text });
    }
    return params.keep === false ? terminal('completed', 'extraction_complete') : keepAct(obs.snapshot.tab_id, 'result', { phase: 'kept' });
  }
  if (mem.phase === 'next-page') {
    if (obs.error || (failedBatch(obs) && obs.receipt?.stop !== 'navigated')) return waiting(obs.snapshot.tab_id, 'pagination_barrier', 'Pagination stopped at a host barrier or dialog.');
    return snapshotAct(obs.snapshot.tab_id, { phase: 'page-ready', page: mem.page, previousText: mem.previousText });
  }
  return terminal('no_progress', 'unknown_phase');
}
