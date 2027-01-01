// Private conversation cards, not the active face or Customize's Stage.
import { stills } from './babybear/bear-stage.js';
import { bears } from './babybear/catalog.js';
import { draw } from './babybear/draw.js';
import { poseOf } from './babybear/pose.js';

/** Mount only inside the authenticated owner's private conversation.
 * person must use a separate authenticated person-control ingress, never a
 * model tool, and return the authoritative {revision, selected} on success.
 */
export function avatarOptions(host, { person }) {
  // `epoch` retires person actions, `drawn` the pictures of cards that are gone.
  let state, busy = false, epoch = 0, drawn = 0;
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
      const current = ++drawn, looks = [], painted = [];
      for (const preview of response.candidates) {
        const card = document.createElement('section');
        const caption = document.createElement('p');
        const bear = bears.find(b => b.name.toLowerCase() === preview.visual.avatar);
        if (!bear) {
          caption.textContent = 'No preview: this type of avatar is not supported here. Not installed.';
          card.append(caption); cards.append(card);
          continue;
        }
        const palette = preview.visual.palette;
        if (!Object.values(palette).every(c => /^#[0-9a-f]{6}$/i.test(c))) throw new Error('invalid palette');
        const canvas = document.createElement('canvas'); canvas.width = canvas.height = 240;
        canvas.setAttribute('role', 'img');
        canvas.style.backgroundColor = palette.bg;
        const describe = (renderer, what) => {
          canvas.dataset.renderer = renderer;
          caption.textContent = `${bear.name}: ${what}; outfit ${preview.choice.outfit}, behavior ${preview.choice.behavior}, style ${preview.choice.style} are not rendered. Not installed.`;
          canvas.setAttribute('aria-label', caption.textContent);
        };
        // The flat bear stands in until the 3D one is drawn, and stays if it cannot be.
        draw(canvas.getContext('2d'), { ...poseOf({ pose: { blink: 0, life: 0, breathe: 0 } }, .5, .5),
          appearance: { ...bear, colors: palette, legacy: false } });
        describe('compact', 'flat color preview while 3D loads');
        looks.push({ id: bear.id, scheme: { colors: palette } });
        painted.push((picture, solid) => {
          if (!solid) return describe('compact', '3D is unavailable, flat color preview only');
          const g = canvas.getContext('2d');
          g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, 240, 240); g.drawImage(picture, 0, 0);
          describe('3d', '3D preview of the bear and its colors');
        });
        const select = document.createElement('button'); select.type = 'button';
        select.textContent = `Select ${bear.name} authoring choice`;
        select.addEventListener('click', e => choose(e, 'select', preview.candidate));
        card.append(canvas, caption, select); cards.append(card);
      }
      // Its own WebGL context, never the active face's stage or anybody's saved choice.
      stills(looks, 240, (id, picture, solid, i) => painted[i](picture, solid), () => current === drawn);
      status.textContent = 'Private options. Nothing changes until you select an exact choice.';
      enable();
    },
    clear() { epoch++; drawn++; busy = false; state = undefined; cards.replaceChildren(); status.textContent = ''; enable(); },
  };
}
