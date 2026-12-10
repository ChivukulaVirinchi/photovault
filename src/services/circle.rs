//! Who matters in a library, and who is only passing through.
//!
//! Face recognition finds everyone: the friend beside you, and the stranger
//! forty metres behind. Counting them the same filled People with passers-by,
//! asked the user to verify thousands of faces, and let a distant relative at
//! the edge of a family photo keep that photo out of memories.
//!
//! So a face is *prominent* when the photo is about them: big enough, not
//! dwarfed by the main faces, and not a blur behind a sharp subject (see
//! [`PROMINENT`]). Someone is *close* (your people) when they are named, are
//! you, or are prominent on at least [`CLOSE_DAYS`] different days or in
//! [`CLOSE_PHOTOS`] photos; everyone
//! else is folded away as "others" and never asked about. The user can set a
//! person aside ("not someone I keep up with"): their face is then ignored
//! everywhere, while every photo they appear in stays.
//!
//! Nothing here is assumed about the user's life: which person is them and
//! when someone's birthday is are *asked*, once, and only when the photos
//! make a strong case ([`you_candidate`], [`birthday_candidates`]).

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension, Transaction};

/// SQL that is true when the face `f` is one the photo is about. A face the
/// user confirmed always is. Otherwise it must cover at least 0.25% of the
/// frame (a face about a twentieth of the width), be at least a quarter the
/// size of the photo's largest face, and not be a blur (sharpness < 60)
/// behind a sharp face (>= 150; see `collage_picks`).
pub const PROMINENT: &str = "(COALESCE(f.user_confirmed, 0) = 1 OR (
    f.bbox_width * f.bbox_height >= 0.0025
    AND f.bbox_width * f.bbox_height * 4.0 >= (
        SELECT MAX(g.bbox_width * g.bbox_height) FROM faces g
         WHERE g.photo_id = f.photo_id AND COALESCE(g.user_confirmed, 0) >= 0)
    AND NOT (f.sharpness IS NOT NULL AND f.sharpness < 60 AND EXISTS (
        SELECT 1 FROM faces g WHERE g.photo_id = f.photo_id AND g.sharpness >= 150))))";

/// Prominent on this many different days makes someone one of your people.
pub const CLOSE_DAYS: i64 = 3;
/// So does being prominent in this many photos, on any days: the cousin
/// front and centre in 23 photos of one trip is one of your people too.
pub const CLOSE_PHOTOS: i64 = 5;

/// What is known about one person.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    pub named: bool,
    /// Different days they're prominent in a photo.
    pub prominent_days: i64,
    /// Photos they're prominent in.
    pub prominent_photos: i64,
    pub set_aside: bool,
    pub is_you: bool,
    /// "MM-DD", once the user confirmed it.
    pub birthday: Option<String>,
}

impl Standing {
    /// One of your people: shown first, talked about in titles, asked about.
    pub fn close(&self) -> bool {
        !self.set_aside
            && (self.is_you
                || self.named
                || self.prominent_days >= CLOSE_DAYS
                || self.prominent_photos >= CLOSE_PHOTOS)
    }
}

/// Every person's standing.
pub fn standings(conn: &Connection) -> rusqlite::Result<HashMap<i64, Standing>> {
    standings_for(conn, None)
}

pub fn standings_for(
    conn: &Connection,
    person: Option<i64>,
) -> rusqlite::Result<HashMap<i64, Standing>> {
    let mut out: HashMap<i64, Standing> = HashMap::new();
    {
        let filter = if person.is_some() {
            "WHERE c.id = ?1"
        } else {
            ""
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT c.id, COALESCE(TRIM(c.name), '') != '',
                    COALESCE(m.set_aside, 0), COALESCE(m.is_you, 0), m.birthday
               FROM face_clusters c LEFT JOIN person_marks m ON m.cluster_id = c.id {filter}",
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(person), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                Standing {
                    named: r.get(1)?,
                    prominent_days: 0,
                    prominent_photos: 0,
                    set_aside: r.get::<_, i64>(2)? != 0,
                    is_you: r.get::<_, i64>(3)? != 0,
                    birthday: r.get(4)?,
                },
            ))
        })?;
        for row in rows {
            let (id, s) = row?;
            out.insert(id, s);
        }
    }
    let filter = if person.is_some() {
        "AND f.cluster_id = ?1"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT f.cluster_id, COUNT(DISTINCT substr(p.date_taken, 1, 10)), COUNT(DISTINCT p.id)
           FROM faces f JOIN photos p ON p.id = f.photo_id
          WHERE f.cluster_id IS NOT NULL AND p.is_trashed = FALSE
            AND COALESCE(f.user_confirmed, 0) >= 0 AND {PROMINENT} {filter}
          GROUP BY f.cluster_id"
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(person), |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (id, days, photos) = row?;
        if let Some(s) = out.get_mut(&id) {
            s.prominent_days = days;
            s.prominent_photos = photos;
        }
    }
    Ok(out)
}

