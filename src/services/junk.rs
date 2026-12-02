//! Photos probably not worth keeping: screenshots, receipts and documents,
//! forwarded memes and greetings, blurry or accidental shots, photos of
//! screens. The usual sediment of a phone, and most of a Google Takeout.
//!
//! Nothing is trashed here; this only proposes groups for the user to
//! review. Detection is zero-shot: each photo's visual-search vector (see
//! `semantic`) is compared with short descriptions of junk and of photos
//! people keep, and a photo counts as junk only when a junk description
//! clearly wins. Photos the user has shown they care about (favourites,
//! photos in albums, photos of people they named) are never proposed.
//! Without visual search installed, only screenshots are found, by name.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};

use super::semantic::{cosine, SemanticModelRunner, SemanticSearchService};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum JunkKind {
    Screenshot,
    Document,
    Forward,
    Accidental,
    ScreenPhoto,
}

impl JunkKind {
    pub const ALL: [JunkKind; 5] = [
        JunkKind::Screenshot,
        JunkKind::Document,
        JunkKind::Forward,
        JunkKind::Accidental,
        JunkKind::ScreenPhoto,
    ];

    pub fn key(self) -> &'static str {
        match self {
            JunkKind::Screenshot => "screenshot",
            JunkKind::Document => "document",
            JunkKind::Forward => "forward",
            JunkKind::Accidental => "accidental",
            JunkKind::ScreenPhoto => "screen_photo",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            JunkKind::Screenshot => "Screenshots",
            JunkKind::Document => "Receipts and documents",
            JunkKind::Forward => "Forwards and memes",
            JunkKind::Accidental => "Blurry or accidental",
            JunkKind::ScreenPhoto => "Photos of screens",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
}

/// What each kind looks like, and what photos people keep look like. A
/// photo is junk only if it's closer to a junk description than to every
/// keeper description by [`MARGIN`].
const PROMPTS: &[(Option<JunkKind>, &str)] = &[
    (Some(JunkKind::Screenshot), "a screenshot of a phone screen"),
    (
        Some(JunkKind::Screenshot),
        "a screenshot of a chat conversation",
    ),
    (Some(JunkKind::Screenshot), "a screenshot of a website"),
    (Some(JunkKind::Document), "a photo of a receipt"),
    (Some(JunkKind::Document), "a photo of a printed document"),
    (Some(JunkKind::Document), "a photo of a form or an invoice"),
    (Some(JunkKind::Document), "a photo of an ID card"),
    (Some(JunkKind::Forward), "a meme with text"),
    (
        Some(JunkKind::Forward),
        "a good morning greeting image with flowers and text",
    ),
    (Some(JunkKind::Forward), "a quote written on a picture"),
    (Some(JunkKind::Forward), "a festival greeting card image"),
    (Some(JunkKind::Accidental), "a very blurry photo"),
    (Some(JunkKind::Accidental), "a dark photo taken by accident"),
    (
        Some(JunkKind::Accidental),
        "a photo of the floor taken by accident",
    ),
    (Some(JunkKind::ScreenPhoto), "a photo of a computer monitor"),
    (
        Some(JunkKind::ScreenPhoto),
        "a photo of a television screen",
    ),
    (None, "a photo of a person"),
    (None, "a group photo of family and friends"),
    (None, "a selfie"),
    (None, "a photo of a child"),
    (None, "a landscape photo"),
    (None, "a photo of a city street"),
    (None, "a photo of a building"),
    (None, "a photo of food"),
    (None, "a photo of a pet"),
    (None, "a photo of nature"),
    (None, "a photo of an event or a celebration"),
];

/// How much closer to junk than to anything worth keeping a photo must be.
/// Conservative on purpose: a missed screenshot costs nothing, a proposed
/// family photo costs trust. To be tuned on a labelled set.
const MARGIN: f32 = 0.015;

/// The descriptions, embedded once by the visual-search text model.
pub struct JunkModel {
    prompts: Vec<(Option<JunkKind>, Vec<f32>)>,
}

impl JunkModel {
    pub fn new(runner: &mut SemanticModelRunner) -> Result<Self, String> {
        let prompts = PROMPTS
            .iter()
            .map(|(kind, text)| Ok((*kind, runner.embed_text(text)?)))
            .collect::<Result<_, String>>()?;
        Ok(Self { prompts })
    }

