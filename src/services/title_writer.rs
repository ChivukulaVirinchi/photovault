//! Titles written by a small model trained for it (`tools/titles`), not
//! picked from phrases: given what Smriti knows about a set of photos, it
//! writes a few drafts; each is checked against those facts, and the first
//! that is true and unlike the titles around it is used, with names and
//! places filled in. Without the model (or when no draft holds up), callers
//! keep their plain title.
//!
//! The model never sees a name: people and places are slots
//! ({PERSON_1}, {PLACE}) filled in afterwards, so it can't invent anyone.
//! The same photos always get the same title (drafts are drawn with a seed
//! from the memory), and titles don't change between visits.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use chrono::{Datelike, NaiveDate, Timelike};
use ort::session::Session;
use rusqlite::Connection;

use crate::services::story::Facts;
use crate::services::{concepts, scenes::Scene};

const TONES: [&str; 5] = ["plain", "warm", "playful", "wistful", "poetic"];
const DRAFTS: usize = 6;
const TEMPERATURE: f32 = 0.8;
const TOP_P: f32 = 0.92;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const SEASONS: [&str; 5] = ["spring", "summer", "monsoon", "autumn", "winter"];
const SOUTHERN: [&str; 6] = [
    "Australia",
    "New Zealand",
    "Argentina",
    "Brazil",
    "South Africa",
    "Peru",
];
const MONSOON: [&str; 5] = ["India", "Nepal", "Sri Lanka", "Thailand", "Vietnam"];

/// What the model is told about a set of photos, and what fills its slots.
#[derive(Debug, Clone, Default)]
pub struct Moment {
    pub kind: &'static str,
    pub place: Option<(String, String)>,
    pub at_home: bool,
    pub abroad: bool,
    pub first_visit: bool,
    pub you: bool,
    pub back_after_years: Option<i64>,
    pub days: Option<i64>,
    pub years_ago: Option<i64>,
    pub span_years: Option<i64>,
    pub daypart: Option<&'static str>,
    pub weekday: Option<&'static str>,
    pub season: Option<&'static str>,
    pub month: Option<&'static str>,
    pub group: Option<&'static str>,
    pub people: Vec<String>,
    pub things: Vec<&'static str>,
    pub photos: usize,
}

impl Moment {
    /// The model's input, exactly as `tools/titles/facts.py` `serialize`.
    pub fn serialize(&self, tone: &str) -> String {
        let mut parts = vec![format!("kind={}", self.kind), format!("tone={tone}")];
        if self.place.is_some() {
            parts.push("place={PLACE}".into());
            parts.push("country={COUNTRY}".into());
        }
        for (on, flag) in [
            (self.at_home, "at_home"),
            (self.abroad, "abroad"),
            (self.first_visit, "first_visit"),
            (self.you, "you"),
        ] {
            if on {
                parts.push(flag.into());
            }
        }
        for (value, key) in [
            (self.back_after_years, "back_after_years"),
            (self.days, "days"),
            (self.years_ago, "years_ago"),
            (self.span_years, "span_years"),
        ] {
            if let Some(v) = value {
                parts.push(format!("{key}={v}"));
            }
        }
        for (value, key) in [
            (self.daypart, "daypart"),
            (self.weekday, "weekday"),
            (self.season, "season"),
            (self.month, "month"),
            (self.group, "group"),
        ] {
            if let Some(v) = value {
                parts.push(format!("{key}={v}"));
            }
        }
        if !self.people.is_empty() {
            let slots: Vec<String> = (1..=self.people.len())
                .map(|i| format!("{{PERSON_{i}}}"))
                .collect();
            parts.push(format!("people={}", slots.join(",")));
        }
        parts.push(format!("things={}", self.things.join(",")));
        parts.join(" | ")
    }

