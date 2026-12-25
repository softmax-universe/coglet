// SVG text has no width limit of its own, so card text is cut to its card here, once per scene build.
const WIDE_CHAR = /[\p{Extended_Pictographic}\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\u3000-\u303f\uff00-\uff60]/u;
const emOf = (ch, mono) => {
  if (WIDE_CHAR.test(ch)) return 1;
  if (mono) return 0.61;
  if (/[iIjl.,:;'!|]/.test(ch)) return 0.3;
  if (/[ frt()[\]-]/.test(ch)) return 0.42;
  if (/[mwMW@%…—]/.test(ch)) return 0.92;
  return /[A-Z]/.test(ch) ? 0.72 : 0.6;
};

/** How wide a text element draws, whole or only its first (`tail`: last) `count` characters. Estimated where the browser cannot measure. */
function textRuler(el, chars) {
  const size = Number(el.getAttribute('font-size')), mono = el.classList.contains('mono');
  const measured = el.getComputedTextLength?.();
  if (measured > 0) {
    const units = chars.join('').length;
    return {
      full: measured, ellipsis: size * (mono ? 0.61 : 1),
      part: (count, tail) => {
        const length = chars.slice(tail ? chars.length - count : 0, tail ? chars.length : count).join('').length;
        return el.getSubStringLength(tail ? units - length : 0, length);
      },
    };
  }
  const sum = [0];
  for (const ch of chars) sum.push(sum[sum.length - 1] + emOf(ch, mono) * size);
  const full = sum[chars.length];
  return { full, ellipsis: emOf('…', mono) * size, part: (count, tail) => (tail ? full - sum[chars.length - count] : sum[count]) };
}

/** The longest cut of a text that fits `max`, or null if the whole text does. */
function cutText({ chars, ruler, max, tail }) {
  if (ruler.full <= max + 0.5) return null;
  let lo = 0, hi = chars.length - 1;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (ruler.part(mid, tail) + ruler.ellipsis <= max) lo = mid;
    else hi = mid - 1;
  }
  return tail ? `…${chars.slice(chars.length - lo).join('').trimStart()}` : `${chars.slice(0, lo).join('').trimEnd()}…`;
}

/**
 * Cut every card text that is too long and keep the whole of it in a tooltip on its card's frame
 * (the texts themselves take no pointer). A title and an address `beside` it share one line.
 */
export function fitCardTexts(items) {
  for (const item of items) {
    item.chars = Array.from(item.el.textContent);
    item.ruler = textRuler(item.el, item.chars);
  }
  for (const item of items) {
    if (!item.beside) continue;
    const room = item.max - 12, address = item.beside;
    const addressW = Math.min(address.ruler.full, Math.max(room * 0.4, room - item.ruler.full));
    item.max = room - addressW;
    address.max = room - Math.min(item.ruler.full, item.max);
  }
  // Measure everything before the first write, so that the browser lays out only once.
  const cuts = items.map(cutText);
  const hidden = new Map();
  items.forEach((item, i) => {
    if (cuts[i] === null) return;
    item.el.textContent = cuts[i];
    if (!hidden.has(item.frame)) hidden.set(item.frame, new Set());
    hidden.get(item.frame).add(item.full);
  });
  for (const [frame, texts] of hidden) {
    const title = document.createElementNS('http://www.w3.org/2000/svg', 'title');
    title.textContent = [...texts].join('\n');
    frame.append(title);
  }
}
