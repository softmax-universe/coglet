// phrases: compare tabs; compare tables; compare pages
import { act, snapshotAct, keepAct, terminal, waiting, finishWaiting } from '../_toolbox.mjs';

export default function compareTabsTable(obs, mem = {}, params = {}) {
  if (!Array.isArray(params.urls) || params.urls.length < 2 || params.urls.length > 20) return terminal('refused', 'comparison_requires_two_to_twenty_urls');
  if (mem.phase === 'waiting') return finishWaiting(mem);
  const index = mem.index || 0, pages = mem.pages || [];
  if (!mem.phase || mem.phase === 'next') return act('browser.open', {
    url: params.urls[index], task_label: params.taskLabel || 'Browser comparison',
  }, { phase: 'opened', index, pages });
  if (mem.phase === 'opened') return snapshotAct(obs.snapshot.tab_id, { phase: 'ready', index, pages });
  if (mem.phase === 'ready') return act('browser.extract', {
    tab_id: obs.snapshot.tab_id, mode: 'tables', max_bytes: params.maxBytes ?? 65536,
  }, { phase: 'extracted', index, pages });
  if (mem.phase === 'extracted') {
    if (!obs.receipt.text.trim()) return waiting(obs.snapshot.tab_id, 'empty_extraction', 'This comparison page returned no table data. Review the retained page.', 'no_progress');
    if (obs.receipt.truncated) return waiting(obs.snapshot.tab_id, 'extraction_truncated', 'Comparison data was truncated; narrow this page before comparing.');
    const page = { url: obs.snapshot.url, title: obs.snapshot.title,
      rows: obs.receipt.text === '' ? [] : obs.receipt.text.split('\n').map(r => r.split('\t')) };
    return keepAct(obs.snapshot.tab_id, 'result', { phase: 'kept', index, pages: [...pages, page] });
  }
  if (mem.phase === 'kept') return index + 1 < params.urls.length
    ? act('browser.open', { url: params.urls[index + 1], task_label: params.taskLabel || 'Browser comparison' },
      { phase: 'opened', index: index + 1, pages })
    : terminal('completed', 'comparison_complete', { pages });
  return terminal('no_progress', 'unknown_phase');
}