    /// Build what the model is told from what Smriti knows. `kind` is one the
    /// model was trained on (`facts.py` `KINDS`).
    pub fn gather(
        conn: &Connection,
        kind: &'static str,
        ids: &[i64],
        facts: &Facts,
        today: NaiveDate,
    ) -> Moment {
        let mut m = Moment {
            kind,
            photos: facts.photos,
            ..Moment::default()
        };
        let start = facts.start;
        if let Some(place) = facts.main_place() {
            m.place = Some((place.city.clone(), place.country.clone()));
            let away = facts.main_away_place().is_some() || kind == "trip";
            m.at_home = !away;
            if away {
                if let Some((_, home_country)) = &facts.home {
                    m.abroad = !home_country.is_empty() && &place.country != home_country;
                }
                if let Some(start) = start {
                    match last_visit_before(conn, &place.city, &place.country, start.date()) {
                        None if has_history(conn, start.date())
                            && matches!(kind, "trip" | "day_out" | "gathering" | "birthday") =>
                        {
                            m.first_visit = true
                        }
                        None => {}
                        Some(year) => {
                            let gap = start.year() as i64 - year as i64;
                            if gap >= 2 {
                                m.back_after_years = Some(gap);
                            }
                        }
                    }
                }
            }
        }
        if let Some(start) = start {
            let date = start.date();
            if matches!(
                kind,
                "day_out" | "gathering" | "birthday" | "on_this_day" | "week_back"
            ) {
                m.daypart = Some(daypart(start.hour()));
                m.weekday = Some(WEEKDAYS[date.weekday().num_days_from_monday() as usize]);
            }
            m.month = Some(MONTHS[date.month0() as usize]);
            m.season = Some(season(
                date.month0(),
                m.place.as_ref().map(|p| p.1.as_str()),
            ));
            if matches!(
                kind,
                "on_this_day"
                    | "month_back"
                    | "week_back"
                    | "person_story"
                    | "together"
                    | "place_story"
            ) {
                m.years_ago = Some((today.year() - date.year()).max(1) as i64);
            }
            if let Some(end) = facts.end {
                if kind == "trip" {
                    m.days = Some(((end.date() - date).num_days() + 1).max(2));
                }
                if matches!(kind, "person_story" | "together" | "place_story") {
                    m.span_years = Some((end.year() - date.year() + 1).max(2) as i64);
                }
            }
        }
        // Someone named "You" is the user: said as `you`, not a name.
        let regulars = facts.regulars(0.25, 4);
        let named_you = regulars.iter().any(|n| n.eq_ignore_ascii_case("you"));
        m.people = regulars
            .into_iter()
            .filter(|n| !n.eq_ignore_ascii_case("you"))
            .take(3)
            .map(str::to_string)
            .collect();
        m.you = named_you || you_are_in(conn, ids);
        // Only people the library knows are counted, so none known says
        // nothing about who was there.
        m.group = match facts.faces {
            0 => None,
            1 => Some("alone"),
            2 => Some("two"),
            3..=5 => Some("small group"),
            6..=12 => Some("big group"),
            _ => Some("crowd"),
        };
        m.things = concepts::dominant(conn, ids);
        if m.things.is_empty() {
            if let Some(thing) = facts.scene.and_then(scene_thing) {
                m.things.push(thing);
            }
        }
        m
    }

    fn allowed_numbers(&self) -> HashSet<i64> {
        [
            self.days,
            self.years_ago,
            self.span_years,
            self.back_after_years,
            Some(self.photos as i64),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// The year of the last visit to a place at least a month before `before`.
fn last_visit_before(
    conn: &Connection,
    city: &str,
    country: &str,
    before: NaiveDate,
) -> Option<i32> {
    let cutoff = (before - chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string();
    conn.query_row(
        "SELECT CAST(substr(MAX(date_taken), 1, 4) AS INTEGER) FROM photos
          WHERE location_city = ?1 AND COALESCE(location_country, '') = ?2
            AND date_taken < ?3 AND is_trashed = FALSE",
        rusqlite::params![city, country, cutoff],
        |r| r.get::<_, Option<i32>>(0),
    )
    .ok()
    .flatten()
}

/// Whether the library goes back a year before `date`: only then can a
/// place with no earlier photos be called a first visit.
fn has_history(conn: &Connection, date: NaiveDate) -> bool {
    let year_before = (date - chrono::Duration::days(365))
        .format("%Y-%m-%d")
        .to_string();
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM photos WHERE date_taken < ?1 AND is_trashed = FALSE)",
        [year_before],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

/// Whether the user (if they said which person they are) is prominent in a
/// good share of the photos.
fn you_are_in(conn: &Connection, ids: &[i64]) -> bool {
    let Ok(Some(you)) = crate::services::circle::you(conn) else {
        return false;
    };
    let ids: Vec<i64> = ids.iter().take(900).copied().collect();
    if ids.is_empty() {
        return false;
    }
    let marks = vec!["?"; ids.len()].join(",");
    let n: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(DISTINCT f.photo_id) FROM faces f
                  WHERE f.cluster_id = {you} AND f.photo_id IN ({marks}) AND {}",
                crate::services::circle::PROMINENT
            ),
            rusqlite::params_from_iter(ids.iter()),
            |r| r.get(0),
        )
        .unwrap_or(0);
    n as usize * 4 >= ids.len()
}

fn daypart(hour: u32) -> &'static str {
    match hour {
        0..=4 => "night",
        5..=7 => "early morning",
        8..=11 => "morning",
        12..=16 => "afternoon",
        17..=20 => "evening",
        _ => "night",
    }
}

/// As `facts.py` `season`: where the photos were taken decides it.
fn season(month0: u32, country: Option<&str>) -> &'static str {
    if country.is_some_and(|c| MONSOON.contains(&c)) && (5..=8).contains(&month0) {
        return "monsoon";
    }
    let m = if country.is_some_and(|c| SOUTHERN.contains(&c)) {
        (month0 + 6) % 12
    } else {
        month0
    };
    [
        "winter", "winter", "spring", "spring", "spring", "summer", "summer", "summer", "autumn",
        "autumn", "autumn", "winter",
    ][m as usize]
}

