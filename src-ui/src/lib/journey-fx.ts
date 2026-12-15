/**
 * The air of a journey, drawn by the map itself as its last layer: wind
 * streaking past the camera, cloud to climb and fall through, the light of
 * the hour over the land (night, the gold of a low sun), a soft dark edge
 * and a little grain, and the traveller's own light on the road.
 *
 * It is one layer in the map's own drawing (no pictures laid over the
 * page, which a browser blends slowly): a few triangles and two passes
 * over the screen, so the film stays smooth.
 *
 * Nothing here knows about journeys; the view tells it each frame how the
 * camera is moving (`Air`) and it draws what that would look like.
 */
import type { CustomLayerInterface, CustomRenderMethodInput, Map as MapInstance } from "maplibre-gl";

/** A layer of cloud at a height. */
export interface Deck {
  /** Its height above the land, km. */
  height: number;
  /** How much of the sky it fills, 0..1. */
  cover: number;
}

export interface Air {
  /** Camera tilt from straight down, lean, and heading: degrees. */
  pitch: number;
  roll: number;
  bearing: number;
  /** Where the centre of the view sits on screen, -1..1 each way (the
   *  map's padding moves it). */
  cx: number;
  cy: number;
  /** The camera's height above the land, km. */
  height: number;
  /** Ground speed, km a second. */
  speed: number;
  /** The land going by, in screen heights a second: toward the camera. */
  flow: number;
  /** And across it, to the left (the camera going to its right). */
  side: number;
  /** Coming down (or, negative, climbing): zoom levels a second. */
  fall: number;
  /** Turning, degrees a second. */
  yaw: number;
  /** How much the wind shows, 0..1. */
  wind: number;
  /** 0 day .. 1 night; 0..1 low warm sun; which side of noon. */
  night: number;
  golden: number;
  morning: boolean;
  /** Up to two cloud layers. */
  decks: Deck[];
  /** Dark edge 0..1, grain 0..1. */
  vignette: number;
  grain: number;
  /** The traveller's light at the centre of the view, 0..1. */
  glow: number;
  /** How much of what the map left undrawn is filled with haze, 0..1:
   *  all of it from where the film flies, none from space. */
  sky: number;
}

const STILL_AIR: Air = {
  pitch: 0, roll: 0, bearing: 0, cx: 0, cy: 0, height: 10, speed: 0, flow: 0, side: 0, fall: 0, yaw: 0, wind: 0,
  night: 0, golden: 0, morning: true, decks: [], vignette: 0.5, grain: 0, glow: 0, sky: 0,
};

const STREAKS = 240;
const NEAR = 0.07;
const FAR = 1.25;
/** Half the camera's view angle (the map's default lens), as a tangent. */
const TAN_HALF = Math.tan((36.87 / 2) * (Math.PI / 180));

const SCREEN_VS = `#version 300 es
in vec2 aPos;
out vec2 vP;
void main() { vP = aPos; gl_Position = vec4(aPos, 0.0, 1.0); }`;

// The light: multiplies what is already drawn (a gain per colour, which
// may be above 1), so night, gold, the dark edge and the grain cost one
// pass and no extra surface.
const GRADE_FS = `#version 300 es
precision highp float;
in vec2 vP;
uniform vec3 uGain;
uniform vec3 uWarm;
uniform vec2 uSun;
uniform float uVignette;
uniform float uGrain;
uniform float uSeed;
out vec4 o;
float hash(vec2 p) {
  vec3 q = fract(vec3(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}
void main() {
  // Warm toward the side the sun is low on, and toward the horizon.
  float toSun = clamp(0.5 + 0.5 * dot(vP, uSun), 0.0, 1.0);
  vec3 g = uGain * mix(vec3(1.0), uWarm, toSun * toSun);
  float r = length(vP * vec2(0.92, 1.0));
  g *= 1.0 - uVignette * smoothstep(0.5, 1.45, r);
  g *= 1.0 + (hash(gl_FragCoord.xy + uSeed) - 0.5) * uGrain;
  float over = max(max(g.r, max(g.g, g.b)) - 1.0, 0.0);
  o = vec4(max(g - over, 0.0), over);
}`;

