/**
 * The public elevation tiles have needles in them: single points, mostly
 * in lakes and along coasts, standing hundreds of metres above (or below)
 * the land round them. Flat, nobody sees them; in 3D each one is a spire
 * rising out of the water. This takes them out of a tile before the map
 * is given it. Nothing else about the land is touched.
 */

/**
 * Smooth the needles out of a square of heights (metres, row by row,
 * `side` to a row), in place. A needle is a point that stands more than
 * `steep` times its own width above, or below, all but one of the points
 * round it: land doesn't do that at any scale (a peak has shoulders, a
 * ridge runs on), so no real summit is lost. Returns where it took them out.
 */
export function despike(heights: Int32Array | Float32Array, side: number, metres: number, steep = 1.5): number[] {
  const limit = steep * metres + 30;
  const round = new Float64Array(8);
  // Judged as the tile came: taking one out must not make its neighbour
  // on a ridge look like the next.
  const was = heights.slice();
  const taken: number[] = [];
  for (let y = 0; y < side; y++) {
    for (let x = 0; x < side; x++) {
      const i = y * side + x;
      const h = was[i];
      // The points round it: how many are nearly as high, and how many
      // nearly as low.
      let high = 0;
      let low = 0;
      let n = 0;
      for (let dy = -1; dy <= 1; dy++) {
        const yy = y + dy;
        if (yy < 0 || yy >= side) continue;
        for (let dx = -1; dx <= 1; dx++) {
          const xx = x + dx;
          if ((dx === 0 && dy === 0) || xx < 0 || xx >= side) continue;
          const v = was[yy * side + xx];
          if (v >= h - limit) high++;
          if (v <= h + limit) low++;
          round[n++] = v;
        }
      }
      // (At the tile's edge, where a ridge may run on out of sight, only
      // a point that stands clear of every one it can see.)
      const spare = n === 8 ? 1 : 0;
      if ((high > spare && low > spare) || n < 3) continue;
      // A needle: the middle height of the points round it instead.
      const sorted = round.subarray(0, n).sort();
      heights[i] = n % 2 === 1 ? sorted[(n - 1) / 2] : (sorted[n / 2 - 1] + sorted[n / 2]) / 2;
      taken.push(i);
    }
  }
  return taken;
}

/** How wide one point of a tile is on the ground, metres. */
export function pointMetres(z: number, y: number, side: number): number {
  const n = Math.PI - (2 * Math.PI * (y + 0.5)) / 2 ** z;
  const lat = Math.atan(Math.sinh(n));
  return (40075016.686 * Math.cos(lat)) / (side * 2 ** z);
}

let canvas: OffscreenCanvas | null = null;

/**
 * An elevation tile (Terrarium PNG: height = red * 256 + green + blue / 256
 * - 32768) as the map wants it, with the needles out. Given back as it
 * came when there is nothing to take out, or nowhere to do the work.
 */
export async function landTile(png: ArrayBuffer, z: number, y: number): Promise<ArrayBuffer | ImageBitmap> {
  if (typeof OffscreenCanvas === "undefined" || typeof createImageBitmap !== "function") return png;
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(new Blob([png], { type: "image/png" }), { colorSpaceConversion: "none", premultiplyAlpha: "none" });
  } catch {
    return png;
  }
  const side = bitmap.width;
  if (side !== bitmap.height || side < 8 || side > 1024) return bitmap;
  if (!canvas || canvas.width !== side) canvas = new OffscreenCanvas(side, side);
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return bitmap;
  ctx.globalCompositeOperation = "copy";
  ctx.drawImage(bitmap, 0, 0);
  const image = ctx.getImageData(0, 0, side, side);
  const px = image.data;
  const heights = new Int32Array(side * side);
  for (let i = 0, p = 0; i < heights.length; i++, p += 4) heights[i] = ((px[p] << 8) | px[p + 1]) - 32768;
  const taken = despike(heights, side, pointMetres(z, y, side));
  if (taken.length === 0) return bitmap;
  for (const i of taken) {
    const p = i * 4;
    const v = Math.max(0, Math.min(65535, Math.round(heights[i]) + 32768));
    px[p] = v >> 8;
    px[p + 1] = v & 255;
    px[p + 2] = 0;
    px[p + 3] = 255;
  }
  bitmap.close();
  return createImageBitmap(image, { colorSpaceConversion: "none", premultiplyAlpha: "none" });
}