fn scene_thing(scene: Scene) -> Option<&'static str> {
    Some(match scene {
        Scene::Birthday => "cake",
        Scene::Wedding => "wedding",
        Scene::Festival => "festival lights",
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
        Scene::Flight => "airplane window",
        Scene::Train => "train",
        Scene::Road => "road",
        Scene::Sunset => "sunset",
        Scene::NightLights => "city lights",
        Scene::Zoo => "zoo",
        Scene::Museum => "museum",
    })
}

// ---------- the model ----------

pub struct TitleWriter {
    session: Mutex<Session>,
    src: HashMap<String, i64>,
    tgt: Vec<String>,
    max_tgt: usize,
    /// Every word the model learned from: a draft with any other word is
    /// misspelt (it writes a letter at a time) and isn't used.
    words: HashSet<String>,
}

const PAD: usize = 0;
const BOS: usize = 1;
const EOS: usize = 2;
const UNK: usize = 3;

fn model_files() -> Option<(PathBuf, PathBuf)> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("SMRITI_TITLES_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    dirs.extend(
        crate::bootstrap::asset_roots()
            .into_iter()
            .map(|r| r.join("models").join("titles")),
    );
    dirs.into_iter()
        .map(|d| (d.join("titles.onnx"), d.join("titles_vocab.json")))
        .find(|(m, v)| m.is_file() && v.is_file())
}

/// The writer, loaded once; `None` when the model isn't installed.
pub fn writer() -> Option<&'static TitleWriter> {
    // Tests check behaviour around the writer, not what a model wrote.
    if cfg!(test) {
        return None;
    }
    static WRITER: OnceLock<Option<TitleWriter>> = OnceLock::new();
    WRITER
        .get_or_init(|| match TitleWriter::load() {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::info!("titles written from facts only: {e}");
                None
            }
        })
        .as_ref()
}

