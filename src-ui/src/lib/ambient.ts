// Soft music for a memory played as a story, made on the spot with Web
// Audio: slow warm chords that breathe in and out, never a tune that gets in
// the way. No audio files, nothing to download or license, and it fades
// rather than stops. The user's choice to have it on or off is remembered.

const KEY = "smriti.story-sound";

/** Whether stories play with sound (on unless the user turned it off). */
export function soundOn(): boolean {
  try {
    return localStorage.getItem(KEY) !== "off";
  } catch {
    return true;
  }
}

export function setSoundOn(on: boolean): void {
  try {
    localStorage.setItem(KEY, on ? "on" : "off");
  } catch {
    // Not remembered; it still applies now.
  }
}

// Frequencies (Hz) of a gentle progression in D: Dmaj9, Bm7, Gmaj7, A6sus.
const CHORDS: number[][] = [
  [146.83, 220.0, 277.18, 329.63, 440.0],
  [123.47, 185.0, 220.0, 293.66, 369.99],
  [98.0, 196.0, 246.94, 293.66, 369.99],
  [110.0, 164.81, 246.94, 293.66, 329.63],
];
const CHORD_S = 7.5;
const LEVEL = 0.05;

export class Ambient {
  private ctx: AudioContext | null = null;
  private master: GainNode | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private step = 0;

  /** Start (or fade back in). Safe to call when audio isn't available. */
  start(): void {
    try {
      if (!this.ctx) {
        const Ctx = window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
        if (!Ctx) return;
        this.ctx = new Ctx();
        this.master = this.ctx.createGain();
        this.master.gain.value = 0;
        // A soft, wide room: low-passed, with a long feedback echo.
        const tone = this.ctx.createBiquadFilter();
        tone.type = "lowpass";
        tone.frequency.value = 1400;
        const echo = this.ctx.createDelay(2);
        echo.delayTime.value = 0.45;
        const feedback = this.ctx.createGain();
        feedback.gain.value = 0.35;
        this.master.connect(tone);
        tone.connect(this.ctx.destination);
        tone.connect(echo);
        echo.connect(feedback);
        feedback.connect(echo);
        echo.connect(this.ctx.destination);
        this.chord();
      }
      void this.ctx.resume();
      const now = this.ctx.currentTime;
      this.master!.gain.cancelScheduledValues(now);
      this.master!.gain.setValueAtTime(this.master!.gain.value, now);
      this.master!.gain.linearRampToValueAtTime(LEVEL, now + 2.5);
    } catch {
      // No sound; the story plays on.
    }
  }

  /** Fade out, keeping the place in the music. */
  pause(): void {
    if (!this.ctx || !this.master) return;
    const now = this.ctx.currentTime;
    this.master.gain.cancelScheduledValues(now);
    this.master.gain.setValueAtTime(this.master.gain.value, now);
    this.master.gain.linearRampToValueAtTime(0, now + 1.2);
  }

  /** Fade out and let go of the audio device. */
  stop(): void {
    clearTimeout(this.timer);
    const ctx = this.ctx;
    this.pause();
    this.ctx = null;
    this.master = null;
    if (ctx) setTimeout(() => void ctx.close().catch(() => {}), 1500);
  }

  private chord(): void {
    if (!this.ctx || !this.master) return;
    const ctx = this.ctx;
    const notes = CHORDS[this.step % CHORDS.length];
    this.step += 1;
    const start = ctx.currentTime;
    const end = start + CHORD_S + 3;
    notes.forEach((f, i) => {
      // Two slightly detuned voices per note make it shimmer, not beep.
      for (const detune of [-5, 5]) {
        const osc = ctx.createOscillator();
        osc.type = i === 0 ? "sine" : "triangle";
        osc.frequency.value = f;
        osc.detune.value = detune;
        const env = ctx.createGain();
        const peak = (i === 0 ? 0.5 : 0.22) / notes.length;
        env.gain.setValueAtTime(0, start);
        env.gain.linearRampToValueAtTime(peak, start + 2.8);
        env.gain.setValueAtTime(peak, start + CHORD_S - 0.5);
        env.gain.linearRampToValueAtTime(0, end);
        osc.connect(env);
        env.connect(this.master!);
        osc.start(start);
        osc.stop(end + 0.1);
      }
    });
    this.timer = setTimeout(() => this.chord(), CHORD_S * 1000);
  }
}
