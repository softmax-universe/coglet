// Private conversation cards, not the active face or Customize's Stage.
import { bears } from './babybear/catalog.js';
import { draw } from './babybear/draw.js';
import { poseOf } from './babybear/pose.js';

/** Mount only inside the authenticated owner's private conversation.
 * person must use a separate authenticated person-control ingress, never a
 * model tool, and return the authoritative {revision, selected} on success.
 */
export function avatarOptions(host, { person }) {
  let state, busy = false, epoch = 0;
  const status = document.createElement('p'); status.role = 'status';
  const cards = document.createElement('div');
  const undo = document.createElement('button'); undo.type = 'button'; undo.textContent = 'Undo avatar selection';
  host.append(cards, undo, status);
  const buttons = () => host.querySelectorAll('button');
  function enable() {
    for (const b of buttons()) b.disabled = busy || !person;
    undo.disabled = busy || !person || !state || state.revision === 0;
  }
  async function choose(event, action, candidate) {
    // Synthetic events/model output are not person consent. The server must
    // independently segregate person ingress; this is not an auth credential.
    if (!event.isTrusted || busy || !state) return;
    busy = true; enable();
    const revision = state.revision, started = epoch;
    try {
      const next = await person(action, { ...(candidate ? { candidate } : {}), expected_revision: revision });
      if (started !== epoch) return;
      state = next;
      status.textContent = state.selected ? 'Selected this private authoring choice. Not installed.' : 'No authoring choice selected.';
    } catch { if (started === epoch) status.textContent = 'Selection outcome unavailable. Refresh this conversation before trying again.'; }
    finally { if (started === epoch) { busy = false; enable(); } }
  }
  undo.addEventListener('click', e => choose(e, 'undo'));
  return {
    show(response) {
      if (busy) throw new Error('person action in progress');
      state = response.current;
      cards.replaceChildren();
      for (const preview of response.candidates) {
        const bear = bears.find(b => b.name.toLowerCase() === preview.visual.avatar);
        if (!bear) throw new Error('unsupported preview');
        const card = document.createElement('section');
        const caption = document.createElement('p');
        caption.textContent = `${bear.name}: compact color preview only; outfit ${preview.choice.outfit}, behavior ${preview.choice.behavior}, style ${preview.choice.style} are not rendered. Not installed.`;
        const canvas = document.createElement('canvas'); canvas.width = canvas.height = 240;
        canvas.setAttribute('role', 'img'); canvas.setAttribute('aria-label', caption.textContent);
        const palette = preview.visual.palette;
        if (!Object.values(palette).every(c => /^#[0-9a-f]{6}$/i.test(c))) throw new Error('invalid palette');
        canvas.style.backgroundColor = palette.bg;
        draw(canvas.getContext('2d'), { ...poseOf({ pose: { blink: 0, life: 0, breathe: 0 } }, .5, .5),
          appearance: { ...bear, colors: palette, legacy: false } });
        const select = document.createElement('button'); select.type = 'button';
        select.textContent = `Select ${bear.name} authoring choice`;
        select.addEventListener('click', e => choose(e, 'select', preview.candidate));
        card.append(canvas, caption, select); cards.append(card);
      }
      status.textContent = 'Private options. Nothing changes until you select an exact choice.';
      enable();
    },
    clear() { epoch++; busy = false; state = undefined; cards.replaceChildren(); status.textContent = ''; enable(); },
  };
}