impl TitleWriter {
    fn load() -> Result<Self, String> {
        let (model, vocab) = model_files().ok_or("title model not installed")?;
        crate::ml::runtime::OnnxRuntime::init().map_err(|e| e.to_string())?;
        let session = crate::ml::runtime::OnnxRuntime::load_cpu_model_for_interactive(&model)
            .map_err(|e| format!("title model load failed: {e}"))?;
        let vocab: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&vocab).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        let list = |key: &str| -> Vec<String> {
            vocab[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let src = list("src")
            .into_iter()
            .enumerate()
            .map(|(i, t)| (t, i as i64))
            .collect();
        let tgt = list("tgt");
        if tgt.len() <= UNK {
            return Err("title vocabulary is empty".into());
        }
        let max_tgt = vocab["max_tgt"].as_u64().unwrap_or(72) as usize;
        let words = list("words").into_iter().collect();
        Ok(Self {
            session: Mutex::new(session),
            src,
            tgt,
            max_tgt,
            words,
        })
    }

    fn encode(&self, src: &str) -> Vec<i64> {
        let mut out = Vec::new();
        for part in src.split(" | ") {
            match part.split_once('=') {
                None => out.push(part.to_string()),
                Some((key, value)) if key == "people" || key == "things" => {
                    out.push(key.to_string());
                    out.extend(
                        value
                            .split(',')
                            .filter(|v| !v.is_empty())
                            .map(|v| format!("{key}:{v}")),
                    );
                }
                Some((key, value)) => out.push(format!("{key}:{value}")),
            }
        }
        out.iter().map(|t| *self.src.get(t).unwrap_or(&1)).collect()
    }

    /// Several drafts for `src`, drawn with `seed`, each with how sure the
    /// model was of it (mean log-probability per token).
    fn drafts(
        &self,
        src: &str,
        seed: u64,
        banned: &HashSet<usize>,
    ) -> Result<Vec<(String, f32)>, String> {
        let src_ids = self.encode(src);
        let n = DRAFTS;
        let mut rng = SplitMix(seed);
        let mut seqs: Vec<Vec<i64>> = vec![vec![BOS as i64]; n];
        let mut done = vec![false; n];
        let mut sure = vec![0f32; n];
        let mut session = self.session.lock().map_err(|_| "title model busy")?;
        for _ in 0..self.max_tgt - 1 {
            if done.iter().all(|d| *d) {
                break;
            }
            let t = seqs[0].len();
            let src_flat: Vec<i64> = (0..n).flat_map(|_| src_ids.iter().copied()).collect();
            let tgt_flat: Vec<i64> = seqs.iter().flat_map(|s| s.iter().copied()).collect();
            let src_t = ort::value::TensorRef::<i64>::from_array_view((
                vec![n as i64, src_ids.len() as i64],
                src_flat.as_slice(),
            ))
            .map_err(|e| e.to_string())?;
            let tgt_t = ort::value::TensorRef::<i64>::from_array_view((
                vec![n as i64, t as i64],
                tgt_flat.as_slice(),
            ))
            .map_err(|e| e.to_string())?;
            let outputs = session
                .run(ort::inputs!["src" => src_t, "tgt" => tgt_t])
                .map_err(|e| e.to_string())?;
            let (_, logits) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| e.to_string())?;
            let v = self.tgt.len();
            for (i, seq) in seqs.iter_mut().enumerate() {
                if done[i] {
                    seq.push(PAD as i64);
                    continue;
                }
                let row = &logits[i * v..(i + 1) * v];
                let (next, p) = sample(row, banned, &mut rng);
                sure[i] += p.max(1e-9).ln();
                if next == EOS {
                    done[i] = true;
                    seq.push(PAD as i64);
                } else {
                    seq.push(next as i64);
                }
            }
        }
        Ok(seqs
            .into_iter()
            .zip(sure)
            .map(|(s, sure)| {
                let ids: Vec<i64> = s
                    .into_iter()
                    .skip(1)
                    .take_while(|&id| id as usize != PAD)
                    .collect();
                let text = ids
                    .iter()
                    .map(|&id| self.tgt[id as usize].as_str())
                    .collect::<String>();
                (text, sure / (ids.len() + 1) as f32)
            })
            .collect())
    }

    /// The model's input for `moment` (tone chosen by `seed`), and the
    /// tokens it may not write: slots the moment can't fill.
    fn plan(&self, moment: &Moment, seed: u64) -> (String, HashSet<usize>) {
        let tone = pick_tone(moment.kind, seed);
        let mut banned: HashSet<usize> = [PAD, BOS, UNK].into_iter().collect();
        for (i, token) in self.tgt.iter().enumerate() {
            let usable = match token.as_str() {
                "{PLACE}" | "{COUNTRY}" => moment.place.is_some(),
                t if t.starts_with("{PERSON_") => t[8..t.len() - 1]
                    .parse::<usize>()
                    .is_ok_and(|n| n >= 1 && n <= moment.people.len()),
                _ => true,
            };
            if !usable {
                banned.insert(i);
            }
        }
        (moment.serialize(tone), banned)
    }

