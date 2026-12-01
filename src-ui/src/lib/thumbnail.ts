import { convertFileSrc } from "@tauri-apps/api/core";

/// Resolve a stored relative thumbnail path to a Tauri-loadable asset URL.
///
/// `path` is the relative thumbnail_path from the DB (e.g.
/// `.photovault/thumbs/ab/abc123_small.jpg`). We prepend the drive_root
/// before converting so the webview can load it via the asset protocol.
export function thumbUrl(driveRoot: string | null, path: string | null): string | null {
  return libraryAssetUrl(driveRoot, path);
}

/// Resolve any safe library-relative media path to a Tauri asset URL.
/// Keeping this on the frontend avoids a second database query and IPC hop
/// when PhotoDto already contains the validated relative path.
export function libraryAssetUrl(driveRoot: string | null, path: string | null): string | null {
  if (!path) return null;
  if (!isSafeRelativeThumbPath(path)) return null;
  if (!driveRoot) return null;
  const local = localCaches.get(driveRoot);
  if (local && MOVABLE.some((prefix) => path.startsWith(prefix))) {
    const sep = local.endsWith("/") || local.endsWith("\\") ? "" : "/";
    return convertFileSrc(`${local}${sep}${path.slice(".photovault/".length)}`);
  }
  // Forward-slash join works on both platforms when paths use absolute
  // styles. driveRoot is already in the host's native form.
  const sep = driveRoot.endsWith("/") || driveRoot.endsWith("\\") ? "" : "/";
  return convertFileSrc(`${driveRoot}${sep}${path}`);
}

/// Caches this computer may keep outside the library (see Settings).
const MOVABLE = [".photovault/thumbnails/", ".photovault/faces/"];
const localCaches = new Map<string, string>();

/// Where this computer keeps a library's thumbnails and face crops, or
/// `null` when they are inside the library.
export function setLocalCacheRoot(driveRoot: string, root: string | null | undefined) {
  if (root) localCaches.set(driveRoot, root);
  else localCaches.delete(driveRoot);
}

function isSafeRelativeThumbPath(path: string): boolean {
  if (path.startsWith("/") || path.startsWith("\\\\") || /^[a-zA-Z]:[\\/]/.test(path)) {
    return false;
  }
  if (path.includes("\\") || path.includes(":")) return false;
  return path
    .split("/")
    .every((part) => part.length > 0 && part !== "." && part !== "..");
}