    /// The kind of junk a photo's vector looks like, if it clearly does.
    pub fn classify(&self, vector: &[f32]) -> Option<JunkKind> {
        let mut best_junk: Option<(JunkKind, f32)> = None;
        let mut best_keep = f32::MIN;
        for (kind, prompt) in &self.prompts {
            let score = cosine(vector, prompt);
            match kind {
                Some(kind) if best_junk.is_none_or(|(_, s)| score > s) => {
                    best_junk = Some((*kind, score))
                }
                None => best_keep = best_keep.max(score),
                _ => {}
            }
        }
        best_junk
            .filter(|(_, score)| *score - best_keep >= MARGIN)
            .map(|(kind, _)| kind)
    }
}

/// Junk among `scope` (or the whole library), grouped by kind, largest
/// group first. `model` is `None` when visual search isn't available.
pub fn find_junk(
    conn: &Connection,
    semantic: &SemanticSearchService,
    model: Option<&JunkModel>,
    scope: Option<&HashSet<i64>>,
) -> Result<Vec<(JunkKind, Vec<i64>)>, String> {
    let protected = protected_photos(conn).map_err(|e| e.to_string())?;
    let in_scope = |id: &i64| scope.is_none_or(|s| s.contains(id)) && !protected.contains(id);
    let mut found: HashMap<i64, JunkKind> = HashMap::new();

    for id in screenshots_by_name(conn).map_err(|e| e.to_string())? {
        if in_scope(&id) {
            found.insert(id, JunkKind::Screenshot);
        }
    }
    if let Some(model) = model {
        for (id, vector) in semantic.indexed_vectors(conn)? {
            if in_scope(&id) && !found.contains_key(&id) {
                if let Some(kind) = model.classify(&vector) {
                    found.insert(id, kind);
                }
            }
        }
    }

    let mut groups: HashMap<JunkKind, Vec<i64>> = HashMap::new();
    for (id, kind) in found {
        groups.entry(kind).or_default().push(id);
    }
    let mut groups: Vec<(JunkKind, Vec<i64>)> = groups.into_iter().collect();
    for (_, ids) in &mut groups {
        ids.sort_unstable();
    }
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    Ok(groups)
}

/// Photos the user has shown they care about.
fn protected_photos(conn: &Connection) -> rusqlite::Result<HashSet<i64>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM photos WHERE is_favorite = TRUE
         UNION SELECT photo_id FROM album_photos
         UNION SELECT f.photo_id FROM faces f JOIN face_clusters c ON c.id = f.cluster_id
               WHERE f.user_confirmed >= 0 AND COALESCE(TRIM(c.name), '') != ''",
    )?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect()
}

fn screenshots_by_name(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT p.id FROM photos p WHERE p.is_trashed = FALSE AND p.media_type = ?1 AND NOT ({})",
        super::collage_picks::NOT_SCREENSHOT
    ))?;
    let rows = stmt.query_map(params!["photo"], |row| row.get(0))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(dims: &[(usize, f32)]) -> Vec<f32> {
        let mut v = [0.0_f32; 8];
        for (i, x) in dims {
            v[*i] = *x;
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / norm).collect()
    }

    fn model() -> JunkModel {
        JunkModel {
            prompts: vec![
                (Some(JunkKind::Document), unit(&[(0, 1.0)])),
                (Some(JunkKind::Forward), unit(&[(1, 1.0)])),
                (None, unit(&[(2, 1.0)])),
            ],
        }
    }

    #[test]
    fn junk_needs_to_win_clearly() {
        let m = model();
        assert_eq!(m.classify(&unit(&[(0, 1.0)])), Some(JunkKind::Document));
        assert_eq!(
            m.classify(&unit(&[(1, 0.9), (2, 0.3)])),
            Some(JunkKind::Forward)
        );
        // A family photo with a little text in it stays.
        assert_eq!(m.classify(&unit(&[(2, 1.0), (1, 0.4)])), None);
        // A near tie stays too.
        assert_eq!(m.classify(&unit(&[(0, 1.0), (2, 0.99)])), None);
    }

    #[test]
    fn photos_people_care_about_are_never_proposed() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        for (id, name) in [
            (1, "Screenshot_1.png"),
            (2, "Screenshot_2.png"),
            (3, "Screen Shot 3.png"),
            (4, "IMG_4.jpg"),
        ] {
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size)
                 VALUES (?1, ?2, ?2, ?2, 1)",
                params![id, name],
            )
            .unwrap();
        }
        conn.execute_batch(
            "UPDATE photos SET is_favorite = TRUE WHERE id = 2;
             INSERT INTO albums (id, name) VALUES (1, 'Kept');
             INSERT INTO album_photos (album_id, photo_id) VALUES (1, 3);",
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let semantic = SemanticSearchService::new(dir.path());
        let groups = find_junk(&conn, &semantic, None, None).unwrap();
        assert_eq!(groups, vec![(JunkKind::Screenshot, vec![1])]);
        let scope: HashSet<i64> = [4].into();
        assert!(find_junk(&conn, &semantic, None, Some(&scope))
            .unwrap()
            .is_empty());
    }
}
