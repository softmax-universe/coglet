// Private Connect transport. No model-to-person control conversion.
import { avatarOptions } from './avatar-options.js';

export function avatarConversation(host, { conversation, call }) {
  const path = `/avatar-conversation/${encodeURIComponent(conversation)}`;
  let epoch = 0, ended = false, candidates = [];
  const form = document.createElement('form');
  const brief = document.createElement('input');
  brief.maxLength = 256; brief.required = true;
  brief.setAttribute('aria-label', 'Avatar brief');
  brief.placeholder = 'make main #123456';
  const base = document.createElement('select');
  base.setAttribute('aria-label', 'Avatar to revise');
  const submit = document.createElement('button');
  submit.type = 'submit'; submit.textContent = 'Make or revise private options';
  const status = document.createElement('p'); status.role = 'status';
  const refresh = document.createElement('button');
  refresh.type = 'button'; refresh.textContent = 'Refresh authoritative avatar state';
  refresh.addEventListener('click', () => request('avatar_current', {}));
  const cards = document.createElement('div');
  const view = avatarOptions(cards, {}); // No independently authenticated person ingress exists here.
  form.append(brief, base, submit); host.append(form, refresh, status, cards);
  function reset() {
    candidates = [];
    view.clear(); base.replaceChildren(new Option('New alternatives', '')); brief.value = '';
  }
  reset();
  async function request(name, arguments_) {
    if (ended) return;
    const started = ++epoch;
    submit.disabled = true; status.textContent = 'Preparing private options…';
    try {
      const response = await call('POST', path, { name, arguments: arguments_ });
      if (ended || started !== epoch) return;
      if (!response.ok) throw new Error('request refused');
      const data = await response.json();
      if (ended || started !== epoch) return;
      view.show(data);
      candidates = data.candidates.map(c => c.candidate);
      base.replaceChildren(new Option('New alternatives', ''));
      for (const [i, candidate] of data.candidates.entries()) {
        base.add(new Option(`Revise alternative ${i + 1}`, candidate.candidate));
      }
      status.textContent = 'Previews show the bear and its colors only. Selection is unavailable here; nothing is installed.';
    } catch {
      if (!ended && started === epoch) {
        reset();
        status.textContent = 'Avatar outcome unavailable. No automatic retry; ask for current state before continuing.';
      }
    } finally { if (!ended && started === epoch) submit.disabled = false; }
  }
  form.addEventListener('submit', event => {
    event.preventDefault();
    if (base.value) request('avatar_edit', { candidate: base.value, brief: brief.value });
    else request('avatar_make', { brief: brief.value });
  });
  return {
    request,
    scope() { return ended ? undefined : { conversation, candidates: [...candidates] }; },
    deliver(result) {
      if (ended || result?.conversation !== conversation || !Array.isArray(result.calls) || result.calls.length !== 1) return;
      const { name, arguments: args } = result.calls[0];
      if (!['avatar_make', 'avatar_edit', 'avatar_preview', 'avatar_current'].includes(name)) return;
      // The server rechecks ownership and validates all arguments. No identity from the model.
      return request(name, args);
    },
    clear() { epoch++; reset(); status.textContent = ''; submit.disabled = false; },
    close() { ended = true; epoch++; reset(); host.replaceChildren(); },
  };
}
