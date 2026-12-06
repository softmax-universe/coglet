// phrases: run pinned shortcut | run pinned template
import { act, done } from '../_toolbox.mjs';
export default function runPinnedShortcut(obs, mem, params) {
  return mem.sent ? done() : act('macos.script', params, { sent: true });
}
