//! What photos show, in more detail than their scene (`scenes`): up to three
//! things per photo (sea, cake, rain, a dog, festival lights ...), found
//! with the visual search model and kept in `photo_concepts`. The title
//! writer (`title_writer`) says something about them.
//!
//! The list is the one the title writer was trained on
//! (`tools/titles/facts.py`, `THINGS`): keys must match it exactly.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use super::semantic::{cosine, SemanticModelRunner, SemanticSearchService};

/// (key the title writer knows, how to describe it to the visual model)
pub const CONCEPTS: &[(&str, &str)] = &[
    ("beach", "a beach"),
    ("sea", "the sea"),
    ("waves", "ocean waves"),
    ("sand", "sand on a beach"),
    ("mountains", "mountains"),
    ("snow", "snow"),
    ("hills", "green hills"),
    ("valley", "a valley"),
    ("waterfall", "a waterfall"),
    ("river", "a river"),
    ("lake", "a lake"),
    ("forest", "a forest"),
    ("desert", "a desert"),
    ("fields", "farm fields"),
    ("garden", "a garden"),
    ("park", "a park"),
    ("flowers", "flowers"),
    ("trees", "trees"),
    ("sunrise", "a sunrise"),
    ("sunset", "a sunset"),
    ("stars", "a starry night sky"),
    ("moon", "the moon"),
    ("clouds", "dramatic clouds"),
    ("rain", "rain"),
    ("mist", "mist and fog"),
    ("rainbow", "a rainbow"),
    ("city lights", "city lights at night"),
    ("skyline", "a city skyline"),
    ("old streets", "an old street"),
    ("market", "a busy market"),
    ("street food", "street food"),
    ("cafe", "a cafe"),
    ("restaurant", "a restaurant table"),
    ("home cooking", "home cooked food"),
    ("feast", "a feast with many dishes"),
    ("cake", "a cake"),
    ("candles", "candles"),
    ("balloons", "balloons"),
    ("gifts", "wrapped gifts"),
    ("sweets", "sweets and desserts"),
    ("tea", "a cup of tea"),
    ("coffee", "a cup of coffee"),
    ("ice cream", "ice cream"),
    ("temple", "a temple"),
    ("church", "a church"),
    ("mosque", "a mosque"),
    ("monument", "a famous monument"),
    ("museum", "a museum"),
    ("palace", "a palace"),
    ("fort", "an old fort"),
    ("bridge", "a bridge"),
    ("harbour", "a harbour"),
    ("boats", "boats"),
    ("train", "a train"),
    ("railway station", "a railway station"),
    ("airport", "an airport"),
    ("airplane window", "a view from an airplane window"),
    ("road", "a road"),
    ("car", "a car"),
    ("bikes", "bicycles or motorbikes"),
    ("bus", "a bus"),
    ("campfire", "a campfire"),
    ("tent", "a tent"),
    ("picnic", "a picnic"),
    ("swimming pool", "a swimming pool"),
    ("wedding", "a wedding"),
    ("bride and groom", "a bride and groom"),
    ("festival lights", "festival lights and decorations"),
    ("fireworks", "fireworks"),
    ("rangoli", "a rangoli"),
    ("lamps", "oil lamps"),
    ("colours", "bright colours"),
    ("dancing", "people dancing"),
    ("music", "people playing music"),
    ("concert", "a concert"),
    ("stage", "a stage performance"),
    ("graduation", "a graduation"),
    ("classroom", "a classroom"),
    ("office", "an office"),
    ("sports", "a sports game"),
    ("cricket", "cricket"),
    ("football", "football"),
    ("running", "people running"),
    ("cycling", "cycling"),
    ("hiking", "hiking on a trail"),
    ("yoga", "yoga"),
    ("games", "playing a board game"),
    ("baby", "a baby"),
    ("kids playing", "children playing"),
    ("grandparents", "grandparents"),
    ("family together", "a family together"),
    ("friends together", "friends together"),
    ("selfie", "a selfie"),
    ("group photo", "a group photo"),
    ("crowd", "a crowd of people"),
    ("dog", "a dog"),
    ("cat", "a cat"),
    ("birds", "birds"),
    ("elephant", "an elephant"),
    ("horse", "a horse"),
    ("zoo", "animals at a zoo"),
    ("aquarium", "an aquarium"),
    ("books", "books"),
    ("art", "art"),
    ("painting", "a painting"),
    ("shopping", "shopping"),
    ("night out", "a night out"),
    ("party", "a party"),
    ("laughter", "people laughing"),
    ("hugs", "people hugging"),
    ("quiet moment", "a quiet peaceful moment"),
    ("window light", "light through a window"),
    ("reflections", "reflections in water"),
    ("umbrella", "an umbrella"),
    ("puddles", "puddles"),
    ("bonfire", "a bonfire"),
];

