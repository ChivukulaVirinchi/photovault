//! What a photo shows (a birthday, a beach, a festival, a temple), worked
//! out once per photo and kept in `photo_scenes`, so titles can say "A
//! birthday at home" instead of "A Tuesday evening at home".
//!
//! Zero-shot like `junk`: each photo's visual-search vector is compared with
//! short descriptions of scenes and of ordinary photos, and a scene counts
//! only when it clearly wins. A photo that is nothing in particular is kept
//! with no scene, so it isn't looked at again.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use super::semantic::{cosine, SemanticModelRunner, SemanticSearchService};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scene {
    Birthday,
    Wedding,
    Festival,
    Temple,
    Beach,
    Mountains,
    Waterfall,
    Snow,
    Stage,
    Sports,
    Graduation,
    Feast,
    Park,
    Flight,
    Train,
    Road,
    Sunset,
    NightLights,
    Zoo,
    Museum,
}

impl Scene {
    pub const ALL: [Scene; 20] = [
        Scene::Birthday,
        Scene::Wedding,
        Scene::Festival,
        Scene::Temple,
        Scene::Beach,
        Scene::Mountains,
        Scene::Waterfall,
        Scene::Snow,
        Scene::Stage,
        Scene::Sports,
        Scene::Graduation,
        Scene::Feast,
        Scene::Park,
        Scene::Flight,
        Scene::Train,
        Scene::Road,
        Scene::Sunset,
        Scene::NightLights,
        Scene::Zoo,
        Scene::Museum,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Scene::Birthday => "birthday",
            Scene::Wedding => "wedding",
            Scene::Festival => "festival",
            Scene::Temple => "temple",
            Scene::Beach => "beach",
            Scene::Mountains => "mountains",
            Scene::Waterfall => "waterfall",
            Scene::Snow => "snow",
            Scene::Stage => "stage",
            Scene::Sports => "sports",
            Scene::Graduation => "graduation",
            Scene::Feast => "feast",
            Scene::Park => "park",
            Scene::Flight => "flight",
            Scene::Train => "train",
            Scene::Road => "road",
            Scene::Sunset => "sunset",
            Scene::NightLights => "night_lights",
            Scene::Zoo => "zoo",
            Scene::Museum => "museum",
        }
    }

    pub fn from_key(key: &str) -> Option<Scene> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// Scenes that make a moment on their own ("A birthday"), rather than
    /// only colouring a place ("Sunset in Goa").
    pub fn is_occasion(self) -> bool {
        matches!(
            self,
            Scene::Birthday
                | Scene::Wedding
                | Scene::Festival
                | Scene::Stage
                | Scene::Sports
                | Scene::Graduation
                | Scene::Feast
        )
    }

    /// A title for a moment with this scene, at `place` when known (a city
    /// away from home), or at home.
    pub fn title(self, place: Option<&str>, at_home: bool) -> String {
        self.title_varied(place, at_home, 0)
    }

    /// [`Scene::title`] in one of a few phrasings, chosen by `seed` (stable
    /// for a moment, so its title doesn't change between visits). Ten days
    /// at the beach shouldn't all be "By the sea".
    pub fn title_varied(self, place: Option<&str>, at_home: bool, seed: u64) -> String {
        let pick = |options: &[&'static str]| options[(seed % options.len() as u64) as usize];
        let at = |base: &str| match place {
            Some(city) => format!("{base} in {city}"),
            None if at_home && self.is_occasion() => format!("{base} at home"),
            None => base.to_string(),
        };
        let comma = |base: &str| match place {
            Some(city) => format!("{base}, {city}"),
            None => base.to_string(),
        };
        match self {
            Scene::Birthday => at(pick(&["A birthday", "Cake and candles"])),
            Scene::Wedding => at(pick(&["A wedding", "Wedding days"])),
            Scene::Festival => at(pick(&["Festival days", "Lights and celebrations"])),
            Scene::Temple => at(pick(&["At the temple", "A temple visit"])),
            Scene::Beach => match (pick(&["sea", "sand", "beach"]), place) {
                ("sea", Some(city)) => format!("By the sea in {city}"),
                ("sea", None) => "By the sea".into(),
                ("sand", _) => comma("Sand and sea"),
                _ => comma("A day at the beach"),
            },
            Scene::Mountains => comma(pick(&["Up in the hills", "Into the hills", "Mountain air"])),
            Scene::Waterfall => at(pick(&["By the water", "By the falls"])),
            Scene::Snow => at(pick(&["Snow days", "In the snow"])),
            Scene::Stage => at(pick(&["A night at the show", "Lights, stage, music"])),
            Scene::Sports => at(pick(&["Match day", "Game day"])),
            Scene::Graduation => at(pick(&["A big day", "Graduation day"])),
            Scene::Feast => at(pick(&["A feast", "Around the table"])),
            Scene::Park => at(pick(&["A day in the park", "Out in the park"])),
            Scene::Flight => match place {
                Some(city) => format!("Flying to {city}"),
                None => "Up in the air".into(),
            },
            Scene::Train => pick(&["On the train", "Window seat"]).into(),
            Scene::Road => pick(&["On the road", "Road trip"]).into(),
            Scene::Sunset => at(pick(&["Sunset", "Golden hour"])),
            Scene::NightLights => match place {
                Some(city) => format!("{city} {}", pick(&["by night", "after dark"])),
                None => pick(&["A night out", "Out after dark"]).into(),
            },
            Scene::Zoo => at("A day at the zoo"),
            Scene::Museum => at("A museum day"),
        }
    }
}