    /// The draft to use: true to the facts, well written, naming the people
    /// a story is about, and the one the model was surest of of those not
    /// like a title nearby.
    fn choose(
        &self,
        moment: &Moment,
        drafts: Vec<(String, f32)>,
        avoid: &[String],
    ) -> Option<String> {
        let about_people = matches!(moment.kind, "person_story" | "together" | "birthday")
            && !moment.people.is_empty();
        let mut good: Vec<(String, f32)> = drafts
            .into_iter()
            .filter(|(d, _)| true_to(d, moment) && self.well_written(d))
            .filter(|(d, _)| !about_people || d.contains("{PERSON_1}"))
            .collect();
        good.sort_by(|a, b| b.1.total_cmp(&a.1));
        let good: Vec<String> = good.into_iter().map(|(d, _)| fill(&d, moment)).collect();
        let fresh = good.iter().find(|t| avoid.iter().all(|a| !alike(t, a)));
        fresh.or(good.first()).cloned()
    }

    /// A title for `moment`, unlike any in `avoid`; `None` when no draft
    /// holds up. Not saved: [`title_for`] is what the app uses.
    pub fn write(&self, moment: &Moment, seed: u64, avoid: &[String]) -> Option<String> {
        if moment.things.is_empty() {
            return None;
        }
        let (src, banned) = self.plan(moment, seed);
        let drafts = self.drafts(&src, seed, &banned).ok()?;
        debug_drafts(&src, &drafts, moment, self);
        self.choose(moment, drafts, avoid)
    }

    /// Identifies this model, so drafts saved by another one are not reused.
    fn id(&self) -> String {
        format!("{}:{}", self.tgt.len(), self.words.len())
    }
}

fn debug_drafts(src: &str, drafts: &[(String, f32)], moment: &Moment, writer: &TitleWriter) {
    if std::env::var_os("SMRITI_TITLES_DEBUG").is_none() {
        return;
    }
    eprintln!("  facts: {src}");
    for (d, sure) in drafts {
        eprintln!(
            "    {:5.2} {}{} {d}",
            sure,
            if true_to(d, moment) { "T" } else { "-" },
            if writer.well_written(d) { "W" } else { "-" }
        );
    }
}

impl TitleWriter {
    /// Real words only, none repeated, no slot twice.
    fn well_written(&self, draft: &str) -> bool {
        well_written(draft, &self.words)
    }
}

fn well_written(draft: &str, known: &HashSet<String>) -> bool {
    let mut slots = HashSet::new();
    let mut plain = String::new();
    let mut rest = draft;
    while let Some(start) = rest.find('{') {
        plain.push_str(&rest[..start]);
        plain.push(' ');
        let Some(end) = rest[start..].find('}') else {
            return false;
        };
        if !slots.insert(&rest[start..start + end + 1]) {
            return false;
        }
        rest = &rest[start + end + 1..];
    }
    plain.push_str(rest);
    let lower = plain.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_ascii_alphabetic() || c == '\''))
        .map(|w| w.trim_matches('\''))
        .map(|w| w.strip_suffix("'s").unwrap_or(w))
        .filter(|w| !w.is_empty())
        .collect();
    if !known.is_empty() && words.iter().any(|w| !known.contains(*w)) {
        return false;
    }
    let mut seen = HashSet::new();
    const SMALL: [&str; 14] = [
        "a", "an", "the", "and", "of", "in", "on", "to", "with", "at", "by", "for", "is", "it",
    ];
    words
        .iter()
        .filter(|w| !SMALL.contains(w))
        .all(|w| seen.insert(*w))
        && words.windows(2).all(|p| p[0] != p[1])
}

/// Wistful for looking back, anything for the rest, steady per memory.
fn pick_tone(kind: &str, seed: u64) -> &'static str {
    let weights: [u64; 5] = match kind {
        "on_this_day" | "week_back" | "month_back" | "person_story" | "together"
        | "place_story" => [1, 3, 2, 4, 3],
        _ => [2, 3, 3, 2, 3],
    };
    let total: u64 = weights.iter().sum();
    let mut r = SplitMix(seed ^ 0x9e37_79b9).next() % total;
    for (tone, w) in TONES.iter().zip(weights) {
        if r < w {
            return tone;
        }
        r -= w;
    }
    "plain"
}

