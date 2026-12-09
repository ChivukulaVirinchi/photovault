//! The People tab end to end, on a made-up library: every action the page
//! offers goes through the real command, is timed, and is checked against
//! what the database holds afterwards — including after the background
//! regroup that follows a correction.
//!
//!     cargo test -p smriti-tauri people_flow -- --nocapture
//!
//! Problems are collected rather than stopping at the first, so one run
//! shows everything that is wrong.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::{params, Connection};
use tauri::Manager;

use smriti_tauri_lib::commands::people::*;
use smriti_tauri_lib::state::{AppState, OpenLibrary};

type FaceRow = (i64, i64, i64, Option<i64>, i64, i64, Option<i64>);
type PersonRow = (i64, i64, i64, Option<i64>, Option<i64>);

/// Made-up people: how many faces each has. Faces of one person sit close
/// together; different people are far apart.
const PEOPLE: &[(&str, usize)] = &[
    ("amma", 40),
    ("nanna", 30),
    ("raaga", 22),
    ("shyam", 14),
    ("srikar", 8),
    ("lone", 1),
];
const DIM: usize = 512;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f32 / (1u64 << 31) as f32) - 0.5
    }
    fn vec(&mut self) -> Vec<f32> {
        (0..DIM).map(|_| self.next()).collect()
    }
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter_mut().for_each(|x| *x /= n);
    v
}

struct Lib {
    _dir: tempfile::TempDir,
    root: PathBuf,
    /// face id → index into PEOPLE.
    truth: HashMap<i64, usize>,
}

fn seed() -> Lib {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let db = smriti::db::Database::open_for_drive(&root).unwrap();
    smriti::db::create_schema(&db.conn).unwrap();
    smriti::db::migrations::run_migrations(&db.conn).unwrap();
    let conn = &db.conn;
    let mut rng = Lcg(7);
    let bases: Vec<Vec<f32>> = PEOPLE.iter().map(|_| unit(rng.vec())).collect();
    let mut truth = HashMap::new();
    let mut photo = 0i64;
    for (who, (_, n)) in PEOPLE.iter().enumerate() {
        for k in 0..*n {
            photo += 1;
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, date_taken, width, height)
                 VALUES (?1, ?2, ?2, ?3, 1000, ?4, 4000, 3000)",
                params![
                    photo,
                    format!("IMG_{photo:04}.jpg"),
                    format!("hash-{photo}"),
                    format!("2024-{:02}-{:02}T1{}:00:00", 1 + (k % 12), 1 + (k % 27), k % 10),
                ],
            )
            .unwrap();
            let noise = rng.vec();
            let v = unit(
                bases[who]
                    .iter()
                    .zip(&noise)
                    .map(|(b, e)| b + e * 0.035)
                    .collect(),
            );
            let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
            conn.execute(
                "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, embedding, confidence, sharpness)
                 VALUES (?1, 0.3, 0.3, 0.2, 0.25, ?2, 0.99, 200.0)",
                params![photo, bytes],
            )
            .unwrap();
            truth.insert(conn.last_insert_rowid(), who);
        }
    }
    // A few photos with two people in them.
    for (a, b) in [(1i64, 0usize), (2, 1), (3, 2)] {
        let noise = rng.vec();
        let v = unit(
            bases[b + 1]
                .iter()
                .zip(&noise)
                .map(|(x, e)| x + e * 0.035)
                .collect(),
        );
        let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
        conn.execute(
            "INSERT INTO faces (photo_id, bbox_x, bbox_y, bbox_width, bbox_height, embedding, confidence, sharpness)
             VALUES (?1, 0.6, 0.3, 0.2, 0.25, ?2, 0.99, 200.0)",
            params![a, bytes],
        )
        .unwrap();
        truth.insert(conn.last_insert_rowid(), b + 1);
    }
    let faces = smriti::services::cache_location::faces_dir(&root);
    std::fs::create_dir_all(&faces).unwrap();
    for id in truth.keys() {
        std::fs::write(faces.join(format!("{id}.jpg")), b"jpg").unwrap();
    }
    regroup(&root).unwrap();
    Lib {
        _dir: dir,
        root,
        truth,
    }
}