/// Bump when the descriptions change, so photos are looked at again.
const VERSION: &str = "1";
const VERSION_KEY: &str = "scenes.version";

const PROMPTS: &[(Option<Scene>, &str)] = &[
    (
        Some(Scene::Birthday),
        "a birthday party with a cake and candles",
    ),
    (Some(Scene::Birthday), "cutting a birthday cake"),
    (Some(Scene::Wedding), "a wedding ceremony"),
    (
        Some(Scene::Wedding),
        "a bride and groom at an Indian wedding",
    ),
    (
        Some(Scene::Festival),
        "a festival celebration with lights and decorations",
    ),
    (Some(Scene::Festival), "a Durga Puja pandal with an idol"),
    (Some(Scene::Festival), "Diwali lamps and fireworks"),
    (Some(Scene::Festival), "a colourful rangoli on the floor"),
    (Some(Scene::Festival), "people playing Holi with colours"),
    (Some(Scene::Temple), "a Hindu temple"),
    (Some(Scene::Temple), "people praying at a temple"),
    (Some(Scene::Beach), "a beach with the sea and waves"),
    (Some(Scene::Mountains), "mountains and valleys"),
    (Some(Scene::Mountains), "a view from a hill station"),
    (Some(Scene::Waterfall), "a waterfall"),
    (Some(Scene::Waterfall), "a river flowing over rocks"),
    (Some(Scene::Snow), "snow on the ground"),
    (Some(Scene::Stage), "a concert with a stage and lights"),
    (Some(Scene::Stage), "a dance performance on stage"),
    (Some(Scene::Sports), "people playing cricket"),
    (Some(Scene::Sports), "a sports match in a stadium"),
    (Some(Scene::Graduation), "a graduation ceremony"),
    (
        Some(Scene::Graduation),
        "students receiving an award on stage",
    ),
    (
        Some(Scene::Feast),
        "a family meal with many dishes on the table",
    ),
    (Some(Scene::Feast), "a dinner at a restaurant"),
    (Some(Scene::Park), "a picnic in a park"),
    (Some(Scene::Park), "a garden with flowers"),
    (Some(Scene::Flight), "an airplane at an airport"),
    (Some(Scene::Flight), "a view from an airplane window"),
    (Some(Scene::Train), "a train journey"),
    (Some(Scene::Train), "a railway station platform"),
    (Some(Scene::Road), "a road trip through the countryside"),
    (Some(Scene::Sunset), "a sunset sky"),
    (Some(Scene::NightLights), "city lights at night"),
    (Some(Scene::Zoo), "animals at a zoo"),
    (Some(Scene::Museum), "a museum exhibit"),
    (None, "a photo of a person"),
    (None, "a selfie"),
    (None, "a group photo of family and friends"),
    (None, "a photo of a room at home"),
    (None, "a photo of a building"),
    (None, "a photo of a city street"),
    (None, "a photo of food"),
    (None, "a photo of a document"),
    (None, "a screenshot"),
    (None, "a photo of an object"),
];

/// How much closer to a scene than to an ordinary photo a photo must be.
/// Conservative: a missing scene costs a plainer title, a wrong one costs
/// trust ("A wedding" for a Tuesday lunch).
const MARGIN: f32 = 0.02;

pub struct SceneModel {
    prompts: Vec<(Option<Scene>, Vec<f32>)>,
}

