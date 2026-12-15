/**
 * Flights, drawn by the map itself as lines through the air: each rises
 * from where it took off, goes over the straight way to where it landed,
 * and comes down there. It leans a little to the left of the way flown,
 * so that it shows as a curve from straight above or behind too, and
 * there and back are two lines.
 *
 * How high it goes isn't the height it flew at, which would not show: it
 * is a part of the flight's length, and never more than a part of how far
 * the camera is from what it looks at, so that from close by it is still
 * in view.
 */
import type { CustomLayerInterface, CustomRenderMethodInput, Map as MapInstance } from "maplibre-gl";
import { compile } from "./journey-fx";
import { kmBetween, metresPerPixel, routeBetween, type Plan } from "./journey";

/** How high a flight's line is at its middle, as a part of its length... */
const RISE = 0.2;
/** ...and of how far the camera is from what it looks at, at most. */
const REACH = 0.12;
/** How far it leans from upright. */
const LEAN = (30 * Math.PI) / 180;
/** Straight pieces a line is drawn in. */
const PIECES = 64;
/** The length of a dash and its gap, the line's width and the dot at its
 *  head, in pixels. */
const DASH = 16;
const WIDTH = 2.2;
const HEAD = 9;
/** Metres round the Earth, as the map has it. */
const EARTH = 2 * Math.PI * 6371008.8;
/** Numbers for each corner: the point it is at and the one at the other
 *  end of its piece (six each), which side of the line, which end. */
const STRIDE = 14;

/**
 * The part `f` (0 to 1) of the line of a flight from `a` to `b`
 * (`[lon, lat]`), risen all the way: the point under it and how far it
 * leans aside there (both in the map's own square, 0 to 1 each way), how
 * high it is in metres, and `f`.
 */
export function flightPoint(a: [number, number], b: [number, number], f: number): number[] {
  const x = (lon: number) => lon / 360 + 0.5;
  const y = (lat: number) => 0.5 - Math.log(Math.tan(Math.PI / 4 + (lat * Math.PI) / 360)) / (2 * Math.PI);
  const lat = a[1] + (b[1] - a[1]) * f;
  const rise = RISE * kmBetween(a, b) * 1000 * Math.sin(Math.PI * f);
  const [dx, dy] = [x(b[0]) - x(a[0]), y(b[1]) - y(a[1])];
  const aside = (rise * Math.sin(LEAN)) / (EARTH * Math.cos((lat * Math.PI) / 180)) / Math.max(1e-12, Math.hypot(dx, dy));
  // (The square's y runs south: left of the way flown is (dy, -dx).)
  return [x(a[0] + (b[0] - a[0]) * f), y(lat), dy * aside, -dx * aside, rise * Math.cos(LEAN), f];
}

const VS = (prelude: string, define: string) => `#version 300 es
${prelude}
${define}
in vec4 aAt;
in vec2 aUp;
in vec4 aTo;
in vec2 aToUp;
in vec2 aSide;
uniform float uLift;
uniform vec2 uGround;
uniform float uFlat;
uniform vec2 uView;
uniform float uWidth;
uniform float uDot;
out float vF;
out float vSide;

// A point of the line on the screen. (Not the map's own
// projectTileWithElevation: for a layer like this it takes heights in
// metres on the globe and in the map's square when flat.)
vec4 place(vec4 at, vec2 up) {
  vec2 p = at.xy + at.zw * uLift;
  float h = mix(uGround.x, uGround.y, up.y) + up.x * uLift;
#ifdef GLOBE
  vec3 ball = projectToSphere(p) * (1.0 + h / GLOBE_RADIUS);
  vec4 round = u_projection_matrix * vec4(ball, 1.0);
  round.z = globeComputeClippingZ(ball) * round.w;
  if (u_projection_transition > 0.999) return round;
  vec4 level = u_projection_fallback_matrix * vec4(p, h * uFlat, 1.0);
  return vec4(mix(level.xy, round.xy, u_projection_transition), round.z * clamp((u_projection_transition - 0.2) / 0.8, 0.0, 1.0), mix(level.w, round.w, u_projection_transition));
#else
  vec4 level = u_projection_matrix * vec4(p, h * uFlat, 1.0);
  // However far: it is never behind the land.
  return vec4(level.xy, 0.0, level.w);
#endif
}

void main() {
  vec4 p = place(aAt, aUp);
  vF = aUp.y;
  vSide = aSide.x;
  if (uDot > 0.0) {
    gl_Position = p;
    gl_PointSize = uDot;
    return;
  }
  vec4 q = place(aTo, aToUp);
  // What of a piece is behind the camera is cut off.
  float near = 0.05 * max(p.w, q.w);
  if (near <= 0.0) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  if (p.w < near) {
    float cut = (near - p.w) / (q.w - p.w);
    p = mix(p, q, cut);
    vF = mix(aUp.y, aToUp.y, cut);
  } else if (q.w < near) {
    q = mix(q, p, (near - q.w) / (p.w - q.w));
  }
  vec2 along = (q.xy / q.w - p.xy / p.w) * uView * aSide.y;
  float len = length(along);
  vec2 across = len > 1e-6 ? vec2(-along.y, along.x) / len : vec2(0.0);
  p.xy += across * aSide.x * uWidth * 2.0 / uView * p.w;
  gl_Position = p;
}`;

