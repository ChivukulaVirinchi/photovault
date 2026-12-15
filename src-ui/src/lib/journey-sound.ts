/**
 * The sound of a journey, made as it plays (no recordings): the hush of
 * space before the fall, air that roars as the camera comes down and
 * rushes with its speed (leaning left and right with the turns), a thin
 * whistle over high ground, a low drone on flights, crickets when a
 * moment was at night, and for each photo a soft shutter and one note,
 * the notes of the whole journey making a slow tune. Quiet by design; the
 * photos are the point.
 */

export interface SoundState {
  /** The land going by, in screen heights a second: how fast it feels. */
  flow: number;
  /** Coming down through the air, zoom levels a second (the opening). */
  fall: number;
  /** 1 out in space .. 0 near the land. */
  space: number;
  /** In cloud, 0..1. */
  cloud: number;
  /** Height of the land, metres, when known. */
  height: number | null;
  /** 0 day .. 1 night. */
  night: number;
  /** On a flight. */
  flying: boolean;
  /** A photo is up. */
  holding: boolean;
  /** Leaning into a turn: -1 left .. 1 right. */
  lean: number;
}

function noiseBuffer(ctx: AudioContext, seconds: number, brown: boolean): AudioBuffer {
  const len = Math.floor(ctx.sampleRate * seconds);
  const buf = ctx.createBuffer(1, len, ctx.sampleRate);
  const d = buf.getChannelData(0);
  let last = 0;
  for (let i = 0; i < len; i++) {
    const w = Math.random() * 2 - 1;
    if (brown) {
      last = (last + 0.02 * w) / 1.02;
      d[i] = last * 3.5;
    } else {
      d[i] = w;
    }
  }
  return buf;
}

/** The ring of a large quiet room: noise dying away, a little different
 *  in each ear. */
function roomBuffer(ctx: AudioContext, seconds: number): AudioBuffer {
  const len = Math.floor(ctx.sampleRate * seconds);
  const buf = ctx.createBuffer(2, len, ctx.sampleRate);
  for (let ch = 0; ch < 2; ch++) {
    const d = buf.getChannelData(ch);
    let low = 0;
    for (let i = 0; i < len; i++) {
      const t = i / len;
      // Duller as it dies, like air.
      low += ((Math.random() * 2 - 1) - low) * (0.5 - 0.38 * t);
      d[i] = low * Math.pow(1 - t, 2.6);
    }
  }
  return buf;
}

/** The notes the photos play, in turn: a five-note scale (nothing in it
 *  can clash), wandering up and settling back. Hz. */
const SCALE = [293.66, 329.63, 369.99, 440.0, 493.88, 587.33, 659.25, 739.99, 880.0];
const TUNE = [0, 2, 4, 3, 5, 4, 2, 3, 6, 5, 3, 4, 7, 5, 4, 2, 3, 5, 6, 4, 8, 6, 5, 3, 4, 2, 1, 3];
const VOLUME = 0.8;

export class JourneySound {
  private ctx: AudioContext | null = null;
  private master: GainNode | null = null;
  private room: GainNode | null = null;
  private windGain!: GainNode;
  private windBand!: BiquadFilterNode;
  private windPan!: StereoPannerNode;
  private rushGain!: GainNode;
  private rushBand!: BiquadFilterNode;
  private whistleGain!: GainNode;
  private whistleBand!: BiquadFilterNode;
  private engineGain!: GainNode;
  private cricketGain!: GainNode;
  private spaceGain!: GainNode;
  private white: AudioBuffer | null = null;
  private sources: AudioScheduledSourceNode[] = [];
  private gust = 1;
  private nextGust = 0;

  /** Start (or resume) the sound. Call from a click: browsers only allow
   *  sound to begin from something the user did. */
  start() {
    if (!this.ctx) this.build();
    const ctx = this.ctx!;
    void ctx.resume();
    this.master!.gain.cancelScheduledValues(ctx.currentTime);
    this.master!.gain.setTargetAtTime(VOLUME, ctx.currentTime, 0.5);
  }

  /** Fade out and rest. */
  pause() {
    if (!this.ctx || !this.master) return;
    const ctx = this.ctx;
    this.master.gain.cancelScheduledValues(ctx.currentTime);
    this.master.gain.setTargetAtTime(0, ctx.currentTime, 0.25);
    window.setTimeout(() => { if (this.master && this.master.gain.value < 0.01) void ctx.suspend(); }, 1500);
  }

  close() {
    for (const s of this.sources) { try { s.stop(); } catch {} }
    this.sources = [];
    void this.ctx?.close();
    this.ctx = null;
    this.master = null;
    this.room = null;
  }

