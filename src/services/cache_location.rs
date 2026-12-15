//! Where a library's rebuildable caches live: by default inside the library
//! (`<library>/.photovault/thumbnails` and `.../faces`), or on this computer.
//!
//! A library on an external hard drive keeps tens of thousands of small
//! thumbnail and face-crop files, and spinning disks are slow at exactly
//! that. Those files can always be rebuilt from the photos, so this
//! computer may keep them on its own (usually much faster) disk instead.
//! The database stays with the photos, so the library remains portable.
//!
//! The choice belongs to the computer, not the library: it is kept in this
//! computer's settings under the library's id. Another computer simply uses
//! the copies inside the library, or rebuilds missing ones.
//!
//! Stored paths never change (`.photovault/thumbnails/...`); they are
//! resolved here, so every reader and writer that goes through
//! [`crate::services::path_util::safe_join_relative`],
//! [`thumbnails_dir`] or [`faces_dir`] follows the choice.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::LIBRARY_METADATA_DIR;

/// The caches that may move: rebuildable, many small files.
pub const MOVABLE: [&str; 2] = ["thumbnails", "faces"];

/// Open libraries whose caches are on this computer: library root -> the
/// folder holding `thumbnails/` and `faces/`.
static PLACED: std::sync::LazyLock<RwLock<HashMap<PathBuf, PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// Keep `root`'s caches in `base` from now on, or (with `None`) inside the
/// library again.
pub fn place(root: &Path, base: Option<PathBuf>) {
    let mut placed = PLACED.write().unwrap_or_else(|e| e.into_inner());
    match base {
        Some(base) => placed.insert(root.to_path_buf(), base),
        None => placed.remove(root),
    };
}

/// The folder on this computer holding `root`'s caches, if they moved.
pub fn local_base(root: &Path) -> Option<PathBuf> {
    PLACED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(root)
        .cloned()
}

/// Where thumbnails are written for this library.
pub fn thumbnails_dir(root: &Path) -> PathBuf {
    cache_dir(root, "thumbnails")
}

/// Where traced journey roads are kept for this library.
pub fn journeys_dir(root: &Path) -> PathBuf {
    cache_dir(root, "journeys")
}

/// Where face crops are written for this library.
pub fn faces_dir(root: &Path) -> PathBuf {
    cache_dir(root, "faces")
}

fn cache_dir(root: &Path, which: &str) -> PathBuf {
    match local_base(root) {
        Some(base) => base.join(which),
        None => root.join(LIBRARY_METADATA_DIR).join(which),
    }
}

/// Resolve a clean, library-relative path. Cache files go to this
/// computer's copy when the caches moved; one not copied yet is read from
/// the library until it is.
pub(crate) fn resolve(root: &Path, clean: &Path) -> PathBuf {
    let in_library = root.join(clean);
    let Some(rest) = movable_rest(clean) else {
        return in_library;
    };
    let Some(base) = local_base(root) else {
        return in_library;
    };
    let local = base.join(rest);
    if local.exists() || !in_library.exists() {
        local
    } else {
        in_library
    }
}

/// For `.photovault/<movable>/...`, the part after `.photovault/`.
fn movable_rest(clean: &Path) -> Option<&Path> {
    let mut parts = clean.components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(meta)), Some(Component::Normal(cache)))
            if meta == LIBRARY_METADATA_DIR && MOVABLE.iter().any(|m| cache == *m) =>
        {
            clean.strip_prefix(meta).ok()
        }
        _ => None,
    }
}

/// This library's id, made on first use. It names the library in this
/// computer's settings even when its drive letter or mount point changes.
pub fn library_id(conn: &Connection) -> rusqlite::Result<String> {
    if let Some(id) = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = 'library.id'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .filter(|id| !id.is_empty())
    {
        return Ok(id);
    }
    let id = new_id();
    conn.execute(
        "INSERT INTO library_meta (key, value) VALUES ('library.id', ?1)
         ON CONFLICT(key) DO NOTHING",
        params![id],
    )?;
    // Another writer may have won the race; theirs stands.
    conn.query_row(
        "SELECT value FROM library_meta WHERE key = 'library.id'",
        [],
        |row| row.get(0),
    )
}

fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut out = String::new();
    for salt in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(nanos);
        h.write_u64(salt ^ u64::from(std::process::id()));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Whether a library is probably on an external or second drive, where