// Cloud: flat layers at a height, seen from the camera in true
// perspective, so they slide under it faster than the land, loom as it
// comes down to them and close round it as it passes through.
const CLOUD_FS = `#version 300 es
precision highp float;
in vec2 vP;
uniform sampler2D uNoise;
uniform vec4 uCam;   // sin pitch, cos pitch, tan(half view) * aspect, tan(half view)
uniform vec4 uRot;   // cos roll, sin roll, cos bearing, sin bearing
uniform vec2 uCenter;
uniform vec4 uDeckA; // depth below the camera (in camera heights), cover, texture scale, how much shows
uniform vec2 uOffA;
uniform vec4 uDeckB;
uniform vec2 uOffB;
uniform vec3 uColor;
uniform vec3 uShade;
uniform float uHaze;
out vec4 o;
vec2 deck(vec3 dir, vec4 d, vec2 off) {
  if (d.y <= 0.002 || d.x <= 0.0) return vec2(0.0);
  float down = -dir.z;
  if (down < 0.015) return vec2(0.0);
  float far = d.x / down;
  vec2 w = dir.xy * far;
  w = vec2(w.x * uRot.z + w.y * uRot.w, -w.x * uRot.w + w.y * uRot.z);
  vec2 uv = w * d.z + off;
  // Two sizes of billow, the finer turned so the pattern never lines up,
  // and a far larger one deciding where there is cloud at all.
  vec2 fine = vec2(uv.x * 0.8 - uv.y * 0.6, uv.x * 0.6 + uv.y * 0.8) * 2.63 + 0.37;
  float n = texture(uNoise, uv).r * 0.6 + texture(uNoise, fine).g * 0.4;
  float weather = texture(uNoise, uv * 0.137 + 0.21).g;
  float edge = mix(0.72, 0.4, d.y) + (0.5 - weather) * 0.7;
  float a = smoothstep(edge, edge + 0.42, n);
  // Thin where the camera is nearly in it, and far off toward the horizon.
  a *= d.w * smoothstep(0.0, 0.35, d.x) * exp(-far * 0.3) * smoothstep(0.015, 0.14, down);
  return vec2(a, n);
}
void main() {
  vec2 p = (vP - uCenter) * uCam.zw;
  p = vec2(p.x * uRot.x - p.y * uRot.y, p.x * uRot.y + p.y * uRot.x);
  vec3 dir = vec3(p.x, p.y * uCam.y + uCam.x, p.y * uCam.x - uCam.y);
  vec2 a = deck(dir, uDeckA, uOffA);
  vec2 b = deck(dir, uDeckB, uOffB);
  float alpha = 1.0 - (1.0 - a.x) * (1.0 - b.x);
  float body = max(a.x * a.y, b.x * b.y);
  vec3 col = mix(uColor, uShade, smoothstep(0.45, 0.85, body));
  alpha = 1.0 - (1.0 - alpha * 0.86) * (1.0 - uHaze);
  o = vec4(col * alpha, alpha);
}`;

const STREAK_VS = `#version 300 es
in vec2 aPos;
in vec3 aShade; // brightness, along (0 head .. 1 tail), across (-1 .. 1)
out vec3 vShade;
void main() { vShade = aShade; gl_Position = vec4(aPos, 0.0, 1.0); }`;

const STREAK_FS = `#version 300 es
precision mediump float;
in vec3 vShade;
uniform vec3 uColor;
out vec4 o;
void main() {
  float a = vShade.x * (1.0 - vShade.y) * (1.0 - vShade.z * vShade.z);
  o = vec4(uColor * a, a * 0.7);
}`;

const GLOW_VS = `#version 300 es
in vec2 aPos;
uniform vec4 uBox; // centre, half size
out vec2 vQ;
void main() { vQ = aPos; gl_Position = vec4(uBox.xy + aPos * uBox.zw, 0.0, 1.0); }`;

const GLOW_FS = `#version 300 es
precision mediump float;
in vec2 vQ;
uniform vec4 uColor;
out vec4 o;
void main() {
  float r = length(vQ);
  float a = (exp(-r * r * 5.0) * 0.6 + smoothstep(0.26, 0.14, r)) * uColor.a * smoothstep(1.0, 0.7, r);
  o = vec4(uColor.rgb * a, a);
}`;

// Looking far toward the horizon, the map's land stops short of its sky,
// and leaves a strip of nothing between them: haze goes there instead.
const FILL_FS = `#version 300 es
precision mediump float;
uniform vec4 uColor;
out vec4 o;
void main() { o = uColor; }`;

