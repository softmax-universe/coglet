// Runs on the browser's audio thread. Turns the microphone's sound into what Cogora
// takes, 16-bit mono at 16 kHz, and posts it in pieces of a tenth of a second.
const RATE = 16_000, PIECE = RATE / 10;

registerProcessor("mic", class extends AudioWorkletProcessor {
  #piece = new Int16Array(PIECE); #filled = 0;
  #sum = 0; #count = 0; #due = 0; // The mean of the samples that become the next one.
  #over = false;

  constructor() {
    super();
    this.port.onmessage = () => { // The rest is wanted, and no more.
      this.#over = true;
      this.#post();
      this.port.postMessage(null);
    };
  }

  #post() {
    const piece = this.#piece.slice(0, this.#filled);
    this.#filled = 0;
    this.port.postMessage(piece, [piece.buffer]);
  }

  process([[samples]]) {
    if (this.#over) return false;
    for (const sample of samples ?? []) {
      this.#sum += sample;
      this.#count++;
      this.#due += RATE;
      if (this.#due < sampleRate) continue;
      this.#due -= sampleRate;
      this.#piece[this.#filled++] = Math.max(-1, Math.min(1, this.#sum / this.#count)) * 32767;
      this.#sum = this.#count = 0;
      if (this.#filled === PIECE) this.#post();
    }
    return true;
  }
});