/// Top-p sampling at [`TEMPERATURE`], never a banned token.
fn sample(logits: &[f32], banned: &HashSet<usize>, rng: &mut SplitMix) -> (usize, f32) {
    let mut items: Vec<(usize, f32)> = logits
        .iter()
        .enumerate()
        .filter(|(i, _)| !banned.contains(i))
        .map(|(i, l)| (i, l / TEMPERATURE))
        .collect();
    let max = items.iter().map(|x| x.1).fold(f32::MIN, f32::max);
    let mut total = 0.0;
    for item in &mut items {
        item.1 = (item.1 - max).exp();
        total += item.1;
    }
    items.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut kept = Vec::new();
    let mut mass = 0.0;
    for (i, p) in items {
        let p = p / total;
        if mass >= TOP_P && !kept.is_empty() {
            break;
        }
        mass += p;
        kept.push((i, p));
    }
    let mut r = (rng.next() as f64 / u64::MAX as f64) as f32 * mass;
    for (i, p) in &kept {
        if r < *p {
            return (*i, *p);
        }
        r -= p;
    }
    kept.last().map(|k| (k.0, k.1)).unwrap_or((EOS, 1.0))
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '{' || c == '}' || c == '_'))
        .filter(|w| !w.is_empty())
        .map(|w| w.trim_end_matches("'s").to_string())
        .collect()
}

fn has_phrase(words: &[String], phrase: &str) -> bool {
    let p: Vec<&str> = phrase.split(' ').collect();
    words
        .windows(p.len())
        .any(|w| w.iter().zip(&p).all(|(a, b)| a == b))
}

/// A draft says only what the moment supports (as `tools/titles/check.py`).
fn true_to(draft: &str, m: &Moment) -> bool {
    let w = words(draft);
    if !(2..=9).contains(&w.len()) || draft.contains("<unk>") {
        return false;
    }
    if w.iter()
        .any(|x| matches!(x.as_str(), "i" | "i'm" | "me" | "my" | "mine"))
    {
        return false;
    }
    if !m.you
        && w.iter()
            .any(|x| matches!(x.as_str(), "we" | "our" | "us" | "we're"))
    {
        return false;
    }
    // The group is a fact to write from, not words to copy.
    if ["big group", "small group"]
        .iter()
        .any(|g| has_phrase(&w, g))
    {
        return false;
    }
    for (key, _) in concepts::CONCEPTS {
        if !m.things.contains(key) && has_phrase(&w, key) {
            return false;
        }
    }
    let lower = |o: Option<&str>| o.map(str::to_lowercase).unwrap_or_default();
    for (list, own) in [
        (&MONTHS[..], lower(m.month)),
        (&WEEKDAYS[..], lower(m.weekday)),
        (&SEASONS[..], lower(m.season)),
    ] {
        if list
            .iter()
            .any(|x| x.to_lowercase() != own && has_phrase(&w, &x.to_lowercase()))
        {
            return false;
        }
    }
    let part = lower(m.daypart);
    for p in ["morning", "afternoon", "evening", "night", "tonight"] {
        if has_phrase(&w, p)
            && !part.contains(p)
            && !(p == "night" && m.things.contains(&"night out"))
        {
            return false;
        }
    }
    let allowed = m.allowed_numbers();
    for x in &w {
        let n = match x.as_str() {
            "two" => Some(2),
            "three" => Some(3),
            "four" => Some(4),
            "five" => Some(5),
            "six" => Some(6),
            "seven" => Some(7),
            "eight" => Some(8),
            "nine" => Some(9),
            "ten" => Some(10),
            "eleven" => Some(11),
            "twelve" => Some(12),
            "fifteen" => Some(15),
            "twenty" => Some(20),
            "forty" => Some(40),
            "sixty" => Some(60),
            "hundred" => Some(100),
            d if d.chars().all(|c| c.is_ascii_digit()) => d.parse().ok(),
            _ => None,
        };
        if n.is_some_and(|n| !allowed.contains(&n)) {
            return false;
        }
    }
    true
}

fn fill(draft: &str, m: &Moment) -> String {
    let mut out = draft.to_string();
    if let Some((city, country)) = &m.place {
        out = out.replace("{PLACE}", city).replace("{COUNTRY}", country);
    }
    for (i, name) in m.people.iter().enumerate() {
        out = out.replace(&format!("{{PERSON_{}}}", i + 1), name);
    }
    let mut chars = out.trim().chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => out,
    }
}

/// Mostly the same words.
fn alike(a: &str, b: &str) -> bool {
    let a: HashSet<String> = words(a).into_iter().collect();
    let b: HashSet<String> = words(b).into_iter().collect();
    let shared = a.intersection(&b).count();
    shared * 2 > a.len().min(b.len()).max(1)
}