  private build() {
    const ctx = new AudioContext();
    this.ctx = ctx;
    const master = ctx.createGain();
    master.gain.value = 0;
    // A gentle limiter so nothing ever spikes.
    const comp = ctx.createDynamicsCompressor();
    comp.threshold.value = -18;
    comp.ratio.value = 4;
    master.connect(comp).connect(ctx.destination);
    this.master = master;

    // A room for the notes to ring in.
    const room = ctx.createGain();
    room.gain.value = 0.55;
    const verb = ctx.createConvolver();
    verb.buffer = roomBuffer(ctx, 3.2);
    room.connect(verb).connect(master);
    this.room = room;

    const brown = noiseBuffer(ctx, 6, true);
    this.white = noiseBuffer(ctx, 2, false);
    const loop = (buf: AudioBuffer, from = 0) => {
      const s = ctx.createBufferSource();
      s.buffer = buf;
      s.loop = true;
      s.start(0, from);
      this.sources.push(s);
      return s;
    };

    // Wind: the body of it, brown noise through a moving band, leaning
    // to one ear or the other in a turn.
    this.windBand = ctx.createBiquadFilter();
    this.windBand.type = "bandpass";
    this.windBand.frequency.value = 400;
    this.windBand.Q.value = 0.7;
    this.windGain = ctx.createGain();
    this.windGain.gain.value = 0;
    this.windPan = ctx.createStereoPanner();
    loop(brown).connect(this.windBand).connect(this.windGain).connect(this.windPan).connect(master);

    // And the rush of it past the ears at speed: brighter, thinner.
    this.rushBand = ctx.createBiquadFilter();
    this.rushBand.type = "bandpass";
    this.rushBand.frequency.value = 2400;
    this.rushBand.Q.value = 0.5;
    this.rushGain = ctx.createGain();
    this.rushGain.gain.value = 0;
    loop(this.white, 0.7).connect(this.rushBand).connect(this.rushGain).connect(this.windPan);

    // High places: a thin whistle over the ridges.
    this.whistleBand = ctx.createBiquadFilter();
    this.whistleBand.type = "bandpass";
    this.whistleBand.frequency.value = 1500;
    this.whistleBand.Q.value = 14;
    this.whistleGain = ctx.createGain();
    this.whistleGain.gain.value = 0;
    loop(this.white).connect(this.whistleBand).connect(this.whistleGain).connect(master);

    // In the air: a low, even drone.
    const engineLow = ctx.createBiquadFilter();
    engineLow.type = "lowpass";
    engineLow.frequency.value = 180;
    this.engineGain = ctx.createGain();
    this.engineGain.gain.value = 0;
    loop(brown, 2.3).connect(engineLow).connect(this.engineGain).connect(master);
    const hum = ctx.createOscillator();
    hum.type = "sawtooth";
    hum.frequency.value = 74;
    const humLow = ctx.createBiquadFilter();
    humLow.type = "lowpass";
    humLow.frequency.value = 240;
    const humGain = ctx.createGain();
    humGain.gain.value = 0.12;
    hum.connect(humLow).connect(humGain).connect(this.engineGain);
    hum.start();
    this.sources.push(hum);

    // Space: almost nothing. Two low tones a fifth apart, slowly beating.
    this.spaceGain = ctx.createGain();
    this.spaceGain.gain.value = 0;
    this.spaceGain.connect(master);
    this.spaceGain.connect(room);
    for (const [hz, level] of [[73.42, 0.5], [110.0, 0.3], [110.6, 0.22], [220.4, 0.06]] as const) {
      const o = ctx.createOscillator();
      o.type = "sine";
      o.frequency.value = hz;
      const g = ctx.createGain();
      g.gain.value = level;
      o.connect(g).connect(this.spaceGain);
      o.start();
      this.sources.push(o);
    }

    // Night: crickets, a high tone pulsed in short bursts.
    const chirp = ctx.createOscillator();
    chirp.frequency.value = 4300;
    // Square waves swinging the gain between 0 and 1: chirps, in bursts.
    const am = ctx.createGain();
    am.gain.value = 0.5;
    const fast = ctx.createOscillator();
    fast.type = "square";
    fast.frequency.value = 28;
    const fastDepth = ctx.createGain();
    fastDepth.gain.value = 0.5;
    const slow = ctx.createOscillator();
    slow.type = "square";
    slow.frequency.value = 1.3;
    const slowDepth = ctx.createGain();
    slowDepth.gain.value = 0.5;
    const gate = ctx.createGain();
    gate.gain.value = 0.5;
    fast.connect(fastDepth).connect(am.gain);
    slow.connect(slowDepth).connect(gate.gain);
    this.cricketGain = ctx.createGain();
    this.cricketGain.gain.value = 0;
    chirp.connect(am).connect(gate).connect(this.cricketGain).connect(master);
    for (const o of [chirp, fast, slow]) { o.start(); this.sources.push(o); }
  }