/// What the background regroup after a correction does.
fn regroup(root: &Path) -> Result<usize, String> {
    let conn =
        smriti::db::open_secondary(&smriti::db::db_path_for(root)).map_err(|e| e.to_string())?;
    smriti::services::face_processor::FaceProcessor::run_clustering(
        &smriti::db::FaceRepo::new(&conn),
        smriti::config::AppConfig::default().face_clustering_threshold,
    )
}

fn open(root: &Path) -> Connection {
    smriti::db::open_secondary(&smriti::db::db_path_for(root)).unwrap()
}

#[derive(Default)]
struct Report {
    problems: Vec<String>,
    timings: Vec<(String, u128)>,
}
impl Report {
    fn check(&mut self, ok: bool, what: impl Into<String>) {
        if !ok {
            self.problems.push(what.into());
        }
    }
}

macro_rules! timed {
    ($r:expr, $label:expr, $e:expr) => {{
        let t = Instant::now();
        let out = $e;
        $r.timings
            .push(($label.to_string(), t.elapsed().as_millis()));
        out
    }};
}

/// Person each made-up person ended up in: the cluster holding most of
/// their faces.
fn cluster_of(conn: &Connection, truth: &HashMap<i64, usize>, who: usize) -> Option<i64> {
    let mut votes: HashMap<i64, usize> = HashMap::new();
    for (face, w) in truth {
        if *w != who {
            continue;
        }
        if let Ok(Some(c)) =
            conn.query_row("SELECT cluster_id FROM faces WHERE id = ?1", [face], |r| {
                r.get::<_, Option<i64>>(0)
            })
        {
            *votes.entry(c).or_default() += 1;
        }
    }
    votes.into_iter().max_by_key(|(_, n)| *n).map(|(c, _)| c)
}

/// Stored counts and representatives agree with the faces themselves.
fn consistent(conn: &Connection, r: &mut Report, when: &str) {
    let mut stmt = conn
        .prepare(
            "SELECT c.id, c.face_count, c.photo_count, c.representative_face_id,
                    (SELECT COUNT(*) FROM faces f WHERE f.cluster_id = c.id),
                    (SELECT COUNT(*) FROM (SELECT f.photo_id FROM faces f JOIN photos p ON p.id = f.photo_id
                                            WHERE f.cluster_id = c.id AND p.is_trashed = FALSE
                                           UNION SELECT i.photo_id FROM photo_inferred_identities i JOIN photos p ON p.id = i.photo_id
                                            WHERE i.cluster_id = c.id AND p.is_trashed = FALSE)),
                    (SELECT cluster_id FROM faces f WHERE f.id = c.representative_face_id)
             FROM face_clusters c",
        )
        .unwrap();
    let rows: Vec<FaceRow> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for (id, fc, pc, rep, real_f, real_p, rep_in) in rows {
        r.check(
            fc == real_f,
            format!("{when}: person {id} says {fc} faces, has {real_f}"),
        );
        r.check(
            pc == real_p,
            format!("{when}: person {id} says {pc} photos, has {real_p}"),
        );
        if real_f > 0 {
            r.check(
                rep.is_some() && rep_in == Some(id),
                format!("{when}: person {id}'s face picture {rep:?} is not one of their faces"),
            );
        }
    }
    let orphans: i64 = conn
        .query_row("SELECT COUNT(*) FROM faces WHERE cluster_id IS NOT NULL AND cluster_id NOT IN (SELECT id FROM face_clusters)", [], |r| r.get(0))
        .unwrap();
    r.check(
        orphans == 0,
        format!("{when}: {orphans} faces point at people that don't exist"),
    );
}