/// Your people's ids.
pub fn close_people(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    let mut ids: Vec<i64> = standings(conn)?
        .into_iter()
        .filter(|(_, s)| s.close())
        .map(|(id, _)| id)
        .collect();
    ids.sort_unstable();
    Ok(ids)
}

fn mark(conn: &Connection, cluster: i64, column: &str, value: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO person_marks (cluster_id) VALUES (?1) ON CONFLICT(cluster_id) DO NOTHING",
        [cluster],
    )?;
    conn.execute(
        &format!("UPDATE person_marks SET {column} = ?2 WHERE cluster_id = ?1"),
        params![cluster, value],
    )?;
    // A person the user said something about stays one person when
    // faces are regrouped, so what they said stays with them.
    conn.execute(
        "UPDATE face_clusters SET user_kept = 1 WHERE id = ?1",
        [cluster],
    )?;
    Ok(())
}

/// Set someone aside (or bring them back). Their photos are untouched.
pub fn set_aside(conn: &Connection, cluster: i64, aside: bool) -> rusqlite::Result<()> {
    mark(conn, cluster, "set_aside", aside as i64)
}

/// The user said this person is them (only one person can be).
pub fn set_you(conn: &Connection, cluster: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE person_marks SET is_you = 0 WHERE cluster_id != ?1",
        [cluster],
    )?;
    mark(conn, cluster, "is_you", 1)?;
    conn.execute(
        "UPDATE person_marks SET set_aside = 0 WHERE cluster_id = ?1",
        [cluster],
    )?;
    Ok(())
}

/// The person who is the user, if they said so.
pub fn you(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT m.cluster_id FROM person_marks m JOIN face_clusters c ON c.id = m.cluster_id
          WHERE m.is_you = 1 LIMIT 1",
        [],
        |r| r.get(0),
    )
    .optional()
}