impl SceneModel {
    pub fn new(runner: &mut SemanticModelRunner) -> Result<Self, String> {
        let prompts = PROMPTS
            .iter()
            .map(|(scene, text)| Ok((*scene, runner.embed_text(text)?)))
            .collect::<Result<_, String>>()?;
        Ok(Self { prompts })
    }

    pub fn classify(&self, vector: &[f32]) -> Option<Scene> {
        let mut best_scene: Option<(Scene, f32)> = None;
        let mut best_plain = f32::MIN;
        for (scene, prompt) in &self.prompts {
            let score = cosine(vector, prompt);
            match scene {
                Some(scene) if best_scene.is_none_or(|(_, s)| score > s) => {
                    best_scene = Some((*scene, score))
                }
                None => best_plain = best_plain.max(score),
                _ => {}
            }
        }
        best_scene
            .filter(|(_, score)| *score - best_plain >= MARGIN)
            .map(|(scene, _)| scene)
    }
}

/// Label every indexed photo not labelled yet. Returns how many were.
pub fn label_pending(
    conn: &Connection,
    semantic: &SemanticSearchService,
    model: &SceneModel,
) -> Result<usize, String> {
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = ?1",
            [VERSION_KEY],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if version.as_deref() != Some(VERSION) {
        conn.execute_batch("DELETE FROM photo_scenes")
            .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO library_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![VERSION_KEY, VERSION],
        )
        .map_err(|e| e.to_string())?;
    }
    let done: HashSet<i64> = {
        let mut stmt = conn
            .prepare("SELECT photo_id FROM photo_scenes")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    let mut found: Vec<(i64, Option<Scene>)> = Vec::new();
    semantic
        .for_each_vector(conn, |id, trashed, vector| {
            if !trashed && !done.contains(&id) {
                found.push((id, model.classify(vector)));
            }
        })
        .map_err(|e| e.to_string())?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO photo_scenes (photo_id, scene) VALUES (?1, ?2)")
            .map_err(|e| e.to_string())?;
        for (id, scene) in &found {
            stmt.execute(params![id, scene.map(|s| s.key())])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(found.len())
}

/// The scene a set of photos is about, when enough of them show it: at
/// least two photos and a third of those labelled. Occasions (a birthday, a
/// wedding) win over settings (a sunset) when both qualify.
pub fn dominant(conn: &Connection, ids: &[i64]) -> Option<Scene> {
    let mut counts: HashMap<Scene, usize> = HashMap::new();
    let mut labelled = 0usize;
    for chunk in ids.chunks(900) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT scene FROM photo_scenes WHERE photo_id IN ({marks})");
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return None;
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(chunk), |r| {
            r.get::<_, Option<String>>(0)
        }) else {
            return None;
        };
        for scene in rows.flatten() {
            labelled += 1;
            if let Some(scene) = scene.as_deref().and_then(Scene::from_key) {
                *counts.entry(scene).or_default() += 1;
            }
        }
    }
    pick(&counts, labelled)
}

fn pick(counts: &HashMap<Scene, usize>, labelled: usize) -> Option<Scene> {
    let qualifies = |n: usize| n >= 2 && n * 3 >= labelled;
    let best = |occasion: bool| {
        counts
            .iter()
            .filter(|(s, n)| s.is_occasion() == occasion && qualifies(**n))
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.key().cmp(a.0.key())))
            .map(|(s, _)| *s)
    };
    best(true).or_else(|| best(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_needs_two_photos_and_a_third_of_them() {
        let mut counts = HashMap::new();
        counts.insert(Scene::Beach, 1);
        assert_eq!(pick(&counts, 2), None);
        counts.insert(Scene::Beach, 2);
        assert_eq!(pick(&counts, 9), None);
        assert_eq!(pick(&counts, 6), Some(Scene::Beach));
    }

    #[test]
    fn an_occasion_wins_over_a_setting() {
        let mut counts = HashMap::new();
        counts.insert(Scene::Sunset, 5);
        counts.insert(Scene::Birthday, 3);
        assert_eq!(pick(&counts, 9), Some(Scene::Birthday));
    }

    #[test]
    fn titles_read_naturally() {
        assert_eq!(Scene::Birthday.title(None, true), "A birthday at home");
        assert_eq!(Scene::Beach.title(Some("Goa"), false), "By the sea in Goa");
        assert_eq!(
            Scene::NightLights.title(Some("Pune"), false),
            "Pune by night"
        );
        assert_eq!(Scene::Sunset.title(None, true), "Sunset");
        for scene in Scene::ALL {
            assert_eq!(Scene::from_key(scene.key()), Some(scene));
        }
    }
}