#[test]
fn people_flow() {
    let lib = seed();
    let root = lib.root.clone();
    let app = tauri::test::mock_builder()
        .manage(AppState::new())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let handle = app.handle().clone();
    let db = smriti::db::Database::open_for_drive(&root).unwrap();
    tauri::async_runtime::block_on(async {
        *app.state::<AppState>().library.write().await =
            Some(OpenLibrary::new(root.clone(), db).unwrap());
    });
    let st = || app.state::<AppState>();
    let conn = open(&root);
    let mut r = Report::default();
    let truth = &lib.truth;

    tauri::async_runtime::block_on(async {
        // ---- the grid
        let list = timed!(
            r,
            "people_list",
            people_list(st(), PeopleListArgs::default()).await.unwrap()
        );
        consistent(&conn, &mut r, "after first grouping");
        let ids: Vec<Option<i64>> = (0..PEOPLE.len())
            .map(|w| cluster_of(&conn, truth, w))
            .collect();
        let distinct: HashSet<_> = ids.iter().flatten().collect();
        r.check(
            distinct.len() >= PEOPLE.len() - 1,
            format!("grouping joined different people: {ids:?}"),
        );
        for p in &list {
            r.check(
                p.representative_thumbnail_path.is_some(),
                format!("person {} has no face picture", p.id),
            );
        }
        let (amma, nanna, raaga, shyam, srikar) = (
            ids[0].unwrap(),
            ids[1].unwrap(),
            ids[2].unwrap(),
            ids[3].unwrap(),
            ids[4].unwrap(),
        );

        // ---- naming
        let renamed = timed!(
            r,
            "people_rename",
            people_rename(
                st(),
                PeopleRenameArgs {
                    id: amma,
                    name: Some("Amma".into())
                }
            )
            .await
        );
        r.check(
            renamed
                .as_ref()
                .is_ok_and(|p| p.name.as_deref() == Some("Amma")),
            format!("rename: {renamed:?}"),
        );
        let got = people_get(st(), PeopleGetArgs { id: amma }).await.unwrap();
        r.check(got.name.as_deref() == Some("Amma"), "rename didn't stick");

        // ---- two people given the same name are asked about
        people_rename(
            st(),
            PeopleRenameArgs {
                id: shyam,
                name: Some("amma ".into()),
            },
        )
        .await
        .unwrap();
        let q = timed!(r, "people_question", people_question(st()).await.unwrap());
        let same = matches!(&q, Some(PeopleQuestionDto::SameName { person, others, .. })
            if person.id == amma && others.iter().any(|o| o.id == shyam));
        r.check(
            same,
            format!(
                "same name not asked: {:?}",
                q.as_ref()
                    .map(|q| serde_json::to_value(q).unwrap()["kind"].clone())
            ),
        );

        // ---- merge, undo, merge again
        let before_photos: i64 = conn
            .query_row(
                "SELECT photo_count FROM face_clusters WHERE id = ?1",
                [amma],
                |r| r.get(0),
            )
            .unwrap();
        let merged = timed!(
            r,
            "people_merge",
            people_merge(
                handle.clone(),
                st(),
                PeopleMergeArgs {
                    source_id: shyam,
                    target_id: amma
                }
            )
            .await
        );
        match &merged {
            Ok(m) => {
                r.check(
                    m.person.photo_count > before_photos,
                    format!(
                        "merge returned {} photos, had {before_photos}",
                        m.person.photo_count
                    ),
                );
                let left: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM faces WHERE cluster_id = ?1",
                        [shyam],
                        |r| r.get(0),
                    )
                    .unwrap();
                r.check(
                    left == 0,
                    format!("{left} faces stayed behind after a merge"),
                );
                consistent(&conn, &mut r, "after merge");
                let list = people_list(st(), PeopleListArgs::default()).await.unwrap();
                r.check(
                    !list.iter().any(|p| p.id == shyam),
                    "merged-away person still listed",
                );
                let q = people_question(st()).await.unwrap();
                r.check(
                    !matches!(q, Some(PeopleQuestionDto::SameName { .. })),
                    "same-name question asked again after merging",
                );
                let undo = timed!(
                    r,
                    "people_unmerge",
                    people_unmerge(handle.clone(), st(), m.undo.clone()).await
                );
                r.check(undo.is_ok(), format!("unmerge: {undo:?}"));
                let back: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM faces WHERE cluster_id = ?1",
                        [shyam],
                        |r| r.get(0),
                    )
                    .unwrap();
                r.check(back > 0, "undo didn't bring the faces back");
                consistent(&conn, &mut r, "after unmerge");
                let again = people_merge(
                    handle.clone(),
                    st(),
                    PeopleMergeArgs {
                        source_id: shyam,
                        target_id: amma,
                    },
                )
                .await;
                r.check(
                    again.is_err(),
                    "merging again after undo was allowed (undo says 'for good')",
                );
            }
            Err(e) => r.check(false, format!("merge failed: {e:?}")),
        }

        // ---- a merge survives the regroup that follows it
        let m = timed!(
            r,
            "people_merge (second)",
            people_merge(
                handle.clone(),
                st(),
                PeopleMergeArgs {
                    source_id: srikar,
                    target_id: nanna
                }
            )
            .await
        );
        r.check(m.is_ok(), format!("merge srikar→nanna: {m:?}"));
        let g = timed!(r, "regroup (debug build)", regroup(&root));
        r.check(g.is_ok(), format!("regroup after merge failed: {g:?}"));
        consistent(&conn, &mut r, "after regroup");
        let nanna_now = cluster_of(&conn, truth, 1);
        let srikar_now = cluster_of(&conn, truth, 4);
        r.check(
            nanna_now == srikar_now,
            format!("regroup split a merge apart: nanna {nanna_now:?} srikar {srikar_now:?}"),
        );
        let amma_now = cluster_of(&conn, truth, 0);
        let name: Option<String> = amma_now.and_then(|c| {
            conn.query_row("SELECT name FROM face_clusters WHERE id = ?1", [c], |r| {
                r.get(0)
            })
            .ok()
            .flatten()
        });
        r.check(
            name.as_deref() == Some("Amma"),
            format!("regroup lost a name: {name:?}"),
        );
        let old_id = people_get(st(), PeopleGetArgs { id: amma }).await;
        r.check(
            old_id.as_ref().is_ok_and(|p| Some(p.id) == amma_now),
            format!("a page opened before regroup can't find Amma: {old_id:?}"),
        );

        // ---- one face: wrong person, moved, not a face; and undo
        let amma = amma_now.unwrap();
        let faces: Vec<i64> = {
            let mut s = conn
                .prepare("SELECT id FROM faces WHERE cluster_id = ?1 ORDER BY id")
                .unwrap();
            s.query_map([amma], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let (f1, f2, f3) = (faces[0], faces[1], faces[2]);
        let token = timed!(
            r,
            "people_face_reject",
            people_face_reject(
                handle.clone(),
                st(),
                FaceActionArgs {
                    face_id: f1,
                    not_cluster_id: None
                }
            )
            .await
        );
        let where1: Option<i64> = conn
            .query_row("SELECT cluster_id FROM faces WHERE id = ?1", [f1], |r| {
                r.get(0)
            })
            .unwrap();
        r.check(where1 != Some(amma), "rejected face still in the person");
        match token {
            Ok(t) => {
                let u = timed!(
                    r,
                    "people_face_undo",
                    people_face_undo(handle.clone(), st(), FaceUndoArgs { token: t }).await
                );
                r.check(u.is_ok(), format!("undo reject: {u:?}"));
                let w: Option<i64> = conn
                    .query_row("SELECT cluster_id FROM faces WHERE id = ?1", [f1], |r| {
                        r.get(0)
                    })
                    .unwrap();
                r.check(
                    w == Some(amma),
                    format!("undo didn't put the face back: {w:?}"),
                );
            }
            Err(e) => r.check(false, format!("reject: {e:?}")),
        }
        people_face_reject(
            handle.clone(),
            st(),
            FaceActionArgs {
                face_id: f1,
                not_cluster_id: None,
            },
        )
        .await
        .unwrap();
        let raaga_now = cluster_of(&conn, truth, 2).unwrap_or(raaga);
        let mv = timed!(
            r,
            "people_face_reassign",
            people_face_reassign(
                handle.clone(),
                st(),
                FaceReassignArgs {
                    face_id: f2,
                    target_cluster_id: raaga_now
                }
            )
            .await
        );
        r.check(mv.is_ok(), format!("reassign: {mv:?}"));
        let ig = timed!(
            r,
            "people_face_ignore",
            people_face_ignore(handle.clone(), st(), FaceIgnoreArgs { face_id: f3 }).await
        );
        r.check(ig.is_ok(), format!("ignore: {ig:?}"));
        consistent(&conn, &mut r, "after face corrections");
        let g = regroup(&root);
        r.check(
            g.is_ok(),
            format!("regroup after face corrections failed: {g:?}"),
        );
        let c1: Option<i64> = conn
            .query_row("SELECT cluster_id FROM faces WHERE id = ?1", [f1], |r| {
                r.get(0)
            })
            .unwrap();
        let amma = cluster_of(&conn, truth, 0).unwrap();
        r.check(c1 != Some(amma), "regroup put a rejected face back");
        let c2: Option<i64> = conn
            .query_row("SELECT cluster_id FROM faces WHERE id = ?1", [f2], |r| {
                r.get(0)
            })
            .unwrap();
        let raaga_after = cluster_of(&conn, truth, 2);
        let sizes: Vec<(i64, i64, i64)> = {
            let mut q = conn.prepare("SELECT cluster_id, COUNT(*), SUM(user_confirmed) FROM faces WHERE cluster_id IS NOT NULL GROUP BY cluster_id").unwrap();
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        r.check(
            c2.is_some() && c2 == raaga_after,
            format!("regroup undid a move: face in {c2:?}, Raaga in {raaga_after:?} (was {raaga_now}); people (id, faces, confirmed): {sizes:?}"),
        );
        let c3: Option<i64> = conn
            .query_row("SELECT cluster_id FROM faces WHERE id = ?1", [f3], |r| {
                r.get(0)
            })
            .unwrap();
        r.check(
            c3.is_none(),
            format!("regroup put a not-a-face back in {c3:?}"),
        );
        consistent(&conn, &mut r, "after regroup of corrections");

        // ---- you, set aside, hidden from memories
        let raaga = cluster_of(&conn, truth, 2).unwrap();
        let y = timed!(
            r,
            "people_set_you",
            people_set_you(st(), PeopleGetArgs { id: raaga }).await
        );
        r.check(y.is_ok(), format!("set you: {y:?}"));
        let p = people_get(st(), PeopleGetArgs { id: raaga }).await.unwrap();
        r.check(p.is_you, "set you didn't stick");
        let q = people_question(st()).await.unwrap();
        r.check(
            !matches!(q, Some(PeopleQuestionDto::You { .. })),
            "asked 'is this you' after answering",
        );
        let nanna = cluster_of(&conn, truth, 1).unwrap();
        let a = timed!(
            r,
            "people_set_aside",
            people_set_aside(
                st(),
                PeopleSetAsideArgs {
                    id: nanna,
                    aside: true
                }
            )
            .await
        );
        r.check(a.is_ok(), format!("set aside: {a:?}"));
        let p = people_get(st(), PeopleGetArgs { id: nanna }).await.unwrap();
        r.check(p.set_aside, "set aside didn't stick");
        people_set_aside(
            st(),
            PeopleSetAsideArgs {
                id: nanna,
                aside: false,
            },
        )
        .await
        .unwrap();
        let h = timed!(
            r,
            "people_memories_hidden",
            people_memories_hidden(
                st(),
                PeopleMemoriesHiddenArgs {
                    id: nanna,
                    hidden: Some(true)
                }
            )
            .await
        );
        r.check(
            h.as_ref().is_ok_and(|v| *v),
            format!("hide from memories: {h:?}"),
        );
        let g = regroup(&root);
        r.check(g.is_ok(), format!("regroup failed: {g:?}"));
        let raaga = cluster_of(&conn, truth, 2).unwrap();
        let p = people_get(st(), PeopleGetArgs { id: raaga }).await.unwrap();
        r.check(p.is_you, "regroup forgot who is you");
        let nanna = cluster_of(&conn, truth, 1).unwrap();
        let hidden = people_memories_hidden(
            st(),
            PeopleMemoriesHiddenArgs {
                id: nanna,
                hidden: None,
            },
        )
        .await;
        r.check(
            hidden.as_ref().is_ok_and(|v| *v),
            format!("regroup forgot 'hide from memories': {hidden:?}"),
        );

        // ---- same person? (a person split in two by grouping)
        let raaga_faces: Vec<i64> = {
            let mut s = conn.prepare("SELECT id FROM faces WHERE cluster_id = ?1 AND user_confirmed = 0 AND photo_id > 3 ORDER BY id DESC LIMIT 6").unwrap();
            s.query_map([raaga], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        conn.execute("INSERT INTO face_clusters (name) VALUES (NULL)", [])
            .unwrap();
        let split = conn.last_insert_rowid();
        for f in &raaga_faces {
            conn.execute(
                "UPDATE faces SET cluster_id = ?1 WHERE id = ?2",
                [split, *f],
            )
            .unwrap();
        }
        let repo = smriti::db::FaceRepo::new(&conn);
        repo.refresh_all_galleries().unwrap();
        repo.normalize_cluster_stats().unwrap();
        let s = timed!(
            r,
            "people_same_person_suggestions",
            people_same_person_suggestions(st(), SamePersonArgs { limit: Some(5) }).await
        );
        let pair = s.as_ref().ok().and_then(|s| {
            s.iter()
                .find(|p| [p.a.id, p.b.id].contains(&split))
                .map(|p| (p.a.id, p.b.id, p.keep_id))
        });
        if pair.is_none() {
            let dump: Vec<PersonRow> = {
                let mut q = conn.prepare("SELECT c.id, c.face_count, (SELECT COUNT(*) FROM person_gallery_embeddings g WHERE g.cluster_id = c.id), m.is_you, m.set_aside FROM face_clusters c LEFT JOIN person_marks m ON m.cluster_id = c.id").unwrap();
                q.query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect()
            };
            let shared: i64 = conn.query_row("SELECT COUNT(*) FROM faces a JOIN faces b ON a.photo_id = b.photo_id WHERE a.cluster_id = ?1 AND b.cluster_id = ?2", [raaga, split], |r| r.get(0)).unwrap();
            let cannot: i64 = conn
                .query_row("SELECT COUNT(*) FROM cluster_cannot_merge", [], |r| {
                    r.get(0)
                })
                .unwrap();
            println!(
                "raaga {raaga} split {split} shared photos {shared} cannot-merge rows {cannot}
(id, faces, gallery, you, aside): {dump:?}"
            );
        }
        r.check(
            pair.is_some(),
            format!(
                "a split person isn't suggested as the same person: {:?}",
                s.as_ref().map(|v| v.len())
            ),
        );
        if let Some((a, b, keep)) = pair {
            let other = if keep == a { b } else { a };
            r.check(
                keep == raaga,
                "suggestion would keep the unnamed half, not 'you'",
            );
            let m = timed!(
                r,
                "merge from 'same person?'",
                people_merge(
                    handle.clone(),
                    st(),
                    PeopleMergeArgs {
                        source_id: other,
                        target_id: keep
                    }
                )
                .await
            );
            r.check(m.is_ok(), format!("same person merge: {m:?}"));
            let s = people_same_person_suggestions(st(), SamePersonArgs { limit: Some(5) })
                .await
                .unwrap();
            r.check(
                !s.iter().any(|p| [p.a.id, p.b.id].contains(&split)),
                "pair still suggested after merging",
            );
        }
        if let Ok(s) = people_same_person_suggestions(st(), SamePersonArgs { limit: Some(5) }).await
        {
            if let Some(p) = s.first() {
                let (a, b) = (p.a.id, p.b.id);
                let d = timed!(
                    r,
                    "people_same_person_decide",
                    people_same_person_decide(
                        st(),
                        SamePersonDecideArgs {
                            a,
                            b,
                            decision: "never".into()
                        }
                    )
                    .await
                );
                r.check(d.is_ok(), format!("never: {d:?}"));
                let again = people_same_person_suggestions(st(), SamePersonArgs { limit: Some(5) })
                    .await
                    .unwrap();
                r.check(
                    !again
                        .iter()
                        .any(|p| (p.a.id, p.b.id) == (a, b) || (p.a.id, p.b.id) == (b, a)),
                    "pair suggested again after 'never'",
                );
            }
        }
        consistent(&conn, &mut r, "after same person");

        // ---- a person's page
        let amma = cluster_of(&conn, truth, 0).unwrap();
        let page = timed!(
            r,
            "people_face_list",
            people_face_list(
                st(),
                FaceListArgs {
                    person_id: amma,
                    status: "unconfirmed".into(),
                    cursor: None,
                    limit: Some(60)
                }
            )
            .await
        );
        r.check(
            page.is_ok(),
            format!("face list: {:?}", page.as_ref().err()),
        );
        let ids = timed!(
            r,
            "people_photo_ids",
            people_photo_ids(st(), PeopleGetArgs { id: amma })
                .await
                .unwrap()
        );
        let pc: i64 = conn
            .query_row(
                "SELECT photo_count FROM face_clusters WHERE id = ?1",
                [amma],
                |r| r.get(0),
            )
            .unwrap();
        r.check(
            ids.len() as i64 == pc,
            format!("person page shows {} photos, count says {pc}", ids.len()),
        );
        let srikar_or_lone = cluster_of(&conn, truth, 5);
        if let Some(lone) = srikar_or_lone {
            let d = timed!(
                r,
                "people_delete",
                people_delete(st(), PeopleDeleteArgs { id: lone }).await
            );
            r.check(d.is_ok(), format!("delete: {d:?}"));
            let list = people_list(st(), PeopleListArgs::default()).await.unwrap();
            r.check(
                !list.iter().any(|p| p.id == lone),
                "deleted person still listed",
            );
        }

        // ---- writes while a regroup is running
        let root2 = root.clone();
        let bg = std::thread::spawn(move || regroup(&root2));
        std::thread::sleep(std::time::Duration::from_millis(20));
        let amma = cluster_of(&conn, truth, 0).unwrap();
        let t = Instant::now();
        let rn = people_rename(
            st(),
            PeopleRenameArgs {
                id: amma,
                name: Some("Amma".into()),
            },
        )
        .await;
        r.timings
            .push(("rename during regroup".into(), t.elapsed().as_millis()));
        r.check(rn.is_ok(), format!("rename during regroup: {rn:?}"));
        let others: Vec<i64> = people_list(st(), PeopleListArgs::default())
            .await
            .unwrap()
            .iter()
            .map(|p| p.id)
            .filter(|i| *i != amma)
            .collect();
        if let Some(o) = others.last() {
            let t = Instant::now();
            let m = people_merge(
                handle.clone(),
                st(),
                PeopleMergeArgs {
                    source_id: *o,
                    target_id: amma,
                },
            )
            .await;
            r.timings
                .push(("merge during regroup".into(), t.elapsed().as_millis()));
            r.check(
                m.is_ok() || matches!(m, Err(smriti_tauri_lib::CommandError::Conflict { .. })),
                format!("merge during regroup: {:?}", m.err()),
            );
        }
        let g = bg.join().unwrap();
        r.check(g.is_ok(), format!("regroup racing a merge failed: {g:?}"));
        consistent(&conn, &mut r, "after racing regroup");
    });

    println!("\n{:<36} {:>8}", "action", "ms");
    for (label, ms) in &r.timings {
        println!("{label:<36} {ms:>8}");
    }
    if !r.problems.is_empty() {
        println!("\n{} problems:", r.problems.len());
        for p in &r.problems {
            println!("  - {p}");
        }
    }
    assert!(
        r.problems.is_empty(),
        "{} problems in the People flow",
        r.problems.len()
    );
}

/// The same actions timed on a copy of a real library (never the library
/// itself): `SMRITI_PEOPLE_DB=path/to/copy.db cargo test -p smriti-tauri
/// --test people_flow real_library -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_library() {
    let Ok(src) = std::env::var("SMRITI_PEOPLE_DB") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir_all(root.join(".photovault")).unwrap();
    // `src` must itself be a copy (a closed file, not a library in use).
    std::fs::copy(&src, root.join(".photovault").join("photovault.db")).unwrap();
    // Its face crops, so face pictures are found as in the app (only read).
    if let Ok(faces) = std::env::var("SMRITI_PEOPLE_FACES") {
        let link = root.join(".photovault").join("faces");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&faces)
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(ok, "couldn't link the face crops");
    }
    let app = tauri::test::mock_builder()
        .manage(AppState::new())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let handle = app.handle().clone();
    let db = smriti::db::Database::open_for_drive(&root).unwrap();
    smriti::db::migrations::run_migrations(&db.conn).unwrap();
    tauri::async_runtime::block_on(async {
        *app.state::<AppState>().library.write().await =
            Some(OpenLibrary::new(root.clone(), db).unwrap());
    });
    let st = || app.state::<AppState>();
    let conn = open(&root);
    let mut r = Report::default();
    tauri::async_runtime::block_on(async {
        let list = timed!(
            r,
            "people_list",
            people_list(st(), PeopleListArgs::default()).await.unwrap()
        );
        timed!(
            r,
            "people_list (again)",
            people_list(st(), PeopleListArgs::default()).await.unwrap()
        );
        timed!(
            r,
            "  circle::standings",
            smriti::services::circle::standings(&conn).unwrap()
        );
        timed!(
            r,
            "  get_all_clusters",
            smriti::db::FaceRepo::new(&conn).get_all_clusters().unwrap()
        );
        timed!(r, "people_question", people_question(st()).await.unwrap());
        timed!(
            r,
            "people_same_person_suggestions",
            people_same_person_suggestions(st(), SamePersonArgs { limit: Some(3) })
                .await
                .unwrap()
        );
        timed!(
            r,
            "people_review_face_count",
            people_review_face_count(st()).await.unwrap()
        );
        let big = list.iter().max_by_key(|p| p.photo_count).unwrap().id;
        timed!(
            r,
            "people_get (biggest)",
            people_get(st(), PeopleGetArgs { id: big }).await.unwrap()
        );
        timed!(
            r,
            "people_face_list (biggest)",
            people_face_list(
                st(),
                FaceListArgs {
                    person_id: big,
                    status: "unconfirmed".into(),
                    cursor: None,
                    limit: Some(60)
                }
            )
            .await
            .unwrap()
        );
        timed!(
            r,
            "people_photo_ids (biggest)",
            people_photo_ids(st(), PeopleGetArgs { id: big })
                .await
                .unwrap()
        );
        timed!(
            r,
            "people_k_similar_to_cluster",
            people_k_similar_to_cluster(
                st(),
                KSimilarArgs {
                    cluster_id: big,
                    k: Some(24)
                }
            )
            .await
            .unwrap()
        );
        // Merge a small unnamed person into the biggest, then undo.
        let small = list
            .iter()
            .filter(|p| p.name.is_none() && p.id != big && p.photo_count >= 2)
            .min_by_key(|p| p.photo_count)
            .map(|p| p.id);
        if let Some(small) = small {
            let m = timed!(
                r,
                "people_merge (into biggest)",
                people_merge(
                    handle.clone(),
                    st(),
                    PeopleMergeArgs {
                        source_id: small,
                        target_id: big
                    }
                )
                .await
            );
            if let Ok(m) = m {
                timed!(
                    r,
                    "people_unmerge",
                    people_unmerge(handle.clone(), st(), m.undo).await.unwrap()
                );
            }
        }
        let face: i64 = conn
            .query_row(
                "SELECT id FROM faces WHERE cluster_id = ?1 AND user_confirmed = 0 LIMIT 1",
                [big],
                |r| r.get(0),
            )
            .unwrap();
        let t = timed!(
            r,
            "people_face_reject",
            people_face_reject(
                handle.clone(),
                st(),
                FaceActionArgs {
                    face_id: face,
                    not_cluster_id: None
                }
            )
            .await
            .unwrap()
        );
        timed!(
            r,
            "people_face_undo",
            people_face_undo(handle.clone(), st(), FaceUndoArgs { token: t })
                .await
                .unwrap()
        );
        consistent(&conn, &mut r, "real library");
        if std::env::var("SMRITI_PEOPLE_REGROUP").is_ok() {
            let g = timed!(r, "regroup", regroup(&root));
            r.check(g.is_ok(), format!("regroup: {g:?}"));
            consistent(&conn, &mut r, "real library after regroup");
        }
    });
    println!("\n{:<36} {:>8}", "action (real library copy)", "ms");
    for (label, ms) in &r.timings {
        println!("{label:<36} {ms:>8}");
    }
    for p in &r.problems {
        println!("  - {p}");
    }
}