/// A small seeded generator: the same memory draws the same drafts.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// A stable seed from any text (a memory's id).
pub fn seed_of(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// How long a screen may spend writing titles before the rest are left
/// to the background (and the screen shows plain ones meanwhile).
pub struct Budget {
    until: std::time::Instant,
}

impl Budget {
    pub fn new(time: std::time::Duration) -> Self {
        Self {
            until: std::time::Instant::now() + time,
        }
    }

    fn left(&self) -> bool {
        std::time::Instant::now() < self.until
    }
}

/// A model-written title for these photos, or `None` to keep the plain one.
/// Drafts are written once and kept in the library (`written_titles`), so
/// the same photos with the same facts never cost the model again. When
/// `budget` has run out, the drafts are written in the background and
/// `None` is returned for now; [`on_written`] says when they're ready.
pub fn title_for(
    conn: &Connection,
    kind: &'static str,
    ids: &[i64],
    today: NaiveDate,
    key: &str,
    avoid: &[String],
    budget: &Budget,
) -> Option<String> {
    writer()?;
    title_from(
        conn,
        kind,
        ids,
        &Facts::gather(conn, ids),
        today,
        key,
        avoid,
        budget,
    )
}

/// [`title_for`], with the facts already gathered.
#[allow(clippy::too_many_arguments)]
pub fn title_from(
    conn: &Connection,
    kind: &'static str,
    ids: &[i64],
    facts: &Facts,
    today: NaiveDate,
    key: &str,
    avoid: &[String],
    budget: &Budget,
) -> Option<String> {
    let writer = writer()?;
    let moment = Moment::gather(conn, kind, ids, facts, today);
    if moment.things.is_empty() {
        return None;
    }
    let seed = seed_of(key);
    let (src, banned) = writer.plan(&moment, seed);
    let cache_key = format!("{:016x}", seed_of(&format!("{}|{src}|{seed}", writer.id())));
    let drafts = match saved(conn, &cache_key) {
        Some(drafts) => drafts,
        None if budget.left() => {
            let drafts = writer.drafts(&src, seed, &banned).ok()?;
            save(conn, &cache_key, &drafts);
            debug_drafts(&src, &drafts, &moment, writer);
            drafts
        }
        None => {
            later(conn, kind, ids, today, key);
            return None;
        }
    };
    writer.choose(&moment, drafts, avoid)
}

fn saved(conn: &Connection, key: &str) -> Option<Vec<(String, f32)>> {
    let text: String = conn
        .query_row(
            "SELECT drafts FROM written_titles WHERE key = ?1",
            [key],
            |r| r.get(0),
        )
        .ok()?;
    Some(
        text.lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(sure, d)| (d.to_string(), sure.parse().unwrap_or(-9.0)))
            .collect(),
    )
}

fn save(conn: &Connection, key: &str, drafts: &[(String, f32)]) {
    let text: Vec<String> = drafts.iter().map(|(d, s)| format!("{s}\t{d}")).collect();
    let _ = conn.execute(
        "INSERT OR REPLACE INTO written_titles (key, drafts) VALUES (?1, ?2)",
        rusqlite::params![key, text.join("\n")],
    );
}

struct Job {
    db: PathBuf,
    kind: &'static str,
    ids: Vec<i64>,
    today: NaiveDate,
    key: String,
}

static ON_WRITTEN: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Called (on a background thread) when titles left for later are written,
/// so the app can show them.
pub fn on_written(callback: impl Fn() + Send + Sync + 'static) {
    let _ = ON_WRITTEN.set(Box::new(callback));
}