export function compile(gl: WebGL2RenderingContext, vs: string, fs: string, attribs: string[]): WebGLProgram | null {
  const make = (type: number, src: string) => {
    const sh = gl.createShader(type);
    if (!sh) return null;
    gl.shaderSource(sh, src);
    gl.compileShader(sh);
    if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
      console.warn("journey air: shader", gl.getShaderInfoLog(sh));
      gl.deleteShader(sh);
      return null;
    }
    return sh;
  };
  const v = make(gl.VERTEX_SHADER, vs);
  const f = make(gl.FRAGMENT_SHADER, fs);
  const prog = gl.createProgram();
  if (!v || !f || !prog) return null;
  gl.attachShader(prog, v);
  gl.attachShader(prog, f);
  // The same slots in every program, so they can share their triangles.
  attribs.forEach((name, slot) => gl.bindAttribLocation(prog, slot, name));
  gl.linkProgram(prog);
  gl.deleteShader(v);
  gl.deleteShader(f);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    console.warn("journey air: link", gl.getProgramInfoLog(prog));
    gl.deleteProgram(prog);
    return null;
  }
  return prog;
}

/** Soft cloud-like noise that repeats at its edges: two different fields
 *  in the red and green channels. */
function noisePixels(size: number): Uint8Array {
  let seed = 0x2f6e2b1;
  const rand = () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 4294967296;
  };
  const field = () => {
    const out = new Float32Array(size * size);
    let amp = 1;
    let total = 0;
    for (const cells of [4, 8, 16, 32, 64]) {
      const lattice = new Float32Array(cells * cells);
      for (let i = 0; i < lattice.length; i++) lattice[i] = rand();
      const step = size / cells;
      for (let y = 0; y < size; y++) {
        const gy = y / step;
        const y0 = Math.floor(gy);
        const fy = gy - y0;
        const sy = fy * fy * (3 - 2 * fy);
        for (let x = 0; x < size; x++) {
          const gx = x / step;
          const x0 = Math.floor(gx);
          const fx = gx - x0;
          const sx = fx * fx * (3 - 2 * fx);
          const a = lattice[(y0 % cells) * cells + (x0 % cells)];
          const b = lattice[(y0 % cells) * cells + ((x0 + 1) % cells)];
          const c = lattice[((y0 + 1) % cells) * cells + (x0 % cells)];
          const d = lattice[((y0 + 1) % cells) * cells + ((x0 + 1) % cells)];
          out[y * size + x] += amp * (a + (b - a) * sx + (c - a) * sy + (a - b - c + d) * sx * sy);
        }
      }
      total += amp;
      amp *= 0.55;
    }
    for (let i = 0; i < out.length; i++) out[i] /= total;
    return out;
  };
  const r = field();
  const g = field();
  const px = new Uint8Array(size * size * 4);
  for (let i = 0; i < size * size; i++) {
    px[i * 4] = Math.round(r[i] * 255);
    px[i * 4 + 1] = Math.round(g[i] * 255);
    px[i * 4 + 2] = 0;
    px[i * 4 + 3] = 255;
  }
  return px;
}

function mix3(a: readonly number[], b: readonly number[], f: number): [number, number, number] {
  return [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f];
}

interface Programs {
  grade: WebGLProgram;
  cloud: WebGLProgram;
  streak: WebGLProgram;
  glow: WebGLProgram;
  fill: WebGLProgram;
  screen: WebGLVertexArrayObject;
  quad: WebGLVertexArrayObject;
  streaks: WebGLVertexArrayObject;
  streakBuffer: WebGLBuffer;
  noise: WebGLTexture;
  u: Record<string, WebGLUniformLocation | null>;
  buffers: WebGLBuffer[];
}

export class JourneyFx implements CustomLayerInterface {
  readonly id = "journey-air";
  readonly type = "custom" as const;
  readonly renderingMode = "2d" as const;

  /** What the view last told it: set its fields directly. */
  air: Air = { ...STILL_AIR };

