/// Looks through elevation tiles for needles (see `journey-land`) off the
/// page's own thread: unpacking a tile to read it would cost the film frames.
import { landTile } from "./journey-land";

interface Ask { id: number; png: ArrayBuffer; z: number; y: number }

const scope = self as unknown as { onmessage: ((e: MessageEvent<Ask>) => void) | null; postMessage(message: unknown, transfer: Transferable[]): void };

scope.onmessage = (e) => {
  const { id, png, z, y } = e.data;
  landTile(png, z, y).then(
    (out) => scope.postMessage({ id, out }, [out]),
    () => scope.postMessage({ id, out: png }, [png]),
  );
};