/// Write these drafts on the background writer, one at a time.
fn later(conn: &Connection, kind: &'static str, ids: &[i64], today: NaiveDate, key: &str) {
    static QUEUE: OnceLock<Mutex<std::sync::mpsc::Sender<Job>>> = OnceLock::new();
    static PENDING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let Some(db) = conn.path().filter(|p| !p.is_empty()).map(PathBuf::from) else {
        return;
    };
    let pending = PENDING.get_or_init(Default::default);
    if !pending
        .lock()
        .map(|mut p| p.insert(key.to_string()))
        .unwrap_or(false)
    {
        return;
    }
    let queue = QUEUE.get_or_init(|| {
        let (send, receive) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("title-writer".into())
            .spawn(move || {
                let long = std::time::Duration::from_secs(3600);
                while let Ok(job) = receive.recv() {
                    if let Ok(conn) = Connection::open(&job.db) {
                        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
                        title_for(
                            &conn,
                            job.kind,
                            &job.ids,
                            job.today,
                            &job.key,
                            &[],
                            &Budget::new(long),
                        );
                    }
                    if let Ok(mut p) = pending.lock() {
                        p.remove(&job.key);
                        if p.is_empty() {
                            if let Some(callback) = ON_WRITTEN.get() {
                                callback();
                            }
                        }
                    }
                }
            })
            .expect("title writer thread");
        Mutex::new(send)
    });
    if let Ok(send) = queue.lock() {
        let _ = send.send(Job {
            db,
            kind,
            ids: ids.to_vec(),
            today,
            key: key.to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment() -> Moment {
        Moment {
            kind: "trip",
            place: Some(("Goa".into(), "India".into())),
            abroad: false,
            first_visit: true,
            days: Some(4),
            season: Some("winter"),
            month: Some("December"),
            group: Some("small group"),
            people: vec!["Meera".into()],
            things: vec!["beach", "sunset"],
            photos: 40,
            ..Moment::default()
        }
    }

    #[test]
    fn serializes_as_training_did() {
        assert_eq!(
            moment().serialize("warm"),
            "kind=trip | tone=warm | place={PLACE} | country={COUNTRY} | first_visit | days=4 | \
             season=winter | month=December | group=small group | people={PERSON_1} | things=beach,sunset"
        );
    }

    #[test]
    fn drafts_must_be_true_to_the_moment() {
        let m = moment();
        assert!(true_to("Four days of {PLACE} sunsets", &m));
        assert!(true_to("{PERSON_1} and the last light", &m));
        assert!(!true_to("Snow in {PLACE}", &m)); // not shown
        assert!(!true_to("A March week in {PLACE}", &m)); // wrong month
        assert!(!true_to("Three days by the beach", &m)); // wrong number
        assert!(!true_to("My favourite beach", &m)); // Smriti isn't the one remembering
        assert!(!true_to("Our December beach", &m)); // the user isn't in it
        assert!(!true_to("Sunset", &m)); // too short
        assert!(!true_to("Sunset, small group", &m)); // a label, not a title
        assert_eq!(fill("{PERSON_1} in {PLACE}", &m), "Meera in Goa");
    }

    #[test]
    fn drafts_must_be_well_written() {
        let known: HashSet<String> = ["sweets", "and", "colours", "the", "road", "to", "you"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(well_written("Sweets and colours", &known));
        assert!(well_written("The road to {PLACE}", &known));
        assert!(!well_written("Sweets behing colours", &known)); // misspelt
        assert!(!well_written("The road road", &known));
        assert!(!well_written("Sweets and the sweets", &known));
        assert!(!well_written("You and you", &known));
        assert!(!well_written("{PLACE} to {PLACE}", &known));
    }

    /// The installed model, end to end: `cargo test -- --ignored writes_with_the_model --nocapture`.
    #[test]
    #[ignore]
    fn writes_with_the_model() {
        let writer = TitleWriter::load().expect("model installed in models/titles");
        let mut written = Vec::new();
        for (i, things) in [
            vec!["beach", "sunset"],
            vec!["cake", "candles"],
            vec!["mountains", "mist"],
            vec!["rain", "tea"],
        ]
        .into_iter()
        .enumerate()
        {
            let m = Moment { things, ..moment() };
            let started = std::time::Instant::now();
            let t = writer.write(&m, seed_of(&format!("trip-{i}")), &written);
            println!(
                "{:?} -> {t:?} ({} ms)",
                m.things,
                started.elapsed().as_millis()
            );
            assert!(t.as_deref().is_some_and(|t| !t.contains('{')));
            written.push(t.unwrap());
        }
    }

    #[test]
    fn seasons_follow_the_place() {
        assert_eq!(season(6, Some("India")), "monsoon");
        assert_eq!(season(6, Some("France")), "summer");
        assert_eq!(season(6, Some("Australia")), "winter");
    }

    #[test]
    fn same_words_are_alike() {
        assert!(alike("Goa sunsets with Meera", "Sunsets with Meera in Goa"));
        assert!(!alike("Goa sunsets with Meera", "The long road north"));
    }
}