  private gl: WebGL2RenderingContext | null = null;
  private res: Programs | null = null;
  private broken = false;
  private last = 0;
  private clock = 0;
  // The wind: specks of air in the camera's own space (x right, y up, z ahead).
  private px = new Float32Array(STREAKS);
  private py = new Float32Array(STREAKS);
  private pz = new Float32Array(STREAKS);
  private age = new Float32Array(STREAKS);
  private bright = new Float32Array(STREAKS);
  private verts = new Float32Array(STREAKS * 4 * 5);
  private aspect = 1.6;
  // Where the camera is over the land, km east and north: clouds stay put.
  private east = 0;
  private north = 0;
  private rand = (() => {
    let s = 0x9e3779b9;
    return () => {
      s ^= s << 13; s >>>= 0;
      s ^= s >>> 17;
      s ^= s << 5; s >>>= 0;
      return s / 4294967296;
    };
  })();

  constructor() {
    for (let i = 0; i < STREAKS; i++) this.spawn(i, true);
  }

  onAdd(_map: MapInstance, gl: WebGL2RenderingContext) {
    this.gl = gl;
    this.res = null;
    this.broken = false;
  }

  onRemove() {
    const gl = this.gl;
    const r = this.res;
    if (gl && r) {
      for (const p of [r.grade, r.cloud, r.streak, r.glow, r.fill]) gl.deleteProgram(p);
      for (const v of [r.screen, r.quad, r.streaks]) gl.deleteVertexArray(v);
      for (const b of r.buffers) gl.deleteBuffer(b);
      gl.deleteTexture(r.noise);
    }
    this.res = null;
    this.gl = null;
  }

  private spawn(i: number, anywhere: boolean) {
    const r = this.rand;
    // Even over the screen, at any depth (nearer ones are fewer and faster).
    const z = anywhere ? NEAR + (FAR - NEAR) * r() : NEAR + (FAR - NEAR) * Math.sqrt(r());
    const u = (r() * 2 - 1) * 1.25;
    const v = (r() * 2 - 1) * 1.25;
    this.pz[i] = z;
    this.px[i] = u * z * TAN_HALF * this.aspect;
    this.py[i] = v * z * TAN_HALF;
    this.age[i] = anywhere ? 1 : 0;
    this.bright[i] = 0.35 + 0.65 * r();
  }