/// keeping its caches on this computer helps most. Windows: anything but the
/// drive Windows runs from (USB hard drives often report as "fixed", so the
/// drive type can't tell). macOS: under /Volumes. Linux: under /media,
/// /mnt or /run/media.
pub fn on_external_drive(root: &Path) -> bool {
    #[cfg(windows)]
    {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let drive = |p: &str| p.chars().take(2).collect::<String>().to_ascii_uppercase();
        let root = root.to_string_lossy();
        root.starts_with(r"\\") || drive(&root) != drive(&system)
    }
    #[cfg(target_os = "macos")]
    {
        root.starts_with("/Volumes")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        ["/media", "/mnt", "/run/media"]
            .iter()
            .any(|p| root.starts_with(p))
    }
}

/// Where this computer keeps a library's caches unless the user picks
/// another folder.
pub fn default_base(library_id: &str) -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("smriti").join("cache").join(library_id))
}

/// Progress through a copy: files done so far, and the total.
pub type CopyProgress<'a> = dyn FnMut(u64, u64) + 'a;

/// Copy the movable caches from `from` to `to` (each holding `thumbnails/`
/// and `faces/`), skipping files already there at the same size. Stops
/// early, without error, when `cancel` is set. Returns files copied.
pub fn copy_caches(
    from: &Path,
    to: &Path,
    cancel: &AtomicBool,
    progress: &mut CopyProgress<'_>,
) -> std::io::Result<u64> {
    let files: Vec<(PathBuf, u64)> = MOVABLE
        .iter()
        .flat_map(|which| walkdir::WalkDir::new(from.join(which)).into_iter())
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            (e.into_path(), len)
        })
        .collect();
    let total = files.len() as u64;
    let mut copied = 0;
    for (done, (file, len)) in files.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rel) = file.strip_prefix(from) else {
            continue;
        };
        let target = to.join(rel);
        let same = std::fs::metadata(&target).is_ok_and(|m| m.len() == len);
        if !same {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&file, &target)?;
            copied += 1;
        }
        if done % 200 == 0 {
            progress(done as u64, total);
        }
    }
    progress(total, total);
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_thumbnails_and_faces_follow_the_choice() {
        let root = PathBuf::from("/lib-under-test");
        let base = PathBuf::from("/local-cache-under-test");
        place(&root, Some(base.clone()));
        assert_eq!(
            resolve(&root, Path::new(".photovault/thumbnails/small/v2/ab/x.jpg")),
            base.join("thumbnails/small/v2/ab/x.jpg")
        );
        assert_eq!(
            resolve(&root, Path::new(".photovault/faces/7.jpg")),
            base.join("faces/7.jpg")
        );
        assert_eq!(
            resolve(&root, Path::new(".photovault/photovault.db")),
            root.join(".photovault/photovault.db")
        );
        assert_eq!(
            resolve(&root, Path::new("2019/goa.jpg")),
            root.join("2019/goa.jpg")
        );
        assert_eq!(faces_dir(&root), base.join("faces"));
        place(&root, None);
        assert_eq!(faces_dir(&root), root.join(".photovault/faces"));
    }

    #[test]
    fn a_file_not_copied_yet_is_read_from_the_library() {
        let lib = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let rel = Path::new(".photovault/faces/1.jpg");
        std::fs::create_dir_all(lib.path().join(".photovault/faces")).unwrap();
        std::fs::write(lib.path().join(rel), b"x").unwrap();
        place(lib.path(), Some(local.path().to_path_buf()));
        assert_eq!(resolve(lib.path(), rel), lib.path().join(rel));
        // A new file is written to this computer.
        assert_eq!(
            resolve(lib.path(), Path::new(".photovault/faces/2.jpg")),
            local.path().join("faces/2.jpg")
        );
        place(lib.path(), None);
    }

    #[test]
    fn copying_skips_files_already_there() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        for f in ["thumbnails/small/a.jpg", "faces/1.jpg", "other/skip.txt"] {
            let p = from.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"data").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let copied = copy_caches(from.path(), to.path(), &cancel, &mut |_, _| {}).unwrap();
        assert_eq!(copied, 2);
        assert!(to.path().join("faces/1.jpg").exists());
        assert!(!to.path().join("other").exists());
        let again = copy_caches(from.path(), to.path(), &cancel, &mut |_, _| {}).unwrap();
        assert_eq!(again, 0);
    }

    #[test]
    #[cfg(windows)]
    fn only_libraries_off_the_system_drive_count_as_external() {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        assert!(!on_external_drive(&PathBuf::from(format!(
            "{system}/Users/me/Photos"
        ))));
        let other = if system.to_ascii_uppercase().starts_with('Z') {
            "Y:"
        } else {
            "Z:"
        };
        assert!(on_external_drive(&PathBuf::from(format!("{other}/Photos"))));
    }

    #[test]
    fn a_library_keeps_its_id() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE library_meta (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        let id = library_id(&conn).unwrap();
        assert_eq!(id.len(), 32);
        assert_eq!(library_id(&conn).unwrap(), id);
    }
}