const FS = `#version 300 es
precision highp float;
in float vF;
in float vSide;
uniform float uDone;
uniform float uDashes;
uniform float uAhead;
uniform float uDot;
out vec4 o;
void main() {
  if (uDot > 0.0) {
    float r = length(gl_PointCoord - 0.5) * 2.0;
    o = vec4(1.0 - smoothstep(0.5, 1.0, r));
    return;
  }
  float edge = 1.0 - smoothstep(0.55, 1.0, abs(vSide));
  // Flown: a line. Still to fly: dashes.
  float a = vF <= uDone ? 0.95 : uAhead * step(fract(vF * uDashes), 0.62);
  o = vec4(0.957, 0.969, 0.984, 1.0) * (a * edge);
}`;

const UNIFORMS = [
  "u_projection_matrix", "u_projection_fallback_matrix", "u_projection_tile_mercator_coords", "u_projection_clipping_plane",
  "u_projection_transition", "uLift", "uGround", "uFlat", "uView", "uWidth", "uDot", "uDone", "uDashes", "uAhead",
] as const;
type Program = { program: WebGLProgram; u: Record<(typeof UNIFORMS)[number], WebGLUniformLocation | null> };

/** A flight: its ends, where along the journey it is (km), its length,
 *  and where its corners start in the buffer. */
interface Flight { a: [number, number]; b: [number, number]; s0: number; s1: number; km: number; first: number }

export class FlightLines implements CustomLayerInterface {
  readonly id = "journey-flights";
  readonly type = "custom" as const;
  readonly renderingMode = "2d" as const;

  /** How strongly the part not yet flown shows, 0..1. */
  ahead = 0.5;

  private map: MapInstance | null = null;
  // The map's shader for its way of showing the Earth, by that way's name.
  private programs = new Map<string, Program | null>();
  private lines: WebGLVertexArrayObject | null = null;
  private buffer: WebGLBuffer | null = null;
  private flights: Flight[] = [];
  private corners = new Float32Array(0);
  private stale = false;
  private s = 0;
  private matrix = new Float32Array(16);

  /** The flights of a plan, in place of any before. */
  set(plan: Plan) {
    const each = PIECES * 6 + 1; // and one for the dot at its head
    this.corners = new Float32Array(plan.flights.length * each * STRIDE);
    this.flights = plan.flights.map(([s0, s1], n) => {
      const way = routeBetween(plan, s0, s1);
      const [a, b] = [way[0], way[way.length - 1]];
      const at = (k: number) => flightPoint(a, b, k / PIECES);
      let o = n * each * STRIDE;
      for (let k = 0; k < PIECES; k++) {
        const [p, q] = [at(k), at(k + 1)];
        // Two triangles: each corner knows both ends, its side and its end.
        for (const [here, there, side, end] of [[p, q, -1, 1], [p, q, 1, 1], [q, p, -1, -1], [q, p, -1, -1], [p, q, 1, 1], [q, p, 1, -1]] as const) {
          this.corners.set([...here, ...there, side, end], o);
          o += STRIDE;
        }
      }
      return { a, b, s0, s1, km: kmBetween(a, b), first: n * each };
    });
    this.stale = true;
    this.map?.triggerRepaint();
  }

  /** How far along the journey it has come, km. */
  to(s: number) {
    if (s === this.s) return;
    this.s = s;
    this.map?.triggerRepaint();
  }

  onAdd(map: MapInstance, gl: WebGL2RenderingContext) {
    this.map = map;
    this.programs.clear();
    this.buffer = gl.createBuffer();
    this.lines = gl.createVertexArray();
    gl.bindVertexArray(this.lines);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    [4, 2, 4, 2, 2].reduce((offset, size, slot) => {
      gl.enableVertexAttribArray(slot);
      gl.vertexAttribPointer(slot, size, gl.FLOAT, false, STRIDE * 4, offset * 4);
      return offset + size;
    }, 0);
    gl.bindVertexArray(null);
    this.stale = true;
  }