  private build(gl: WebGL2RenderingContext): Programs | null {
    const grade = compile(gl, SCREEN_VS, GRADE_FS, ["aPos"]);
    const cloud = compile(gl, SCREEN_VS, CLOUD_FS, ["aPos"]);
    const streak = compile(gl, STREAK_VS, STREAK_FS, ["aPos", "aShade"]);
    const glow = compile(gl, GLOW_VS, GLOW_FS, ["aPos"]);
    const fill = compile(gl, SCREEN_VS, FILL_FS, ["aPos"]);
    if (!grade || !cloud || !streak || !glow || !fill) return null;
    const buffers: WebGLBuffer[] = [];
    const vao = (prog: WebGLProgram, data: Float32Array, usage: number, attribs: [string, number, number][], stride: number) => {
      const v = gl.createVertexArray()!;
      const b = gl.createBuffer()!;
      buffers.push(b);
      gl.bindVertexArray(v);
      gl.bindBuffer(gl.ARRAY_BUFFER, b);
      gl.bufferData(gl.ARRAY_BUFFER, data, usage);
      for (const [name, size, offset] of attribs) {
        const loc = gl.getAttribLocation(prog, name);
        if (loc < 0) continue;
        gl.enableVertexAttribArray(loc);
        gl.vertexAttribPointer(loc, size, gl.FLOAT, false, stride * 4, offset * 4);
      }
      return [v, b] as const;
    };
    // One triangle that covers the screen.
    const [screen] = vao(grade, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW, [["aPos", 2, 0]], 2);
    const [quad] = vao(glow, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW, [["aPos", 2, 0]], 2);
    const [streaks, streakBuffer] = vao(streak, this.verts, gl.DYNAMIC_DRAW, [["aPos", 2, 0], ["aShade", 3, 2]], 5);
    const index = new Uint16Array(STREAKS * 6);
    for (let i = 0; i < STREAKS; i++) index.set([i * 4, i * 4 + 1, i * 4 + 2, i * 4 + 2, i * 4 + 1, i * 4 + 3], i * 6);
    const ib = gl.createBuffer()!;
    buffers.push(ib);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ib);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, index, gl.STATIC_DRAW);
    gl.bindVertexArray(null);

    const noise = gl.createTexture()!;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, noise);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, 256, 0, gl.RGBA, gl.UNSIGNED_BYTE, noisePixels(256));
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.REPEAT);

    const u: Record<string, WebGLUniformLocation | null> = {};
    const names: [string, WebGLProgram, string[]][] = [
      ["g", grade, ["uGain", "uWarm", "uSun", "uVignette", "uGrain", "uSeed"]],
      ["c", cloud, ["uNoise", "uCam", "uRot", "uCenter", "uDeckA", "uOffA", "uDeckB", "uOffB", "uColor", "uShade", "uHaze"]],
      ["s", streak, ["uColor"]],
      ["w", glow, ["uBox", "uColor"]],
      ["f", fill, ["uColor"]],
    ];
    for (const [prefix, prog, list] of names) for (const n of list) u[`${prefix}.${n}`] = gl.getUniformLocation(prog, n);
    return { grade, cloud, streak, glow, fill, screen, quad, streaks, streakBuffer, noise, u, buffers };
  }

  /** Move the specks of air by how the camera moved, and lay each out as
   *  a thin streak from where it is back to where it was. Returns how
   *  many are worth drawing. */
  private wind(dt: number, w: number, h: number): number {
    const a = this.air;
    const pitch = (a.pitch * Math.PI) / 180;
    // The camera's own speed, in its own space: the specks sit within
    // about half the distance to the land, so they pass quicker than it.
    const ahead = a.flow / 0.75;
    const dive = 1.39 * a.fall;
    const vx = (-a.yaw * Math.PI) / 180 * 0.45 - a.side / 0.75;
    const vy = -ahead * Math.cos(pitch);
    const vz = -(ahead * Math.sin(pitch) + dive);
    const pace = Math.hypot(vx, vy, vz);
    const show = a.wind * Math.min(1, pace / 0.22) * 0.6;
    const tx = TAN_HALF * this.aspect;
    const ty = TAN_HALF;
    const cos = Math.cos((a.roll * Math.PI) / 180);
    const sin = Math.sin((a.roll * Math.PI) / 180);
    // How long the shutter is open: longer streaks the faster it goes, to a point.
    const open = Math.min(0.06, 0.02 + 0.022 * pace);
    const verts = this.verts;
    const halfW = w / 2;
    const halfH = h / 2;
    let drawn = 0;
    for (let i = 0; i < STREAKS; i++) {
      let x = this.px[i] + vx * dt;
      let y = this.py[i] + vy * dt;
      let z = this.pz[i] + vz * dt;
      this.age[i] += dt;
      if (z < NEAR || z > FAR || Math.abs(x) > 1.3 * z * tx || Math.abs(y) > 1.3 * z * ty) {
        this.spawn(i, pace < 0.02);
        x = this.px[i];
        y = this.py[i];
        z = this.pz[i];
      }
      this.px[i] = x;
      this.py[i] = y;
      this.pz[i] = z;
      if (show < 0.01) continue;
      const zt = Math.max(NEAR * 0.6, z - vz * open);
      // On screen, in pixels from the centre (so the lean keeps its shape).
      let hx = (x / (z * tx)) * halfW;
      let hy = (y / (z * ty)) * halfH;
      let tx2 = ((x - vx * open) / (zt * tx)) * halfW;
      let ty2 = ((y - vy * open) / (zt * ty)) * halfH;
      let dx = hx - tx2;
      let dy = hy - ty2;
      let len = Math.hypot(dx, dy);
      const most = h * 0.13;
      if (len > most) {
        tx2 = hx - (dx / len) * most;
        ty2 = hy - (dy / len) * most;
        dx = hx - tx2;
        dy = hy - ty2;
        len = most;
      }
      if (len < 2) continue;
      const depth = Math.min(1, (z - NEAR) / 0.12) * Math.min(1, (FAR - z) / 0.3);
      // Out at the edges of the view, where speed is felt; the middle stays clear.
      const out = Math.min(1, Math.max(0, (Math.hypot(hx, hy) / halfH - 0.3) / 0.6));
      const alpha = show * this.bright[i] * Math.min(1, this.age[i] / 0.3) * depth * Math.min(1, (len - 2) / 16) * out;
      if (alpha < 0.012) continue;
      const half = Math.min(2.6, 0.7 + 0.16 / z) * (h / 900);
      const nx = (-dy / len) * half;
      const ny = (dx / len) * half;
      // Its four corners (head, then tail; each side), turned by the lean.
      for (let k = 0; k < 4; k++) {
        const along = k < 2 ? 0 : 1;
        const across = k % 2 ? -1 : 1;
        const sx = (along ? tx2 : hx) + across * nx;
        const sy = (along ? ty2 : hy) + across * ny;
        const o = drawn * 20 + k * 5;
        verts[o] = (sx * cos - sy * sin) / halfW + a.cx;
        verts[o + 1] = (sx * sin + sy * cos) / halfH + a.cy;
        verts[o + 2] = alpha;
        verts[o + 3] = along;
        verts[o + 4] = across;
      }
      drawn++;
    }
    return drawn;
  }

  render(g: WebGL2RenderingContext, _options: CustomRenderMethodInput) {
    if (this.broken) return;
    if (!this.res) {
      this.res = this.build(g);
      if (!this.res) { this.broken = true; return; }
    }
    const r = this.res;
    const a = this.air;
    const now = performance.now();
    let dt = this.last ? (now - this.last) / 1000 : 0;
    this.last = now;
    if (dt > 0.2) dt = 0; // it was resting: pick up where it was
    this.clock += dt;
    const w = g.drawingBufferWidth;
    const h = g.drawingBufferHeight;
    this.aspect = w / Math.max(1, h);

    const rad = Math.PI / 180;
    this.east += a.speed * dt * Math.sin(a.bearing * rad);
    this.north += a.speed * dt * Math.cos(a.bearing * rad);

    g.viewport(0, 0, w, h);
    g.disable(g.DEPTH_TEST);
    g.disable(g.STENCIL_TEST);
    g.disable(g.CULL_FACE);
    g.disable(g.SCISSOR_TEST);
    g.depthMask(false);
    g.colorMask(true, true, true, true);
    g.enable(g.BLEND);
    g.blendEquation(g.FUNC_ADD);

    const day = 1 - a.night;
    const gold = a.golden * day;

    // ---- haze, wherever the map drew nothing ----
    if (a.sky > 0.003) {
      g.useProgram(r.fill);
      g.blendFuncSeparate(g.ONE_MINUS_DST_ALPHA, g.ONE, g.ONE_MINUS_DST_ALPHA, g.ONE);
      g.uniform4f(r.u["f.uColor"], 0.83 * a.sky, 0.86 * a.sky, 0.9 * a.sky, a.sky);
      g.bindVertexArray(r.screen);
      g.drawArrays(g.TRIANGLES, 0, 3);
    }

    // ---- cloud ----
    const decks = a.decks.filter((d) => d.cover > 0.002).slice(0, 2);
    let haze = 0;
    const deckU: number[][] = [];
    for (const d of decks) {
      // How far below the camera, in camera heights; a haze as it passes through.
      const below = (a.height - d.height) / Math.max(1e-6, a.height);
      const through = Math.exp(-Math.abs(a.height - d.height) / (0.16 * d.height));
      haze = Math.max(haze, 0.6 * d.cover * through);
      const feature = d.height * 1.5; // km across a patch of cloud
      const scale = a.height / feature;
      // From far above, a layer of cloud is a fine regular speckle: it
      // comes into being as the camera nears it instead.
      const above = a.height / Math.max(1e-6, d.height);
      const far = Math.min(1, Math.max(0, (above - 3.5) / 5));
      const shows = 1 - far * far * (3 - 2 * far);
      deckU.push([below, d.cover, scale, shows, ((this.east / feature) % 1 + 1) % 1, ((this.north / feature) % 1 + 1) % 1]);
    }
    if (deckU.length > 0 && (haze > 0.004 || deckU.some((d) => d[0] > 0 && d[3] > 0.004))) {
      g.useProgram(r.cloud);
      g.blendFuncSeparate(g.ONE, g.ONE_MINUS_SRC_ALPHA, g.ONE, g.ONE_MINUS_SRC_ALPHA);
      g.activeTexture(g.TEXTURE0);
      g.bindTexture(g.TEXTURE_2D, r.noise);
      g.uniform1i(r.u["c.uNoise"], 0);
      g.uniform4f(r.u["c.uCam"], Math.sin(a.pitch * rad), Math.cos(a.pitch * rad), TAN_HALF * this.aspect, TAN_HALF);
      g.uniform4f(r.u["c.uRot"], Math.cos(a.roll * rad), Math.sin(a.roll * rad), Math.cos(a.bearing * rad), Math.sin(a.bearing * rad));
      g.uniform2f(r.u["c.uCenter"], a.cx, a.cy);
      const A = deckU[0];
      const B = deckU[1] ?? [0, 0, 1, 0, 0, 0];
      g.uniform4f(r.u["c.uDeckA"], A[0], A[1], A[2], A[3]);
      g.uniform1f(r.u["c.uHaze"], haze);
      g.uniform2f(r.u["c.uOffA"], A[4], A[5]);
      g.uniform4f(r.u["c.uDeckB"], B[0], B[1], B[2], B[3]);
      g.uniform2f(r.u["c.uOffB"], B[4] + 0.31, B[5] + 0.57);
      const lit = mix3([0.97, 0.98, 1.0], a.morning ? [1.0, 0.9, 0.86] : [1.0, 0.87, 0.74], gold * 0.8);
      const shade = mix3([0.74, 0.79, 0.88], [0.8, 0.66, 0.62], gold * 0.6);
      g.uniform3f(r.u["c.uColor"], lit[0], lit[1], lit[2]);
      g.uniform3f(r.u["c.uShade"], shade[0], shade[1], shade[2]);
      g.bindVertexArray(r.screen);
      g.drawArrays(g.TRIANGLES, 0, 3);
    }

    // ---- wind ----
    const drawn = this.wind(dt, w, h);
    if (drawn > 0) {
      g.useProgram(r.streak);
      g.blendFuncSeparate(g.ONE, g.ONE_MINUS_SRC_ALPHA, g.ONE, g.ONE_MINUS_SRC_ALPHA);
      g.bindVertexArray(r.streaks);
      g.bindBuffer(g.ARRAY_BUFFER, r.streakBuffer);
      g.bufferSubData(g.ARRAY_BUFFER, 0, this.verts, 0, drawn * 20);
      g.uniform3f(r.u["s.uColor"], 0.93, 0.96, 1.0);
      g.drawElements(g.TRIANGLES, drawn * 6, g.UNSIGNED_SHORT, 0);
    }

    // ---- the traveller's light ----
    if (a.glow > 0.01) {
      g.useProgram(r.glow);
      g.blendFuncSeparate(g.ONE, g.ONE_MINUS_SRC_ALPHA, g.ONE, g.ONE_MINUS_SRC_ALPHA);
      const size = 15 * (h / 900) * (1 + 0.08 * Math.sin(this.clock * 2.6));
      g.uniform4f(r.u["w.uBox"], a.cx, a.cy, (size * 2) / w, (size * 2) / h);
      g.uniform4f(r.u["w.uColor"], 0.92, 0.96, 1.0, a.glow);
      g.bindVertexArray(r.quad);
      g.drawArrays(g.TRIANGLE_STRIP, 0, 4);
    }

    // ---- the light of the hour, the dark edge, the grain ----
    const moon = mix3([1, 1, 1], [0.27, 0.36, 0.6], a.night * 0.92);
    const warm = mix3([1, 1, 1], a.morning ? [1.16, 1.0, 0.9] : [1.2, 0.99, 0.8], gold);
    const cool = mix3(moon, [moon[0] * 0.97, moon[1] * 0.97, moon[2] * 0.99], gold);
    if (a.night > 0.003 || gold > 0.003 || a.vignette > 0.003 || a.grain > 0.003) {
      g.useProgram(r.grade);
      // What's drawn, times (colour + alpha): darker or brighter, colour by colour.
      g.blendFuncSeparate(g.DST_COLOR, g.SRC_ALPHA, g.ZERO, g.ONE);
      g.uniform3f(r.u["g.uGain"], cool[0], cool[1], cool[2]);
      g.uniform3f(r.u["g.uWarm"], warm[0], warm[1], warm[2]);
      g.uniform2f(r.u["g.uSun"], a.morning ? 0.55 : -0.55, 0.62);
      g.uniform1f(r.u["g.uVignette"], a.vignette);
      g.uniform1f(r.u["g.uGrain"], a.grain * 0.09);
      // Grain that changes like film's: two dozen times a second.
      g.uniform1f(r.u["g.uSeed"], (Math.floor(this.clock * 24) % 61) * 17.13);
      g.bindVertexArray(r.screen);
      g.drawArrays(g.TRIANGLES, 0, 3);
    }
    g.bindVertexArray(null);
  }
}