  /** Follow the film: call often; changes glide. */
  update(st: SoundState) {
    const ctx = this.ctx;
    if (!ctx || ctx.state !== "running") return;
    const now = ctx.currentTime;
    if (now > this.nextGust) {
      this.gust = 0.7 + Math.random() * 0.6;
      this.nextGust = now + 1.2 + Math.random() * 2.2;
    }
    // How fast it feels: the land going by, or the fall.
    const pace = Math.min(1, st.flow / 0.42);
    const dive = Math.min(1, Math.max(0, st.fall) / 2.4) * (1 - 0.75 * st.space);
    const rush = Math.max(pace, dive);
    const high = st.height != null ? Math.max(0, Math.min(1, (st.height - 1500) / 3000)) : 0;
    const air = st.flying ? 1 : 0;
    const thin = 1 - 0.9 * st.space; // no air up there
    const body = (st.holding ? 0.05 + 0.07 * high : 0.06 + 0.3 * rush + 0.22 * dive) * this.gust * (1 - 0.6 * air) * thin;
    this.windGain.gain.setTargetAtTime(body, now, 0.35);
    // Muffled inside cloud; higher and harder the faster it goes.
    this.windBand.frequency.setTargetAtTime((240 + 950 * rush + 300 * high * this.gust) * (1 - 0.45 * st.cloud), now, 0.4);
    this.rushGain.gain.setTargetAtTime(st.holding ? 0 : 0.05 * rush * rush * this.gust * thin * (1 - 0.6 * st.cloud), now, 0.3);
    this.rushBand.frequency.setTargetAtTime(1700 + 2200 * rush, now, 0.5);
    this.windPan.pan.setTargetAtTime(Math.max(-0.6, Math.min(0.6, st.lean * 0.6)), now, 0.25);
    this.whistleGain.gain.setTargetAtTime(0.03 * high * this.gust * (st.holding ? 0.6 : 1) * thin, now, 0.8);
    this.whistleBand.frequency.setTargetAtTime(1200 + 700 * this.gust, now, 1.2);
    this.engineGain.gain.setTargetAtTime(0.3 * air, now, 0.9);
    this.spaceGain.gain.setTargetAtTime(0.085 * st.space, now, 0.7);
    const crickets = st.holding && !st.flying ? Math.max(0, st.night - 0.5) * 2 : 0;
    this.cricketGain.gain.setTargetAtTime(0.02 * crickets, now, 0.8);
  }

  private note(hz: number, at: number, level: number, long = 2.6) {
    const ctx = this.ctx;
    if (!ctx || !this.master || !this.room) return;
    const out = ctx.createGain();
    out.gain.setValueAtTime(0.0001, at);
    out.gain.exponentialRampToValueAtTime(level, at + 0.012);
    out.gain.exponentialRampToValueAtTime(0.0001, at + long);
    out.connect(this.master);
    out.connect(this.room);
    // A struck bar: the note, and two quieter ones above it that die sooner.
    for (const [mult, part, life] of [[1, 1, 1], [2.0, 0.22, 0.5], [3.01, 0.07, 0.25]] as const) {
      const o = ctx.createOscillator();
      o.type = "sine";
      o.frequency.value = hz * mult;
      const g = ctx.createGain();
      g.gain.setValueAtTime(part, at);
      g.gain.exponentialRampToValueAtTime(0.0001, at + long * life);
      o.connect(g).connect(out);
      o.start(at);
      o.stop(at + long + 0.05);
    }
  }

  /** A photo lands: a soft shutter, and the journey's next note. */
  moment(k: number) {
    const ctx = this.ctx;
    if (!ctx || !this.white || !this.master || ctx.state !== "running") return;
    const at = ctx.currentTime + 0.02;
    for (const [dt, level] of [[0, 0.06], [0.055, 0.04]] as const) {
      const s = ctx.createBufferSource();
      s.buffer = this.white;
      const hp = ctx.createBiquadFilter();
      hp.type = "bandpass";
      hp.frequency.value = 3200;
      hp.Q.value = 0.9;
      const g = ctx.createGain();
      g.gain.setValueAtTime(0, at + dt);
      g.gain.linearRampToValueAtTime(level, at + dt + 0.004);
      g.gain.exponentialRampToValueAtTime(0.0001, at + dt + 0.05);
      s.connect(hp).connect(g).connect(this.master);
      s.start(at + dt, Math.random());
      s.stop(at + dt + 0.08);
    }
    const hz = SCALE[TUNE[k % TUNE.length]];
    this.note(hz, at + 0.16, 0.085);
    // Now and then the note below it too, a soft pair.
    if (k % 4 === 3) this.note(hz / 1.5, at + 0.16, 0.04);
  }

  /** The end: the tune comes home. */
  ending() {
    const ctx = this.ctx;
    if (!ctx || ctx.state !== "running") return;
    const at = ctx.currentTime + 0.1;
    [146.83, 220.0, 293.66, 369.99, 440.0].forEach((hz, k) => this.note(hz, at + k * 0.22, 0.07 - k * 0.006, 4.2));
  }

  /** The beginning: two low notes as the way down begins. */
  opening() {
    const ctx = this.ctx;
    if (!ctx || ctx.state !== "running") return;
    const at = ctx.currentTime + 0.25;
    this.note(146.83, at, 0.06, 5);
    this.note(220.0, at + 0.5, 0.035, 4.5);
  }
}