  onRemove(_map: MapInstance, gl: WebGL2RenderingContext) {
    for (const p of this.programs.values()) if (p) gl.deleteProgram(p.program);
    this.programs.clear();
    gl.deleteBuffer(this.buffer);
    gl.deleteVertexArray(this.lines);
    this.map = null;
  }

  private program(gl: WebGL2RenderingContext, shader: CustomRenderMethodInput["shaderData"]): Program | null {
    if (!this.programs.has(shader.variantName)) {
      const program = compile(gl, VS(shader.vertexShaderPrelude, shader.define), FS, ["aAt", "aUp", "aTo", "aToUp", "aSide"]);
      this.programs.set(shader.variantName, program && {
        program,
        u: Object.fromEntries(UNIFORMS.map((n) => [n, gl.getUniformLocation(program, n)])) as Program["u"],
      });
    }
    return this.programs.get(shader.variantName) ?? null;
  }

  render(gl: WebGL2RenderingContext, args: CustomRenderMethodInput) {
    const map = this.map;
    const p = this.flights.length ? this.program(gl, args.shaderData) : null;
    if (!map || !p) return;
    const { u } = p;
    const centre = map.getCenter();
    const metres = metresPerPixel(map.getZoom(), centre.lat);
    // How far the camera is from what it looks at, km.
    const far = ((map.getCanvas().clientHeight / 2 / Math.tan(args.fov / 2)) * metres) / 1000;
    const ratio = gl.drawingBufferHeight / Math.max(1, map.getCanvas().clientHeight);
    const data = args.defaultProjectionData;
    // How high the land is at an end, where the map has it in relief: all
    // of it from as near as the camera is to what it looks at, less from
    // further, none from four times as far (the map may not have that
    // loaded, and would work the whole view out again to say so).
    const ground = (end: [number, number]) => {
      const near = Math.min(1, (4 - kmBetween([centre.lng, centre.lat], end) / far) / 3);
      return near > 0 ? near * (map.queryTerrainElevation(end) ?? 0) : 0;
    };

    gl.useProgram(p.program);
    gl.bindVertexArray(this.lines);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    if (this.stale) {
      gl.bufferData(gl.ARRAY_BUFFER, this.corners, gl.DYNAMIC_DRAW);
      this.stale = false;
    }
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.STENCIL_TEST);
    gl.disable(gl.CULL_FACE);
    gl.enable(gl.BLEND);
    gl.blendFuncSeparate(gl.ONE, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    this.matrix.set(data.mainMatrix);
    gl.uniformMatrix4fv(u.u_projection_matrix, false, this.matrix);
    this.matrix.set(data.fallbackMatrix);
    gl.uniformMatrix4fv(u.u_projection_fallback_matrix, false, this.matrix);
    gl.uniform4fv(u.u_projection_tile_mercator_coords, data.tileMercatorCoords);
    gl.uniform4fv(u.u_projection_clipping_plane, data.clippingPlane);
    gl.uniform1f(u.u_projection_transition, data.projectionTransition);
    // Flat, the map takes heights as parts of its square, at the centre's latitude.
    gl.uniform1f(u.uFlat, 1 / (EARTH * Math.cos((centre.lat * Math.PI) / 180)));
    gl.uniform2f(u.uView, gl.drawingBufferWidth, gl.drawingBufferHeight);
    gl.uniform1f(u.uWidth, (WIDTH / 2 + 0.8) * ratio);
    gl.uniform1f(u.uAhead, this.ahead);

    for (const f of this.flights) {
      const done = Math.min(1, Math.max(0, (this.s - f.s0) / Math.max(1e-9, f.s1 - f.s0)));
      gl.uniform1f(u.uLift, Math.min(1, (REACH * far) / (RISE * f.km)));
      gl.uniform2f(u.uGround, ground(f.a), ground(f.b));
      gl.uniform1f(u.uDone, done);
      gl.uniform1f(u.uDashes, (f.km * 1000) / metres / DASH);
      gl.uniform1f(u.uDot, 0);
      gl.drawArrays(gl.TRIANGLES, f.first, PIECES * 6);
      if (done > 0 && done < 1) {
        // In the air now: a dot where it is.
        const head = f.first + PIECES * 6;
        gl.bufferSubData(gl.ARRAY_BUFFER, head * STRIDE * 4, new Float32Array(flightPoint(f.a, f.b, done)));
        gl.uniform1f(u.uDot, HEAD * ratio);
        gl.drawArrays(gl.POINTS, head, 1);
      }
    }
    gl.bindVertexArray(null);
  }
}
