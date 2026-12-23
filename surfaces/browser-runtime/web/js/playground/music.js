// The record player: three short tunes on a synthetic music box, over and over.
// Notes are [step of the scale in half tones from middle C, beats]. `null` is a rest.
const TUNES = {
  // Brahms, Wiegenlied, 1868.
  lullaby: { beat: 0.62, notes: [[4, .5], [4, .5], [7, 2], [4, .5], [4, .5], [7, 2], [4, .5], [7, .5], [12, 1], [11, 1], [9, 1], [9, 1], [7, 1], [2, .5], [4, .5], [5, 1], [2, 1], [2, .5], [4, .5], [5, 2], [2, .5], [5, .5], [11, .5], [9, .5], [7, 1], [11, 1], [12, 2], [null, 1]], bass: [0, 0, 7, 7, 0, 5, 7, 0] },
  waltz: { beat: 0.36, notes: [[7, 2], [9, 1], [7, 2], [4, 1], [5, 2], [7, 1], [4, 3], [2, 2], [4, 1], [5, 2], [9, 1], [7, 2], [5, 1], [4, 3], [7, 2], [12, 1], [11, 2], [9, 1], [7, 2], [4, 1], [5, 3], [2, 1], [5, 1], [11, 1], [9, 1], [7, 1], [2, 1], [0, 3], [null, 3]], bass: [0, 0, 5, 0, 7, 5, 0, 7, 0, 9, 0, 5, 7, 7, 0, 0] },
  parade: { beat: 0.3, notes: [[0, 1], [4, 1], [7, 1], [4, 1], [9, 1], [7, 1], [4, 2], [5, 1], [9, 1], [12, 1], [9, 1], [7, 2], [4, 2], [2, 1], [5, 1], [9, 1], [5, 1], [4, 1], [7, 1], [12, 2], [11, 1], [9, 1], [7, 1], [2, 1], [0, 2], [null, 2]], bass: [0, 7, 0, 7, 5, 0, 7, 0, 5, 7, 0, 7, 0] },
};
export const tunes = Object.keys(TUNES);

let audio, stop;
/** Plays `name`, or nothing if there is no tune of that name. A browser lets a page make
 *  sound only once somebody has clicked in it, so `false` says that it has to wait. */
export function play(name) {
  stop?.();
  stop = undefined;
  if (!Object.hasOwn(TUNES, name)) return true;
  audio ??= new AudioContext();
  const { beat, notes, bass } = TUNES[name], out = audio.createGain();
  out.gain.value = 0.16;
  out.connect(audio.destination);
  const pluck = (half, at, long, loud) => {
    for (const [times, share] of [[1, 1], [3, 0.22], [6.2, 0.06]]) {
      const tone = audio.createOscillator(), gain = audio.createGain();
      tone.frequency.value = 523.25 * 2 ** (half / 12) * times;
      gain.gain.setValueAtTime(0, at);
      gain.gain.linearRampToValueAtTime(loud * share, at + 0.008);
      gain.gain.exponentialRampToValueAtTime(0.0001, at + long);
      tone.connect(gain).connect(out);
      tone.start(at); tone.stop(at + long);
    }
  };
  let timer;
  const round = (from) => {
    let at = from;
    for (const [half, beats] of notes) {
      if (half !== null) pluck(half, at, Math.max(0.9, beats * beat * 1.6), 0.8);
      at += beats * beat;
    }
    const step = (at - from) / bass.length;
    bass.forEach((half, i) => pluck(half - 24, from + i * step, 1.6, 0.6));
    timer = setTimeout(() => round(at), (at - audio.currentTime - 0.3) * 1000);
  };
  const start = () => round(audio.currentTime + 0.1);
  let ended = false;
  audio.resume().then(() => { if (!ended) start(); });
  stop = () => { ended = true; clearTimeout(timer); out.gain.setTargetAtTime(0, audio.currentTime, 0.08); setTimeout(() => out.disconnect(), 600); };
  return audio.state === "running" || navigator.userActivation?.hasBeenActive !== false;
}