/// Ordinary photos: a thing must look clearly more like itself than these.
const PLAIN: &[&str] = &[
    "a photo of a person",
    "a photo of people",
    "a photo of a room",
    "a photo of a building",
    "a photo of a street",
    "a photo of an object",
    "a photo of a document",
    "a screenshot",
    "a blurry photo",
    "a photo",
];

/// How much closer to a thing than to an ordinary photo; conservative, since
/// a thing that isn't there makes a title that isn't true.
const MARGIN: f32 = 0.025;
const PER_PHOTO: usize = 3;
const VERSION: &str = "1";
const VERSION_KEY: &str = "concepts.version";

pub struct ConceptModel {
    things: Vec<Vec<f32>>,
    plain: Vec<Vec<f32>>,
}

impl ConceptModel {
    pub fn new(runner: &mut SemanticModelRunner) -> Result<Self, String> {
        let things = CONCEPTS
            .iter()
            .map(|(_, text)| runner.embed_text(&format!("a photo of {text}")))
            .collect::<Result<_, String>>()?;
        let plain = PLAIN
            .iter()
            .map(|text| runner.embed_text(text))
            .collect::<Result<_, String>>()?;
        Ok(Self { things, plain })
    }

    /// Up to three things the photo clearly shows, most certain first.
    pub fn classify(&self, vector: &[f32]) -> Vec<&'static str> {
        let floor = self
            .plain
            .iter()
            .map(|p| cosine(vector, p))
            .fold(f32::MIN, f32::max)
            + MARGIN;
        let mut scored: Vec<(f32, usize)> = self
            .things
            .iter()
            .enumerate()
            .map(|(i, t)| (cosine(vector, t), i))
            .filter(|(s, _)| *s >= floor)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored
            .into_iter()
            .take(PER_PHOTO)
            .map(|(_, i)| CONCEPTS[i].0)
            .collect()
    }
}

/// Look at every indexed photo not looked at yet. Returns how many were.
pub fn label_pending(
    conn: &Connection,
    semantic: &SemanticSearchService,
    model: &ConceptModel,
) -> Result<usize, String> {
    let e = |e: rusqlite::Error| e.to_string();
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = ?1",
            [VERSION_KEY],
            |r| r.get(0),
        )
        .optional()
        .map_err(e)?;
    if version.as_deref() != Some(VERSION) {
        conn.execute_batch("DELETE FROM photo_concepts")
            .map_err(e)?;
        conn.execute(
            "INSERT INTO library_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![VERSION_KEY, VERSION],
        )
        .map_err(e)?;
    }
    let done: HashSet<i64> = {
        let mut stmt = conn
            .prepare("SELECT photo_id FROM photo_concepts")
            .map_err(e)?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)?
    };
    let mut found: Vec<(i64, String)> = Vec::new();
    semantic
        .for_each_vector(conn, |id, trashed, vector| {
            if !trashed && !done.contains(&id) {
                found.push((id, model.classify(vector).join(",")));
            }
        })
        .map_err(|e| e.to_string())?;
    let tx = conn.unchecked_transaction().map_err(e)?;
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO photo_concepts (photo_id, concepts) VALUES (?1, ?2)")
            .map_err(e)?;
        for (id, concepts) in &found {
            stmt.execute(params![id, concepts]).map_err(e)?;
        }
    }
    tx.commit().map_err(e)?;
    Ok(found.len())
}

/// The things a set of photos is about: shown in at least two photos and an
/// eighth of those looked at, most common first, at most four.
pub fn dominant(conn: &Connection, ids: &[i64]) -> Vec<&'static str> {
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut looked = 0usize;
    for chunk in ids.chunks(900) {
        let marks = vec!["?"; chunk.len()].join(",");
        let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT concepts FROM photo_concepts WHERE photo_id IN ({marks})"
        )) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk), |r| r.get::<_, String>(0))
        else {
            return Vec::new();
        };
        for list in rows.flatten() {
            looked += 1;
            for key in list.split(',').filter(|k| !k.is_empty()) {
                if let Some((known, _)) = CONCEPTS.iter().find(|(k, _)| *k == key) {
                    *counts.entry(known).or_default() += 1;
                }
            }
        }
    }
    let need = 2.max(looked.div_ceil(8));
    let mut out: Vec<(&'static str, usize)> =
        counts.into_iter().filter(|(_, n)| *n >= need).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    out.into_iter().take(4).map(|(k, _)| k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn things_are_shown_in_enough_of_the_photos() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO photo_concepts VALUES (1, 'beach,sea'), (2, 'beach,sunset'), (3, 'sea'),
             (4, ''), (5, 'dog'), (6, 'beach');",
        )
        .unwrap();
        assert_eq!(dominant(&conn, &[1, 2, 3, 4, 5, 6]), vec!["beach", "sea"]);
    }

    #[test]
    fn every_key_is_unique() {
        let keys: HashSet<&str> = CONCEPTS.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys.len(), CONCEPTS.len());
    }
}
