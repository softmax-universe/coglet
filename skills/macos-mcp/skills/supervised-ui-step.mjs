// phrases: supervised ui step | supervised macos step
import { act, done } from '../_toolbox.mjs';
export default function supervisedUiStep(obs, mem, params) {
  return mem.sent ? done() : act('macos.step', params, { sent: true });
}