/// The person who is the user, with the name to show for them.
pub fn you_named(conn: &Connection) -> rusqlite::Result<Option<(i64, String)>> {
    conn.query_row(
        "SELECT c.id, COALESCE(NULLIF(TRIM(c.name), ''), 'You')
           FROM person_marks m JOIN face_clusters c ON c.id = m.cluster_id
          WHERE m.is_you = 1 LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// Whether `word` is how someone names themselves in a request.
pub fn is_self_word(word: &str) -> bool {
    matches!(word.to_lowercase().as_str(), "me" | "myself")
}

/// `text` with the words that mean the user as a person in the photos
/// taken out, and whether there were any: "photos of me with Raaga" is
/// about the user, "show me photos of Raaga" is not. "I" and "my" are left
/// alone: "photos I took", "my car" aren't photos of the user.
pub fn take_self(text: &str) -> (bool, String) {
    const ASKING: &[&str] = &[
        "show", "give", "find", "get", "send", "tell", "let", "help", "bring", "fetch", "pull",
        "make", "create", "build", "list", "search",
    ];
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut found = false;
    let mut kept = Vec::with_capacity(words.len());
    for (i, word) in words.iter().enumerate() {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let asking = i > 0 && {
            let before = words[i - 1]
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            ASKING.contains(&before.as_str())
        };
        if is_self_word(bare) && !asking {
            found = true;
        } else {
            kept.push(*word);
        }
    }
    (found, kept.join(" "))
}

/// A birthday the user confirmed, as "MM-DD".
pub fn set_birthday(conn: &Connection, cluster: i64, month_day: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO person_marks (cluster_id, birthday) VALUES (?1, ?2)
         ON CONFLICT(cluster_id) DO UPDATE SET birthday = excluded.birthday",
        params![cluster, month_day],
    )?;
    conn.execute(
        "UPDATE face_clusters SET user_kept = 1 WHERE id = ?1",
        [cluster],
    )?;
    Ok(())
}

/// Named people whose birthday is `month_day` ("MM-DD").
pub fn birthdays_on(conn: &Connection, month_day: &str) -> rusqlite::Result<Vec<(i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT c.id, TRIM(c.name) FROM person_marks m JOIN face_clusters c ON c.id = m.cluster_id
          WHERE m.birthday = ?1 AND COALESCE(m.set_aside, 0) = 0
            AND COALESCE(TRIM(c.name), '') != ''
          ORDER BY c.id",
    )?;
    let rows = stmt.query_map([month_day], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// When `source` is merged into `target`, what the user said about either
/// carries over (a set-aside only if both were).
pub fn carry_marks_tx(tx: &Transaction<'_>, source: i64, target: i64) -> rusqlite::Result<()> {
    let had: Option<(i64, i64, Option<String>)> = tx
        .query_row(
            "SELECT set_aside, is_you, birthday FROM person_marks WHERE cluster_id = ?1",
            [source],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((aside, is_you, birthday)) = had else {
        return Ok(());
    };
    let target_had: bool = tx
        .query_row(
            "SELECT 1 FROM person_marks WHERE cluster_id = ?1",
            [target],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if target_had {
        tx.execute(
            "UPDATE person_marks SET
                set_aside = set_aside * ?2,
                is_you = MAX(is_you, ?3),
                birthday = COALESCE(birthday, ?4)
              WHERE cluster_id = ?1",
            params![target, aside, is_you, birthday],
        )?;
    } else {
        tx.execute(
            "INSERT INTO person_marks (cluster_id, set_aside, is_you, birthday) VALUES (?1, ?2, ?3, ?4)",
            params![target, aside, is_you, birthday],
        )?;
    }
    tx.execute("DELETE FROM person_marks WHERE cluster_id = ?1", [source])?;
    Ok(())
}

// ---------- questions, asked once ----------

fn asked_key(question: &str) -> String {
    format!("asked.{question}")
}

/// Whether `question` was already put to the user (answered or waved off).
pub fn was_asked(conn: &Connection, question: &str) -> rusqlite::Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM library_meta WHERE key = ?1",
            [asked_key(question)],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Remember that `question` was put to the user, so it's never asked again.
pub fn mark_asked(conn: &Connection, question: &str, answer: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO library_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![asked_key(question), answer],
    )?;
    Ok(())
}

/// The person the photos make a strong case for being the user: the most
/// days with a big, front-and-centre face (selfies, portraits taken of
/// them), well ahead of anyone else. `None` when the case isn't clear,
/// when it was asked before, or when the user already said who they are.
pub fn you_candidate(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    if you(conn)?.is_some() || was_asked(conn, "you")? {
        return Ok(None);
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT f.cluster_id, COUNT(DISTINCT substr(p.date_taken, 1, 10)) AS days
           FROM faces f JOIN photos p ON p.id = f.photo_id
           LEFT JOIN person_marks m ON m.cluster_id = f.cluster_id
          WHERE f.cluster_id IS NOT NULL AND p.is_trashed = FALSE
            AND p.date_taken IS NOT NULL AND COALESCE(m.set_aside, 0) = 0
            AND COALESCE(f.user_confirmed, 0) >= 0
            AND f.bbox_width * f.bbox_height >= 0.04 AND {PROMINENT}
          GROUP BY f.cluster_id ORDER BY days DESC LIMIT 2"
    ))?;
    let top: Vec<(i64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(match top.as_slice() {
        [(id, days)] if *days >= 10 => Some(*id),
        [(id, days), (_, next)] if *days >= 10 && *days * 2 >= *next * 3 => Some(*id),
        _ => None,
    })
}

/// A birthday worth asking about: a named person of yours, front and centre
/// in birthday photos on the same day of the year in at least two years.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BirthdayGuess {
    pub person_id: i64,
    pub name: String,
    /// "MM-DD"
    pub month_day: String,
    pub years: usize,
}

pub fn birthday_candidates(conn: &Connection) -> rusqlite::Result<Vec<BirthdayGuess>> {
    let standings = standings(conn)?;
    // The person with the biggest face in each birthday photo: whose day it is.
    let mut stmt = conn.prepare(&format!(
        "SELECT f.cluster_id, TRIM(c.name), strftime('%m-%d', p.date_taken), substr(p.date_taken, 1, 4)
           FROM photo_scenes s
           JOIN photos p ON p.id = s.photo_id
           JOIN faces f ON f.photo_id = p.id
           JOIN face_clusters c ON c.id = f.cluster_id
          WHERE s.scene = 'birthday' AND p.is_trashed = FALSE AND p.date_taken IS NOT NULL
            AND COALESCE(TRIM(c.name), '') != ''
            AND COALESCE(f.user_confirmed, 0) >= 0 AND {PROMINENT}
            AND f.bbox_width * f.bbox_height >= (
                SELECT MAX(g.bbox_width * g.bbox_height) FROM faces g
                 WHERE g.photo_id = p.id AND COALESCE(g.user_confirmed, 0) >= 0)"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut years: HashMap<(i64, String), (String, std::collections::HashSet<String>)> =
        HashMap::new();
    for row in rows {
        let (id, name, day, year) = row?;
        let Some(day) = day else { continue };
        years
            .entry((id, day))
            .or_insert_with(|| (name, Default::default()))
            .1
            .insert(year);
    }
    let mut out: Vec<BirthdayGuess> = years
        .into_iter()
        .filter(|((id, _), (_, ys))| {
            ys.len() >= 2
                && standings
                    .get(id)
                    .is_some_and(|s| s.close() && s.birthday.is_none())
        })
        .map(|((person_id, month_day), (name, ys))| BirthdayGuess {
            person_id,
            name,
            month_day,
            years: ys.len(),
        })
        .collect();
    out.retain(|g| !was_asked(conn, &format!("birthday.{}", g.person_id)).unwrap_or(true));
    out.sort_by(|a, b| b.years.cmp(&a.years).then(a.person_id.cmp(&b.person_id)));
    // One guess per person: their best-supported day.
    let mut seen = std::collections::HashSet::new();
    out.retain(|g| seen.insert(g.person_id));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::schema::create_schema(&conn).unwrap();
        conn
    }

    fn photo(conn: &Connection, id: i64, date: &str) {
        conn.execute(
            "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, date_taken, width, height)
             VALUES (?1, 'p' || ?1, 'p' || ?1, 'h' || ?1, 1, ?2, 1000, 1000)",
            params![id, date],
        )
        .unwrap();
    }

    fn face(conn: &Connection, photo: i64, cluster: i64, side: f64) {
        conn.execute(
            "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, confidence, embedding, cluster_id)
             VALUES (?1, 0.1, 0.1, ?3, ?3, 0.9, zeroblob(16), ?2)",
            params![photo, cluster, side],
        )
        .unwrap();
    }

    #[test]
    fn people_in_the_background_are_not_your_people() {
        let conn = db();
        conn.execute_batch("INSERT INTO face_clusters (id) VALUES (1), (2);")
            .unwrap();
        for (i, day) in ["2024-01-01", "2024-02-01", "2024-03-01"]
            .iter()
            .enumerate()
        {
            let id = i as i64 + 1;
            photo(&conn, id, &format!("{day} 10:00:00"));
            face(&conn, id, 1, 0.3); // the subject
            face(&conn, id, 2, 0.03); // a passer-by, a tenth the size
        }
        let s = standings(&conn).unwrap();
        assert_eq!(s[&1].prominent_days, 3);
        assert!(s[&1].close());
        assert_eq!(s[&2].prominent_days, 0);
        assert!(!s[&2].close());
        assert_eq!(close_people(&conn).unwrap(), vec![1]);

        // Set aside: no longer one of yours, even named.
        conn.execute("UPDATE face_clusters SET name = 'Uncle' WHERE id = 1", [])
            .unwrap();
        set_aside(&conn, 1, true).unwrap();
        assert!(!standings(&conn).unwrap()[&1].close());
        set_aside(&conn, 1, false).unwrap();
        assert!(standings(&conn).unwrap()[&1].close());
    }

    #[test]
    fn someone_front_and_centre_in_many_photos_of_one_trip_is_your_people() {
        let conn = db();
        conn.execute_batch("INSERT INTO face_clusters (id) VALUES (1), (2);")
            .unwrap();
        for id in 1..=CLOSE_PHOTOS {
            photo(&conn, id, &format!("2024-05-01 10:{id:02}:00"));
            face(&conn, id, 1, 0.3);
        }
        // In fewer photos of that day: not yet.
        for id in 1..CLOSE_PHOTOS {
            face(&conn, id, 2, 0.3);
        }
        assert_eq!(close_people(&conn).unwrap(), vec![1]);
    }

    #[test]
    fn you_are_asked_about_only_on_a_clear_case_and_only_once() {
        let conn = db();
        conn.execute_batch("INSERT INTO face_clusters (id) VALUES (1), (2);")
            .unwrap();
        for d in 1..=12 {
            photo(&conn, d, &format!("2024-01-{d:02} 10:00:00"));
            face(&conn, d, 1, 0.4);
        }
        assert_eq!(you_candidate(&conn).unwrap(), Some(1));
        mark_asked(&conn, "you", "no").unwrap();
        assert_eq!(you_candidate(&conn).unwrap(), None);

        set_you(&conn, 2).unwrap();
        assert_eq!(you(&conn).unwrap(), Some(2));
        set_you(&conn, 1).unwrap();
        assert_eq!(you(&conn).unwrap(), Some(1));
    }

    #[test]
    fn a_birthday_needs_the_same_day_in_two_years() {
        let conn = db();
        conn.execute_batch("INSERT INTO face_clusters (id, name) VALUES (1, 'Meera'), (2, 'Dev');")
            .unwrap();
        for (id, date) in [
            (1, "2022-03-14 18:00:00"),
            (2, "2023-03-14 19:00:00"),
            (3, "2023-07-01 19:00:00"),
        ] {
            photo(&conn, id, date);
            face(&conn, id, 1, 0.3);
            face(&conn, id, 2, 0.1); // a guest, not whose day it is
            conn.execute(
                "INSERT INTO photo_scenes (photo_id, scene) VALUES (?1, 'birthday')",
                [id],
            )
            .unwrap();
        }
        let guesses = birthday_candidates(&conn).unwrap();
        assert_eq!(
            guesses,
            vec![BirthdayGuess {
                person_id: 1,
                name: "Meera".into(),
                month_day: "03-14".into(),
                years: 2
            }]
        );
        mark_asked(&conn, "birthday.1", "03-14").unwrap();
        set_birthday(&conn, 1, "03-14").unwrap();
        assert!(birthday_candidates(&conn).unwrap().is_empty());
        assert_eq!(
            birthdays_on(&conn, "03-14").unwrap(),
            vec![(1, "Meera".to_string())]
        );
    }

    #[test]
    fn me_is_the_user_unless_it_is_part_of_asking() {
        assert_eq!(
            take_self("photos of me with Raaga"),
            (true, "photos of with Raaga".into())
        );
        assert_eq!(take_self("selfies of myself"), (true, "selfies of".into()));
        assert_eq!(
            take_self("Raaga and me, 2023"),
            (true, "Raaga and 2023".into())
        );
        assert!(!take_self("show me photos of Raaga").0);
        assert!(!take_self("make me an album of Goa").0);
        assert!(!take_self("photos I took of my car").0);
        assert!(take_self("show me photos of me").0);
    }

    #[test]
    fn the_user_is_called_by_their_name_or_you() {
        let conn = db();
        assert_eq!(you_named(&conn).unwrap(), None);
        conn.execute("INSERT INTO face_clusters (id) VALUES (5)", [])
            .unwrap();
        set_you(&conn, 5).unwrap();
        assert_eq!(you_named(&conn).unwrap(), Some((5, "You".into())));
        conn.execute(
            "UPDATE face_clusters SET name = 'Virinchi' WHERE id = 5",
            [],
        )
        .unwrap();
        assert_eq!(you_named(&conn).unwrap(), Some((5, "Virinchi".into())));
    }
}
