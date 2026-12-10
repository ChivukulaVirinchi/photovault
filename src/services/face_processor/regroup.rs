//! Grouping faces into people.
//!
//! Each run regroups every face the user hasn't vouched for, from scratch,
//! instead of only placing new faces. Placing faces one batch at a time locked
//! early mistakes in: a person split in an early batch stayed split, and each
//! fragment then blocked the others as a "close runner-up".
//!
//! 1. Only faces the model can be trusted on build groups: sharp enough, and
//!    big enough in the photo. Blurry, tiny faces look a little like everyone,
//!    so letting them in chains different people together through them.
//! 2. Those faces are grouped by their average face: two groups join when
//!    the average faces of the two are alike, not just a few close pairs, so
//!    people can't be chained together through a handful of look-alike
//!    faces. Each face only looks for partners among its nearest few dozen,
//!    so this scales to big libraries.
//! 3. A face still on its own then joins the person whose average face it
//!    clearly matches: close to them, and clearly closer than to anyone else.
//!    On a real library this separated a person's own faces from everyone
//!    else's far better than comparing faces one to one. Otherwise it stays
//!    on its own, in "seen once".
//!
//! People the user named, merged or kept out of memories, and faces they confirmed,
//! stay where they are: they
//! anchor their group, and two of them are never joined. Two faces from the
//! same photo are never put together, nor groups the user said are different
//! people, nor a face into a person it was taken out of.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use rusqlite::{params, Connection};

/// Faces sharper than this (variance of the Laplacian on the 112px aligned
/// crop) are clear enough to build groups. The bottom quarter of a real
/// library sat below it, and that quarter caused most wrong joins.
pub const GOOD_SHARPNESS: f32 = 150.0;
/// ... and at least this wide in the photo, in pixels.
pub const GOOD_WIDTH_PX: f32 = 90.0;
/// ... and read this well by the face model (its raw embedding length, see
/// [`backfill_quality`]). On a real library, people's faces sat at 21-25 and
/// a pile of failed faces (turned away, cut off, statues), all "alike" to
/// the model, at 12-20.
pub const GOOD_QUALITY: f32 = 20.0;
/// Below this a face is too poorly read to join anyone.
const MIN_QUALITY: f32 = 16.0;
/// Faces the model can't read all point roughly one way, so they look alike
/// to it whoever they are. A face this alike to the average of the poorly
/// read ones is treated as one of them. On a real library this caught 440
/// faces, none of them a named person's; readable faces sat near 0.05.
const JUNK_ALIKE: f32 = 0.35;
/// A face this alike to a clear one the user said isn't a person (a statue,
/// a face printed on a T-shirt, a poster) is left out of People too. On a
/// real library, 0.55 and above found the same statues and the same
/// strangers the user had removed, and no one they keep.
const NOT_A_PERSON_ALIKE: f32 = 0.55;
/// How many poorly read faces it takes to know that direction.
const JUNK_MIN_FACES: usize = 10;
/// How many nearest faces each face compares itself with.
const NEIGHBOURS: usize = 40;
/// A lone face joins a person this alike to their average face...
const PERSON_JOIN: f32 = 0.50;
/// ... and only this much more alike than to the next person.
const PERSON_MARGIN: f32 = 0.12;
/// A group is a person to join once it has this many faces, or a name.
const PERSON_MIN_FACES: usize = 5;
/// A face, or a group of faces, joins someone the user named (or vouched
/// for) when it is this alike to the faces of theirs it most resembles
/// ([`EXAMPLES`] of them), not only to their average face. Every face the
/// user names, confirms or moves is such an example, so one correction
/// brings along the look-alikes it stands for: glasses, a beard, a younger
/// face. On a real library this found 137 of 161 missing faces of one
/// person (a second group of them among those), with no face of another
/// named person taken.
const EXAMPLE_JOIN: f32 = 0.55;
/// ... and this much more alike to them than to anyone else named.
const EXAMPLE_MARGIN: f32 = 0.10;
/// How many of a person's closest faces a face is compared with.
const EXAMPLES: usize = 3;
/// A face inside a group that doesn't, as a whole, belong to a named
/// person may still join them on its own, by a stricter measure: groups
/// built without the user's help sometimes hold two people.
const EXAMPLE_JOIN_ALONE: f32 = 0.60;
const EXAMPLE_MARGIN_ALONE: f32 = 0.15;

/// Turn the Settings value (a distance, lower = stricter) into the average
/// similarity two groups need to be one person.
pub fn join_similarity(clustering_threshold: f32) -> f32 {
    (1.0 - clustering_threshold).clamp(0.40, 0.70)
}

struct Face {
    id: i64,
    photo: i64,
    cluster: Option<i64>,
    /// Named person or confirmed face: it stays where it is.
    fixed: bool,
    /// The user said this face is this person.
    confirmed: bool,
    /// Let go by a mixed kept group (`loosen_mixed`): what was said about
    /// that group isn't about this face.
    loose: bool,
    good: bool,
    /// Read well enough to join a person at all.
    usable: bool,
    v: Vec<f32>,
}

#[derive(Default)]
struct Group {
    members: Vec<usize>,
    /// The person every fixed member belongs to.
    anchor: Option<i64>,
    photos: HashSet<i64>,
    /// Current clusters of the members.
    origins: HashSet<i64>,
    /// Clusters this group must not join: user-made "not the same person"
    /// marks, and people a member was taken out of.
    forbidden: HashSet<i64>,
    /// Sum of the members' faces; its direction is the group's average face.
    sum: Vec<f32>,
    /// Groups with a face among some member's nearest neighbours.
    links: HashSet<usize>,
}

impl Group {
    /// How alike the two groups' average faces are. On a real library, two
    /// halves of one person scored 0.95 and more, and two different people
    /// (a mother and daughter among them) at most 0.35. A single face
    /// against its own person scored 0.73 typically, and against anyone
    /// else at most 0.43.
    fn alike(&self, other: &Group) -> f32 {
        let n = (dot(&self.sum, &self.sum) * dot(&other.sum, &other.sum)).sqrt();
        if n > 0.0 {
            dot(&self.sum, &other.sum) / n
        } else {
            0.0
        }
    }

    fn add(&mut self, face: &Face) {
        if self.sum.is_empty() {
            self.sum = face.v.clone();
        } else {
            self.sum.iter_mut().zip(&face.v).for_each(|(s, x)| *s += x);
        }
    }
}

impl Group {
    fn compatible(&self, other: &Group) -> bool {
        if let (Some(a), Some(b)) = (self.anchor, other.anchor) {
            if a != b {
                return false;
            }
        }
        if !self.photos.is_disjoint(&other.photos) {
            return false;
        }
        self.forbidden.is_disjoint(&other.origins) && other.forbidden.is_disjoint(&self.origins)
    }
}

struct Candidate {
    sim: f32,
    a: usize,
    b: usize,
}
impl PartialEq for Candidate {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Candidate {
    fn cmp(&self, o: &Self) -> Ordering {
        self.sim
            .total_cmp(&o.sim)
            .then_with(|| o.a.cmp(&self.a))
            .then_with(|| o.b.cmp(&self.b))
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A person (`c`) the user has vouched for: named, merged by hand, kept out
/// of memories, marked as them, set aside, given a birthday, or with a face
/// they confirmed. Their faces all stay with them when faces are regrouped:
/// otherwise a person whose one confirmed face sat a little apart from the
/// rest lost the rest to a new, unnamed person, and every mark stayed behind
/// on the one face.
const VOUCHED: &str = "(COALESCE(c.is_user_named, 0) = 1 OR c.name IS NOT NULL
                  OR COALESCE(c.user_kept, 0) = 1
                  OR EXISTS (SELECT 1 FROM memory_blocks mb
                              WHERE mb.kind = 'person' AND mb.target_key = CAST(c.id AS TEXT))
                  OR EXISTS (SELECT 1 FROM person_marks pm
                              WHERE pm.cluster_id = c.id
                                AND (pm.is_you = 1 OR pm.set_aside = 1 OR pm.birthday IS NOT NULL))
                  OR EXISTS (SELECT 1 FROM faces cf
                              WHERE cf.cluster_id = c.id AND cf.user_confirmed = 1))";

/// Clear faces the user said aren't a person, or aren't a face, as unit
/// vectors. Blurry ones are left out: a smudge resembles every blur.
fn load_rejected(conn: &Connection) -> rusqlite::Result<Vec<Vec<f32>>> {
    let mut stmt =
        conn.prepare("SELECT embedding FROM faces WHERE user_confirmed = -1 AND quality >= ?1")?;
    let rows = stmt.query_map([GOOD_QUALITY], |r| r.get::<_, Vec<u8>>(0))?;
    let mut out = Vec::new();
    for bytes in rows {
        if let Some(e) = crate::ml::FaceEmbedding::from_bytes(&bytes?) {
            out.push(unit(e.vector.to_vec()));
        }
    }
    Ok(out)
}

fn load_faces(conn: &Connection) -> rusqlite::Result<Vec<Face>> {
    let sql = format!(
        "SELECT f.id, f.photo_id, f.cluster_id, f.user_confirmed, f.embedding, f.sharpness,
                f.bbox_width * MAX(COALESCE(p.width, 0), COALESCE(p.height, 0)),
                {VOUCHED}, f.quality
           FROM faces f
           JOIN photos p ON p.id = f.photo_id
           LEFT JOIN face_clusters c ON c.id = f.cluster_id
          WHERE COALESCE(f.user_confirmed, 0) >= 0
          ORDER BY f.id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        let bytes: Vec<u8> = r.get(4)?;
        let cluster: Option<i64> = r.get(2)?;
        let confirmed: i64 = r.get::<_, Option<i64>>(3)?.unwrap_or(0);
        let sharpness: Option<f64> = r.get(5)?;
        let width: Option<f64> = r.get(6)?;
        let named: bool = r.get::<_, Option<bool>>(7)?.unwrap_or(false);
        // Negative: the crop was missing, so it couldn't be measured.
        let quality: Option<f64> = r.get::<_, Option<f64>>(8)?.filter(|q| *q >= 0.0);
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            cluster,
            (confirmed == 1 || named) && cluster.is_some(),
            confirmed,
            bytes,
            sharpness,
            width,
            quality,
        ))
    })?;
    let mut faces = Vec::new();
    let mut junk: Vec<f32> = vec![0.0; 512];
    let mut junk_faces = 0usize;
    for row in rows {
        let (id, photo, cluster, fixed, confirmed, bytes, sharpness, width, quality) = row?;
        let Some(e) = crate::ml::FaceEmbedding::from_bytes(&bytes) else {
            continue;
        };
        let mut v: Vec<f32> = e.vector.to_vec();
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if n > 0.0 {
            v.iter_mut().for_each(|x| *x /= n);
        }
        // A photo without a recorded size isn't held against its faces.
        let wide = match width {
            Some(w) if w > 0.0 => w as f32 >= GOOD_WIDTH_PX,
            _ => true,
        };
        let sharp = sharpness
            .map(|s| s as f32 >= GOOD_SHARPNESS)
            .unwrap_or(false);
        // Not measured yet: judged on sharpness and size alone, as before.
        let read_well = quality.is_none_or(|q| q as f32 >= GOOD_QUALITY);
        if quality.is_some_and(|q| (q as f32) < MIN_QUALITY) && v.len() == junk.len() {
            junk.iter_mut().zip(&v).for_each(|(j, x)| *j += x);
            junk_faces += 1;
        }
        faces.push(Face {
            id,
            photo,
            cluster,
            fixed,
            confirmed: confirmed == 1,
            loose: false,
            good: sharp && wide && read_well,
            usable: quality.is_none_or(|q| q as f32 >= MIN_QUALITY),
            v,
        });
    }
    if junk_faces >= JUNK_MIN_FACES {
        let junk = unit(junk);
        for f in faces.iter_mut().filter(|f| dot(&f.v, &junk) >= JUNK_ALIKE) {
            f.good = false;
            f.usable = false;
        }
    }
    let plain = load_pairs(conn, PLAIN_KEPT)?
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    let named = load_pairs(conn, NAMED)?
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    loosen_mixed(&mut faces, &plain, &named);
    Ok(faces)
}

/// People the user named, and the user themselves.
const NAMED: &str = "SELECT c.id, 0 FROM face_clusters c
     WHERE TRIM(COALESCE(c.name, '')) != ''
        OR EXISTS (SELECT 1 FROM person_marks pm WHERE pm.cluster_id = c.id AND pm.is_you = 1)";

/// Kept groups the user hasn't named, marked or confirmed as anyone in
/// particular. A merge can leave several people in one of these.
const PLAIN_KEPT: &str = "SELECT c.id, 0 FROM face_clusters c
     WHERE TRIM(COALESCE(c.name, '')) = '' AND COALESCE(c.is_user_named, 0) = 0
       AND NOT EXISTS (SELECT 1 FROM memory_blocks mb
                        WHERE mb.kind = 'person' AND mb.target_key = CAST(c.id AS TEXT))
       AND NOT EXISTS (SELECT 1 FROM person_marks pm
                        WHERE pm.cluster_id = c.id
                          AND (pm.is_you = 1 OR pm.set_aside = 1 OR pm.birthday IS NOT NULL))";

/// Two faces this alike are taken for one person: one person's faces sit
/// well above it, unrelated people near zero.
const MIXED_LINK: f32 = 0.45;

/// An unnamed kept group can hold faces of people it isn't: faces that
/// drifted in before they could be read properly, or came along with a
/// merge. Two kinds are free to find their own person again: a face like
/// none of its group-mates, and a face that plainly is someone the user
/// named (their naming says more than keeping a group they never named).
/// Faces that look like each other stay together, so a person the user
/// merged from two looks stays merged. Faces the user confirmed never
/// move, nor does anyone in a named group: there the user has said who
/// it is.
fn loosen_mixed(faces: &mut [Face], plain: &HashSet<i64>, named: &HashSet<i64>) {
    let mut by_cluster: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut examples: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, f) in faces.iter().enumerate() {
        match f.cluster {
            Some(c) if f.fixed && f.usable && plain.contains(&c) => {
                by_cluster.entry(c).or_default().push(i)
            }
            Some(c) if f.fixed && f.good && named.contains(&c) => {
                examples.entry(c).or_default().push(i)
            }
            _ => {}
        }
    }
    let someone_named = |f: &Face| {
        examples.values().filter(|ex| ex.len() >= 3).any(|ex| {
            let mut near: Vec<f32> = ex.iter().map(|&j| dot(&f.v, &faces[j].v)).collect();
            near.select_nth_unstable_by(2, |a, b| b.total_cmp(a));
            near[..3].iter().sum::<f32>() / 3.0 >= EXAMPLE_JOIN_ALONE
        })
    };
    let mut loose = Vec::new();
    for members in by_cluster.values().filter(|m| m.len() >= 2) {
        for &i in members {
            let f = &faces[i];
            if f.confirmed {
                continue;
            }
            let alone = !members
                .iter()
                .any(|&j| j != i && dot(&f.v, &faces[j].v) >= MIXED_LINK);
            if alone || someone_named(f) {
                loose.push(i);
            }
        }
    }
    for i in loose {
        faces[i].fixed = false;
        faces[i].loose = true;
    }
}

fn load_pairs(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<(i64, i64)>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Each face's nearest neighbours among `nodes`, as (i, j, similarity) with
/// i < j, keeping only pairs that could plausibly be one person.
fn neighbour_pairs(faces: &[Face], nodes: &[usize], floor: f32) -> HashMap<(usize, usize), f32> {
    let mut pairs = HashMap::new();
    let mut row: Vec<(f32, usize)> = Vec::with_capacity(nodes.len());
    for &i in nodes {
        row.clear();
        for &j in nodes {
            if i != j {
                let s = dot(&faces[i].v, &faces[j].v);
                if s >= floor {
                    row.push((s, j));
                }
            }
        }
        if row.len() > NEIGHBOURS {
            row.select_nth_unstable_by(NEIGHBOURS, |a, b| b.0.total_cmp(&a.0));
            row.truncate(NEIGHBOURS);
        }
        for &(s, j) in row.iter() {
            pairs.insert((i.min(j), i.max(j)), s);
        }
    }
    pairs
}

/// Regroup the library. Returns how many groups of two or more there are now.
/// What [`regroup`] returns when the user changed people while it was
/// working: nothing was written, and it should simply run again.
pub const CHANGED_WHILE_GROUPING: &str = "People changed while grouping; nothing written";

/// Detect writes from this connection and commits from other connections.
fn input_revision(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    let version = conn.pragma_query_value(None, "data_version", |row| row.get(0))?;
    let changes = conn.query_row("SELECT total_changes()", [], |row| row.get(0))?;
    Ok((version, changes))
}

pub fn regroup(conn: &Connection, clustering_threshold: f32) -> Result<usize, String> {
    regroup_with(conn, clustering_threshold, |_| {})
}

/// [`regroup`], with `meanwhile` run between working out the groups and
/// writing them: where tests make the user's changes that race a regroup.
fn regroup_with(
    conn: &Connection,
    clustering_threshold: f32,
    meanwhile: impl FnOnce(&Connection),
) -> Result<usize, String> {
    let err = |e: rusqlite::Error| format!("Face grouping failed: {e}");
    let join = join_similarity(clustering_threshold);
    // Grouping a big library takes a while, and the user may merge, name
    // or correct someone meanwhile. Writing groups worked out from before
    // that would undo it, or point faces at a person merged away.
    let before = input_revision(conn).map_err(err)?;
    let all = load_faces(conn).map_err(err)?;
    // A rejected face that looks like someone the user keeps (a whole
    // mixed group removed as "not a person" can hold a few of them) says
    // nothing about faces like it.
    let rejected: Vec<Vec<f32>> = load_rejected(conn)
        .map_err(err)?
        .into_iter()
        .filter(|r| {
            !all.iter()
                .any(|f| f.fixed && dot(&f.v, r) >= NOT_A_PERSON_ALIKE)
        })
        .collect();
    let (faces, apart): (Vec<Face>, Vec<Face>) = all
        .into_iter()
        .partition(|f| f.fixed || !rejected.iter().any(|r| dot(&f.v, r) >= NOT_A_PERSON_ALIKE));
    let apart: Vec<(i64, i64)> = apart
        .iter()
        .filter_map(|f| Some((f.id, f.cluster?)))
        .collect();
    if faces.is_empty() && apart.is_empty() {
        return Ok(0);
    }

    let mut forbid: HashMap<i64, HashSet<i64>> = HashMap::new();
    for (a, b) in load_pairs(
        conn,
        "SELECT cluster_a_id, cluster_b_id FROM cluster_cannot_merge",
    )
    .map_err(err)?
    {
        forbid.entry(a).or_default().insert(b);
        forbid.entry(b).or_default().insert(a);
    }
    let mut negatives: HashMap<i64, HashSet<i64>> = HashMap::new();
    for (face, cluster) in
        load_pairs(conn, "SELECT face_id, not_cluster_id FROM face_negatives").map_err(err)?
    {
        negatives.entry(face).or_default().insert(cluster);
    }
    let named: HashSet<i64> = load_pairs(conn, NAMED)
        .map_err(err)?
        .into_iter()
        .map(|(c, _)| c)
        .collect();

    // One group per face to start; fixed faces of one person start together.
    let mut groups: Vec<Group> = Vec::with_capacity(faces.len());
    let mut group_of: Vec<usize> = Vec::with_capacity(faces.len());
    let mut anchor_group: HashMap<i64, usize> = HashMap::new();
    for (i, f) in faces.iter().enumerate() {
        let g = match (f.fixed, f.cluster) {
            (true, Some(c)) => *anchor_group.entry(c).or_insert_with(|| {
                groups.push(Group {
                    anchor: Some(c),
                    ..Group::default()
                });
                groups.len() - 1
            }),
            _ => {
                groups.push(Group::default());
                groups.len() - 1
            }
        };
        let group = &mut groups[g];
        group.members.push(i);
        group.add(f);
        group.photos.insert(f.photo);
        if let Some(c) = f.cluster.filter(|_| !f.loose) {
            group.origins.insert(c);
            if let Some(no) = forbid.get(&c) {
                group.forbidden.extend(no);
            }
        }
        if let Some(no) = negatives.get(&f.id) {
            group.forbidden.extend(no);
        }
        group_of.push(g);
    }
    // Free faces carry their old cluster as an origin, so a "not the same
    // person" mark made on an unnamed group still keeps its faces apart.

    // Build groups from the clear faces.
    let nodes: Vec<usize> = (0..faces.len()).filter(|&i| faces[i].good).collect();
    let floor = join - 0.15;
    let pairs = neighbour_pairs(&faces, &nodes, floor);
    for &(i, j) in pairs.keys() {
        let (a, b) = (group_of[i], group_of[j]);
        if a != b {
            groups[a].links.insert(b);
            groups[b].links.insert(a);
        }
    }
    let mut alive = vec![true; groups.len()];
    let mut heap = BinaryHeap::new();
    for (a, g) in groups.iter().enumerate() {
        for &b in &g.links {
            if a < b {
                heap.push(Candidate {
                    sim: g.alike(&groups[b]),
                    a,
                    b,
                });
            }
        }
    }
    while let Some(Candidate { sim, a, b }) = heap.pop() {
        if sim < join {
            break;
        }
        if !alive[a] || !alive[b] {
            continue;
        }
        // Skip stale entries: one side has grown since.
        if (groups[a].alike(&groups[b]) - sim).abs() > 1e-6 || !groups[a].compatible(&groups[b]) {
            continue;
        }
        let other = std::mem::take(&mut groups[b]);
        alive[b] = false;
        let ga = &mut groups[a];
        ga.anchor = ga.anchor.or(other.anchor);
        ga.photos.extend(other.photos);
        ga.origins.extend(other.origins);
        ga.forbidden.extend(other.forbidden);
        ga.sum.iter_mut().zip(&other.sum).for_each(|(s, x)| *s += x);
        for &m in &other.members {
            group_of[m] = a;
        }
        ga.members.extend(other.members);
        ga.links.extend(other.links);
        ga.links.remove(&a);
        ga.links.remove(&b);
        let neighbours: Vec<usize> = ga.links.iter().copied().filter(|&o| alive[o]).collect();
        for o in neighbours {
            groups[o].links.remove(&b);
            groups[o].links.insert(a);
            heap.push(Candidate {
                sim: groups[a].alike(&groups[o]),
                a: a.min(o),
                b: a.max(o),
            });
        }
    }

    // Faces and groups that resemble some faces of a named person — not
    // necessarily their average face — join them.
    join_by_examples(
        &faces,
        &negatives,
        &named,
        &mut groups,
        &mut group_of,
        &mut alive,
    );

    // A face still on its own joins the person whose average face it
    // clearly matches. The people are fixed first, so the order faces are
    // looked at in doesn't matter.
    let people: Vec<(usize, Vec<f32>)> = (0..groups.len())
        .filter(|&g| {
            alive[g] && (groups[g].members.len() >= PERSON_MIN_FACES || groups[g].anchor.is_some())
        })
        .map(|g| (g, unit(groups[g].sum.clone())))
        .collect();
    for i in 0..faces.len() {
        let own = group_of[i];
        if faces[i].fixed || !faces[i].usable || groups[own].members.len() > 1 {
            continue;
        }
        let mut best: (f32, Option<usize>) = (f32::MIN, None);
        let mut second = f32::MIN;
        for (g, centre) in &people {
            if *g == own || !groups[*g].compatible(&groups[own]) {
                continue;
            }
            let score = dot(centre, &faces[i].v);
            if score > best.0 {
                second = best.0;
                best = (score, Some(*g));
            } else if score > second {
                second = score;
            }
        }
        if let (s, Some(g)) = best {
            if s >= PERSON_JOIN && s - second.max(0.0) >= PERSON_MARGIN {
                let lone = std::mem::take(&mut groups[own]);
                alive[own] = false;
                let gg = &mut groups[g];
                gg.photos.extend(lone.photos);
                gg.origins.extend(lone.origins);
                gg.forbidden.extend(lone.forbidden);
                gg.members.push(i);
                group_of[i] = g;
            }
        }
    }

    meanwhile(conn);
    match write_groups(conn, &faces, &apart, &groups, &alive, before) {
        Ok(Some(n)) => Ok(n),
        Ok(None) => Err(CHANGED_WHILE_GROUPING.to_string()),
        Err(e) => Err(err(e)),
    }
}

/// Mean similarity of `v` to the [`EXAMPLES`] faces among `examples` it is
/// most alike to.
fn closest_examples(v: &[f32], examples: &[&[f32]]) -> f32 {
    let mut top = [f32::MIN; EXAMPLES];
    for e in examples {
        let s = dot(v, e);
        if s > top[EXAMPLES - 1] {
            top[EXAMPLES - 1] = s;
            top.sort_by(|a, b| b.total_cmp(a));
        }
    }
    let n = examples.len().min(EXAMPLES);
    if n == 0 {
        return f32::MIN;
    }
    top[..n].iter().sum::<f32>() / n as f32
}

/// Join unnamed groups and lone faces to the named person whose own faces
/// they resemble ([`EXAMPLE_JOIN`], [`EXAMPLE_MARGIN`]). The examples are
/// the people's faces as they stand before this pass, so nothing chains
/// through a face that joined in it.
fn join_by_examples(
    faces: &[Face],
    negatives: &HashMap<i64, HashSet<i64>>,
    named: &HashSet<i64>,
    groups: &mut [Group],
    group_of: &mut [usize],
    alive: &mut [bool],
) {
    let people: Vec<(usize, Vec<&[f32]>)> = (0..groups.len())
        .filter(|&g| alive[g] && groups[g].anchor.is_some())
        .map(|g| {
            let members = &groups[g].members;
            let good: Vec<&[f32]> = members
                .iter()
                .filter(|&&m| faces[m].good)
                .map(|&m| faces[m].v.as_slice())
                .collect();
            let examples = if good.len() >= EXAMPLES {
                good
            } else {
                members
                    .iter()
                    .filter(|&&m| faces[m].usable)
                    .map(|&m| faces[m].v.as_slice())
                    .collect()
            };
            (g, examples)
        })
        .filter(|(_, e)| !e.is_empty())
        .collect();
    if people.len() < 2 {
        // With one person there is no one to tell them apart from.
        return;
    }
    let is_named = |g: usize| groups[g].anchor.is_some_and(|c| named.contains(&c));
    // The best of `scores` (score, person), and how close the next one is.
    // Someone named wins unless another *named* person comes close: an
    // unnamed group the user once kept together is often that same person
    // in another look, and shouldn't leave the face with no one.
    let pick = |scores: Vec<(f32, usize)>| -> (f32, f32, usize) {
        let Some(&(top, p)) = scores.iter().max_by(|a, b| a.0.total_cmp(&b.0)) else {
            return (f32::MIN, f32::MIN, usize::MAX);
        };
        let rival = |&&(_, q): &&(f32, usize)| q != p && (!is_named(p) || is_named(q));
        let second = scores
            .iter()
            .filter(rival)
            .map(|s| s.0)
            .fold(f32::MIN, f32::max);
        (top, second, p)
    };
    let score = |v: &[f32]| -> (f32, f32, usize) {
        pick(
            people
                .iter()
                .map(|(p, e)| (closest_examples(v, e), *p))
                .collect(),
        )
    };
    let mut joins: Vec<(f32, usize, usize)> = Vec::new();
    // Faces leaving a group that stays: (face, person).
    let mut singles: Vec<(f32, usize, usize)> = Vec::new();
    for g in 0..groups.len() {
        if !alive[g] || groups[g].anchor.is_some() {
            continue;
        }
        let readable: Vec<usize> = groups[g]
            .members
            .iter()
            .copied()
            .filter(|&m| faces[m].usable)
            .collect();
        if readable.is_empty() {
            continue;
        }
        let (top, second, p) = pick(
            people
                .iter()
                .map(|(p, examples)| {
                    let score = readable
                        .iter()
                        .map(|&m| closest_examples(&faces[m].v, examples))
                        .sum::<f32>()
                        / readable.len() as f32;
                    (score, *p)
                })
                .collect(),
        );
        if top >= EXAMPLE_JOIN && top - second.max(0.0) >= EXAMPLE_MARGIN {
            joins.push((top, g, p));
        } else if groups[g].members.len() > 1 {
            for &m in &readable {
                let (s, second, p) = score(&faces[m].v);
                if s >= EXAMPLE_JOIN_ALONE && s - second.max(0.0) >= EXAMPLE_MARGIN_ALONE {
                    singles.push((s, m, p));
                }
            }
        }
    }
    joins.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, g, p) in joins {
        if !alive[g] || !alive[p] {
            continue;
        }
        if !groups[p].compatible(&groups[g]) {
            // Kept apart by a photo they share (a collage, a mirror) or by
            // the user's word about some of the faces: each face is judged
            // on its own (below), those in shared photos or marked stay.
            for m in groups[g].members.clone() {
                if faces[m].usable {
                    singles.push((f32::MAX, m, p));
                }
            }
            continue;
        }
        let other = std::mem::take(&mut groups[g]);
        alive[g] = false;
        let person = &mut groups[p];
        person.photos.extend(other.photos);
        person.origins.extend(other.origins);
        person.forbidden.extend(other.forbidden);
        if !other.sum.is_empty() {
            person
                .sum
                .iter_mut()
                .zip(&other.sum)
                .for_each(|(s, x)| *s += x);
        }
        for &m in &other.members {
            group_of[m] = p;
        }
        person.members.extend(other.members);
    }
    singles.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, m, p) in singles {
        let from = group_of[m];
        if !alive[p] || from == p || groups[from].anchor.is_some() {
            continue;
        }
        let photo = faces[m].photo;
        let person = &groups[p];
        let forbidden = faces[m]
            .cluster
            .filter(|_| !faces[m].loose)
            .is_some_and(|c| person.forbidden.contains(&c))
            || person.photos.contains(&photo)
            || negatives
                .get(&faces[m].id)
                .is_some_and(|no| !no.is_disjoint(&person.origins));
        if forbidden {
            continue;
        }
        // Out of its group: the group keeps its other faces and photos.
        let g = &mut groups[from];
        g.members.retain(|&x| x != m);
        if !g.members.iter().any(|&x| faces[x].photo == photo) {
            g.photos.remove(&photo);
        }
        if !g.sum.is_empty() {
            g.sum.iter_mut().zip(&faces[m].v).for_each(|(s, x)| *s -= x);
        }
        if g.members.is_empty() {
            alive[from] = false;
        }
        let person = &mut groups[p];
        person.members.push(m);
        person.photos.insert(photo);
        if let Some(c) = faces[m].cluster.filter(|_| !faces[m].loose) {
            person.origins.insert(c);
        }
        person
            .sum
            .iter_mut()
            .zip(&faces[m].v)
            .for_each(|(s, x)| *s += x);
        group_of[m] = p;
    }
}

/// Save the groups, keeping cluster ids where a group is mostly an existing
/// cluster, so names, hidden people and review state stay put.
fn write_groups(
    conn: &Connection,
    faces: &[Face],
    apart: &[(i64, i64)],
    groups: &[Group],
    alive: &[bool],
    before: (i64, i64),
) -> rusqlite::Result<Option<usize>> {
    // Taking the write lock first: nobody can change people between the
    // check and the writes.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if input_revision(&tx)? != before {
        return Ok(None);
    }
    let named: HashSet<i64> = {
        let mut stmt = tx.prepare(&format!("SELECT c.id FROM face_clusters c WHERE {VOUCHED}"))?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids
    };

    // Biggest groups pick their id first.
    let mut order: Vec<usize> = (0..groups.len()).filter(|&g| alive[g]).collect();
    order.sort_by_key(|&g| std::cmp::Reverse(groups[g].members.len()));
    let mut taken: HashSet<i64> = groups
        .iter()
        .zip(alive)
        .filter_map(|(g, &a)| if a { g.anchor } else { None })
        .collect();
    let mut target: Vec<Option<i64>> = vec![None; groups.len()];
    for &g in &order {
        if let Some(a) = groups[g].anchor {
            target[g] = Some(a);
            continue;
        }
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for &m in &groups[g].members {
            if let Some(c) = faces[m].cluster {
                if !named.contains(&c) {
                    *counts.entry(c).or_default() += 1;
                }
            }
        }
        let mut counts: Vec<(i64, usize)> = counts.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if let Some(&(c, _)) = counts.iter().find(|(c, _)| !taken.contains(c)) {
            taken.insert(c);
            target[g] = Some(c);
        }
    }

    let mut moved_to: HashMap<i64, HashMap<i64, usize>> = HashMap::new();
    let mut affected = std::collections::BTreeSet::new();
    // Like something the user said isn't a person: out of People.
    for &(id, old) in apart {
        tx.execute(
            "UPDATE faces SET cluster_id = NULL WHERE id = ?1 AND cluster_id = ?2",
            params![id, old],
        )?;
        affected.insert(old);
    }
    let mut multi = 0usize;
    for &g in &order {
        let id = match target[g] {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO face_clusters (face_count, photo_count) VALUES (0, 0)",
                    [],
                )?;
                let id = tx.last_insert_rowid();
                affected.insert(id);
                // A reused id is a new person, not where an old one went.
                tx.execute("DELETE FROM cluster_redirects WHERE old_id = ?1", [id])?;
                id
            }
        };
        if groups[g].members.len() > 1 {
            multi += 1;
        }
        for &m in &groups[g].members {
            let f = &faces[m];
            if f.cluster != Some(id) {
                affected.insert(id);
                if let Some(old) = f.cluster {
                    affected.insert(old);
                    *moved_to.entry(old).or_default().entry(id).or_default() += 1;
                }
                tx.execute(
                    "UPDATE faces SET cluster_id = ?1 WHERE id = ?2",
                    params![id, f.id],
                )?;
            }
        }
    }

    // Clusters nobody is left in: carry the user's marks over to where most
    // of their faces went, then remove them.
    let empty: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM face_clusters c
              WHERE NOT EXISTS (SELECT 1 FROM faces f WHERE f.cluster_id = c.id)
                AND COALESCE(c.is_user_named, 0) = 0 AND c.name IS NULL
                AND COALESCE(c.user_kept, 0) = 0",
        )?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids
    };
    for old in empty {
        affected.remove(&old);
        if let Some(new) = moved_to.get(&old).and_then(|m| {
            m.iter()
                .max_by_key(|(id, n)| (**n, -**id))
                .map(|(id, _)| *id)
        }) {
            crate::db::face_repo::FaceRepo::redirect_tx(&tx, old, new)?;
            tx.execute(
                "UPDATE OR IGNORE cluster_cannot_merge SET cluster_a_id = ?2 WHERE cluster_a_id = ?1",
                params![old, new],
            )?;
            tx.execute(
                "UPDATE OR IGNORE cluster_cannot_merge SET cluster_b_id = ?2 WHERE cluster_b_id = ?1",
                params![old, new],
            )?;
            tx.execute(
                "UPDATE OR IGNORE face_negatives SET not_cluster_id = ?2 WHERE not_cluster_id = ?1",
                params![old, new],
            )?;
            tx.execute(
                "UPDATE person_merges SET target_id = ?2 WHERE target_id = ?1",
                params![old, new],
            )?;
        }
        for sql in [
            "DELETE FROM cluster_cannot_merge WHERE cluster_a_id = ?1 OR cluster_b_id = ?1",
            "DELETE FROM face_negatives WHERE not_cluster_id = ?1",
            "DELETE FROM person_merges WHERE target_id = ?1",
            "DELETE FROM face_review_queue WHERE candidate_cluster_id = ?1",
            "DELETE FROM photo_inferred_identities WHERE cluster_id = ?1",
            "DELETE FROM person_gallery_embeddings WHERE cluster_id = ?1",
            "DELETE FROM face_clusters WHERE id = ?1",
        ] {
            tx.execute(sql, params![old])?;
        }
    }
    tx.execute(
        "DELETE FROM cluster_cannot_merge WHERE cluster_a_id = cluster_b_id",
        [],
    )?;
    for id in affected {
        crate::db::face_repo::FaceRepo::refresh_cluster_stats_tx(&tx, id)?;
        crate::db::face_repo::FaceRepo::refresh_gallery_tx(&tx, id)?;
    }
    tx.commit()?;
    Ok(Some(multi))
}

/// Measure sharpness for faces found before it was stored, from their saved
/// crops. Faces whose crop is missing stay unmeasured (and count as blurry).
pub fn backfill_sharpness(
    conn: &Connection,
    faces_dir: &std::path::Path,
) -> rusqlite::Result<usize> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM faces WHERE sharpness IS NULL")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids
    };
    if ids.is_empty() {
        return Ok(0);
    }
    let tx = conn.unchecked_transaction()?;
    let mut done = 0;
    for id in ids {
        let Ok(img) = image::open(faces_dir.join(format!("{id}.jpg"))) else {
            continue;
        };
        let s = super::FaceProcessor::laplacian_variance(&img.to_rgb8());
        tx.execute(
            "UPDATE faces SET sharpness = ?1 WHERE id = ?2",
            params![s, id],
        )?;
        done += 1;
    }
    tx.commit()?;
    Ok(done)
}

/// Whether `model`'s embedding length is the quality scale the thresholds
/// here were measured on (AdaFace).
pub fn measures_quality(model: &str) -> bool {
    model.to_ascii_lowercase().contains("adaface")
}

/// Measure quality ([`GOOD_QUALITY`]) for faces found before it was stored,
/// from their saved crops. Only the number is written: the faces, their
/// embeddings and their people stay as they are. A face whose crop is
/// missing is marked unmeasurable (-1), so it isn't looked for again.
pub fn backfill_quality(
    conn: &Connection,
    faces_dir: &std::path::Path,
    embedder: &mut crate::ml::LocalEmbedder,
) -> rusqlite::Result<usize> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM faces WHERE quality IS NULL")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids
    };
    let mut done = 0;
    for chunk in ids.chunks(32) {
        let mut found = Vec::new();
        let mut crops = Vec::new();
        let mut missing = Vec::new();
        for &id in chunk {
            if let Ok(img) = image::open(faces_dir.join(format!("{id}.jpg"))) {
                let rgb = img.to_rgb8();
                let rgb = if rgb.dimensions() == (112, 112) {
                    rgb
                } else {
                    image::imageops::resize(&rgb, 112, 112, image::imageops::FilterType::Triangle)
                };
                found.push(id);
                crops.push(rgb);
            } else {
                missing.push(id);
            }
        }
        // Measured before taking the write lock: holding it through the
        // model kept the user's own changes waiting for minutes.
        let measured = if crops.is_empty() {
            Vec::new()
        } else {
            embedder.embed_batch_with_quality(&crops)
        };
        let tx = conn.unchecked_transaction()?;
        for id in missing {
            tx.execute("UPDATE faces SET quality = -1 WHERE id = ?1", [id])?;
        }
        for (id, e) in found.iter().zip(measured) {
            if let Some((_, q)) = e {
                tx.execute(
                    "UPDATE faces SET quality = ?1 WHERE id = ?2",
                    params![q, id],
                )?;
                done += 1;
            }
        }
        tx.commit()?;
    }
    Ok(done)
}

/// Below this similarity to the person (their confirmed faces, or the group
/// as a whole) a face is worth asking about.
const DOUBT: f32 = 0.55;
/// A face goes out with a rejected one when it is at least this alike...
const LOOKALIKE: f32 = 0.70;
/// ... and this much more like the rejected face than like the person.
const LOOKALIKE_MARGIN: f32 = 0.10;

/// (id, confirmed, unit embedding) of each face in a person.
fn person_faces(conn: &Connection, cluster: i64) -> rusqlite::Result<Vec<(i64, bool, Vec<f32>)>> {
    let mut stmt = conn.prepare(
        "SELECT id, COALESCE(user_confirmed, 0), embedding FROM faces
          WHERE cluster_id = ?1 AND COALESCE(user_confirmed, 0) >= 0",
    )?;
    let rows = stmt.query_map([cluster], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)? == 1,
            r.get::<_, Vec<u8>>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, confirmed, bytes) = row?;
        if let Some(e) = crate::ml::FaceEmbedding::from_bytes(&bytes) {
            out.push((id, confirmed, unit(e.vector.to_vec())));
        }
    }
    Ok(out)
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

fn centre<'a>(faces: impl Iterator<Item = &'a Vec<f32>>) -> Option<Vec<f32>> {
    let mut sum: Option<Vec<f32>> = None;
    for v in faces {
        match &mut sum {
            Some(s) => s.iter_mut().zip(v).for_each(|(a, b)| *a += b),
            None => sum = Some(v.clone()),
        }
    }
    sum.map(unit)
}

/// The faces of a person worth asking about, most doubtful first. A face
/// close to one the user already confirmed, or to the person as a whole,
/// isn't asked: confirming one face settles the ones that look like it.
pub fn doubtful_faces(conn: &Connection, cluster: i64) -> rusqlite::Result<Vec<i64>> {
    let faces = person_faces(conn, cluster)?;
    let Some(c) = centre(faces.iter().map(|f| &f.2)) else {
        return Ok(Vec::new());
    };
    let confirmed: Vec<&Vec<f32>> = faces.iter().filter(|f| f.1).map(|f| &f.2).collect();
    let mut doubtful: Vec<(f32, i64)> = faces
        .iter()
        .filter(|f| !f.1)
        .filter_map(|(id, _, v)| {
            let to_confirmed = confirmed.iter().map(|k| dot(k, v)).fold(f32::MIN, f32::max);
            let score = dot(&c, v).max(to_confirmed);
            (score < DOUBT).then_some((score, *id))
        })
        .collect();
    doubtful.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    Ok(doubtful.into_iter().map(|(_, id)| id).collect())
}

/// Your people's doubtful faces ([`doubtful_faces`]), the people with the
/// most doubts first. This is everything worth asking the user about: the
/// faces that clearly belong are never questions, and neither are people
/// only ever in the background or set aside ([`crate::services::circle`]),
/// nor faces too small or blurred to judge.
pub fn all_doubts(conn: &Connection) -> rusqlite::Result<Vec<(i64, Vec<i64>)>> {
    let clusters = crate::services::circle::close_people(conn)?;
    let prominent: HashSet<i64> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT f.id FROM faces f
              WHERE f.cluster_id IS NOT NULL AND COALESCE(f.user_confirmed, 0) = 0
                AND {}",
            crate::services::circle::PROMINENT
        ))?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = Vec::new();
    for cluster in clusters {
        let doubts: Vec<i64> = doubtful_faces(conn, cluster)?
            .into_iter()
            .filter(|f| prominent.contains(f))
            .collect();
        if !doubts.is_empty() {
            out.push((cluster, doubts));
        }
    }
    out.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    Ok(out)
}

/// Unconfirmed faces of `cluster` that look much more like `face` than like
/// the rest of the person: when the user says `face` isn't them, these go too.
pub fn lookalikes_in(conn: &Connection, face: i64, cluster: i64) -> rusqlite::Result<Vec<i64>> {
    let faces = person_faces(conn, cluster)?;
    let Some(x) = faces.iter().find(|f| f.0 == face).map(|f| f.2.clone()) else {
        return Ok(Vec::new());
    };
    let near: Vec<&(i64, bool, Vec<f32>)> = faces
        .iter()
        .filter(|f| f.0 != face && !f.1 && dot(&f.2, &x) >= LOOKALIKE)
        .collect();
    if near.is_empty() {
        return Ok(Vec::new());
    }
    // The person as a whole, without the rejected face.
    let Some(person) = centre(faces.iter().filter(|f| f.0 != face).map(|f| &f.2)) else {
        return Ok(Vec::new());
    };
    let going: Vec<i64> = near
        .into_iter()
        .filter(|f| dot(&f.2, &x) >= dot(&f.2, &person) + LOOKALIKE_MARGIN)
        .map(|f| f.0)
        .collect();
    // Half the person looking like the rejected face means the "no" is
    // more likely a slip than a stranger: leave the rest to the user.
    if going.len() * 2 >= faces.len() {
        return Ok(Vec::new());
    }
    Ok(going)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_schema;

    /// A face of person `who` (0, 1, ...): their own direction, plus a little
    /// of a direction shared by everyone, and a per-face wobble.
    fn embedding(who: usize, wobble: usize, toward: Option<(usize, f32)>) -> Vec<u8> {
        let mut v = vec![0f32; 512];
        v[who] = 1.0;
        v[400] = 0.3;
        v[100 + wobble] = 0.35;
        if let Some((other, w)) = toward {
            v[who] = 1.0 - w;
            v[other] = w;
        }
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().flat_map(|x| (x / n).to_le_bytes()).collect()
    }

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        create_schema(&conn).unwrap();
        for id in 1..=40 {
            conn.execute(
                "INSERT INTO photos (id, file_path, file_name, file_hash, file_size, width, height)
                 VALUES (?1, ?2, ?3, ?4, 100, 4000, 3000)",
                params![
                    id,
                    format!("p/{id}.jpg"),
                    format!("{id}.jpg"),
                    format!("h{id}")
                ],
            )
            .unwrap();
        }
        conn
    }

    fn face(conn: &Connection, id: i64, photo: i64, emb: Vec<u8>, sharpness: f32) {
        conn.execute(
            "INSERT INTO faces (id, photo_id, bbox_x, bbox_y, bbox_width, bbox_height,
                                embedding, confidence, sharpness)
             VALUES (?1, ?2, 0.1, 0.1, 0.05, 0.05, ?3, 0.9, ?4)",
            params![id, photo, emb, sharpness],
        )
        .unwrap();
    }

    fn cluster_of(conn: &Connection, id: i64) -> Option<i64> {
        conn.query_row("SELECT cluster_id FROM faces WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    }

    /// Two people, six photos each, together in photos 1-3.
    fn two_people(conn: &Connection) {
        for k in 0..6 {
            face(conn, 10 + k, 1 + k, embedding(0, k as usize, None), 400.0);
            face(
                conn,
                20 + k,
                if k < 3 { 1 + k } else { 10 + k },
                embedding(1, k as usize, None),
                400.0,
            );
        }
    }

    #[test]
    fn people_come_together_and_never_twice_from_one_photo() {
        let conn = db();
        two_people(&conn);
        assert_eq!(regroup(&conn, 0.45).unwrap(), 2);
        let a = cluster_of(&conn, 10);
        let b = cluster_of(&conn, 20);
        assert_ne!(a, b);
        for k in 0..6 {
            assert_eq!(cluster_of(&conn, 10 + k), a);
            assert_eq!(cluster_of(&conn, 20 + k), b);
        }
        // Running again changes nothing, ids included.
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 10), a);
        assert_eq!(cluster_of(&conn, 20), b);
    }

    #[test]
    fn a_change_made_while_grouping_is_not_undone() {
        let conn = db();
        two_people(&conn);
        regroup(&conn, 0.45).unwrap();
        let a = cluster_of(&conn, 10).unwrap();
        let b = cluster_of(&conn, 20).unwrap();
        // The user merges the two while grouping is working.
        let out = regroup_with(&conn, 0.45, |c| {
            c.execute(
                "UPDATE faces SET cluster_id = ?1 WHERE cluster_id = ?2",
                [a, b],
            )
            .unwrap();
            c.execute("UPDATE face_clusters SET user_kept = 1 WHERE id = ?1", [a])
                .unwrap();
            c.execute("DELETE FROM face_clusters WHERE id = ?1", [b])
                .unwrap();
        });
        assert_eq!(out, Err(CHANGED_WHILE_GROUPING.to_string()));
        assert_eq!(cluster_of(&conn, 20), Some(a), "the merge was undone");
        // Run again, it keeps the merge.
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 20), Some(a));
    }

    #[test]
    fn a_kept_unnamed_person_lets_go_of_a_face_unlike_all_the_rest() {
        let conn = db();
        two_people(&conn);
        regroup(&conn, 0.45).unwrap();
        let a = cluster_of(&conn, 10).unwrap();
        let b = cluster_of(&conn, 20).unwrap();
        // One of B's faces ends up inside A, who is kept (merged before).
        conn.execute("UPDATE faces SET cluster_id = ?1 WHERE id = 23", [a])
            .unwrap();
        conn.execute("UPDATE face_clusters SET user_kept = 1 WHERE id = ?1", [a])
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 23), Some(b), "it goes back to B");
        for k in 0..6 {
            assert_eq!(cluster_of(&conn, 10 + k), Some(a), "A stays whole");
        }

        // A's faces in a kept group of someone else go to A once A is named,
        // even with several of them there to look like each other.
        conn.execute(
            "INSERT INTO face_clusters (id, user_kept) VALUES (70, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE faces SET cluster_id = 70 WHERE id IN (13, 14, 15, 24, 25)",
            [],
        )
        .unwrap();
        conn.execute("UPDATE face_clusters SET name = 'Asha' WHERE id = ?1", [a])
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        for id in [13, 14, 15] {
            assert_eq!(cluster_of(&conn, id), Some(a), "face {id} is Asha's");
        }
        conn.execute("UPDATE face_clusters SET name = NULL WHERE id = ?1", [a])
            .unwrap();

        // Once the user names A, what's in A is theirs to say.
        conn.execute("UPDATE faces SET cluster_id = ?1 WHERE id = 23", [a])
            .unwrap();
        conn.execute("UPDATE face_clusters SET name = 'Asha' WHERE id = ?1", [a])
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 23), Some(a));
    }

    #[test]
    fn a_person_with_a_confirmed_face_stays_whole() {
        // An unnamed person, one of whose faces the user confirmed: a face
        // of someone else they moved in. The rest must not leave for a new
        // person and leave the id (and its marks) behind on that one face.
        let conn = db();
        two_people(&conn);
        conn.execute("INSERT INTO face_clusters (id) VALUES (40)", [])
            .unwrap();
        conn.execute(
            "UPDATE faces SET cluster_id = 40 WHERE id BETWEEN 10 AND 15",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE faces SET cluster_id = 40, user_confirmed = 1 WHERE id = 25",
            [],
        )
        .unwrap();
        regroup(&conn, 0.45).unwrap();
        for k in 0..6 {
            assert_eq!(cluster_of(&conn, 10 + k), Some(40), "face {} left", 10 + k);
        }
        assert_eq!(cluster_of(&conn, 25), Some(40));
    }

    #[test]
    fn named_people_keep_their_faces_and_their_id() {
        let conn = db();
        conn.execute(
            "INSERT INTO face_clusters (id, name, is_user_named) VALUES (77, 'Asha', 1)",
            [],
        )
        .unwrap();
        two_people(&conn);
        conn.execute("UPDATE faces SET cluster_id = 77 WHERE id IN (10, 11)", [])
            .unwrap();
        // A face of the other person the user filed under Asha stays there.
        conn.execute("UPDATE faces SET cluster_id = 77 WHERE id = 25", [])
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        for k in 0..6 {
            assert_eq!(cluster_of(&conn, 10 + k), Some(77));
        }
        assert_eq!(cluster_of(&conn, 25), Some(77));
        assert_ne!(cluster_of(&conn, 20), Some(77));
    }

    /// A face of person 0 in another look (glasses): mostly its own
    /// direction, so far from their average face.
    fn other_look(wobble: usize) -> Vec<u8> {
        let mut v = vec![0f32; 512];
        v[0] = 0.3;
        v[50] = 0.95;
        v[400] = 0.3;
        v[100 + wobble] = 0.3;
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().flat_map(|x| (x / n).to_le_bytes()).collect()
    }

    #[test]
    fn faces_like_the_ones_a_user_corrected_join_that_person() {
        let conn = db();
        conn.execute_batch(
            "INSERT INTO face_clusters (id, name, is_user_named) VALUES (77, 'Asha', 1), (78, 'Ben', 1);",
        )
        .unwrap();
        // Asha, and three faces of hers in glasses the user put with her.
        for k in 0..4 {
            face(&conn, 10 + k, 1 + k, embedding(0, k as usize, None), 400.0);
        }
        for k in 0..3 {
            face(&conn, 14 + k, 5 + k, other_look(k as usize), 400.0);
        }
        for k in 0..6 {
            face(&conn, 20 + k, 10 + k, embedding(1, k as usize, None), 400.0);
        }
        conn.execute_batch(
            "UPDATE faces SET cluster_id = 77 WHERE id BETWEEN 10 AND 16;
             UPDATE faces SET user_confirmed = 1 WHERE id BETWEEN 14 AND 16;
             UPDATE faces SET cluster_id = 78 WHERE id BETWEEN 20 AND 25;",
        )
        .unwrap();
        // More of her in glasses, one in a photo she is already in (a
        // collage), and two in one photo: one the user said isn't her.
        for k in 0..4 {
            face(&conn, 30 + k, 20 + k, other_look(10 + k as usize), 400.0);
        }
        face(&conn, 34, 2, other_look(20), 400.0);
        face(&conn, 35, 30, other_look(21), 400.0);
        face(&conn, 36, 30, other_look(22), 400.0);
        conn.execute(
            "INSERT INTO face_negatives (face_id, not_cluster_id) VALUES (36, 77)",
            [],
        )
        .unwrap();

        regroup(&conn, 0.45).unwrap();
        for id in 30..34 {
            assert_eq!(
                cluster_of(&conn, id),
                Some(77),
                "face {id} should be Asha's"
            );
        }
        assert_ne!(cluster_of(&conn, 34), Some(77), "two of her in one photo");
        assert_eq!(cluster_of(&conn, 35), Some(77));
        assert_ne!(
            cluster_of(&conn, 36),
            Some(77),
            "the user said it isn't her"
        );
        for k in 0..6 {
            assert_eq!(cluster_of(&conn, 20 + k), Some(78));
        }
    }

    #[test]
    fn faces_like_one_the_user_said_is_not_a_person_leave_people() {
        let conn = db();
        two_people(&conn);
        // A statue the user removed, and the same statue in two more photos.
        face(&conn, 30, 30, embedding(5, 0, None), 400.0);
        face(&conn, 31, 31, embedding(5, 1, None), 400.0);
        face(&conn, 32, 32, embedding(5, 2, None), 400.0);
        regroup(&conn, 0.45).unwrap();
        assert!(cluster_of(&conn, 31).is_some());
        conn.execute(
            "UPDATE faces SET cluster_id = NULL, user_confirmed = -1, quality = 25 WHERE id = 30",
            [],
        )
        .unwrap();
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 31), None);
        assert_eq!(cluster_of(&conn, 32), None);
        // Everyone else stays.
        assert!(cluster_of(&conn, 10).is_some());
        assert!(cluster_of(&conn, 20).is_some());
        // Removing a face that looks like someone the user keeps doesn't
        // take their look-alikes away.
        conn.execute(
            "INSERT INTO face_clusters (id, name, is_user_named) VALUES (90, 'Asha', 1)",
            [],
        )
        .unwrap();
        conn.execute("UPDATE faces SET cluster_id = 90 WHERE id = 32", [])
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        assert!(
            cluster_of(&conn, 31).is_some(),
            "looks like Asha, whom the user keeps"
        );
        conn.execute("UPDATE faces SET cluster_id = NULL WHERE id = 32", [])
            .unwrap();
        conn.execute("DELETE FROM face_clusters WHERE id = 90", [])
            .unwrap();
        // A blurry one teaches nothing: a smudge resembles every blur.
        conn.execute("UPDATE faces SET quality = 12 WHERE id = 30", [])
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        assert!(cluster_of(&conn, 31).is_some());
    }

    #[test]
    fn blurry_faces_join_only_on_a_clear_match() {
        let conn = db();
        two_people(&conn);
        face(&conn, 30, 30, embedding(0, 7, None), 20.0);
        // Half one person, half the other: it stays on its own.
        face(&conn, 31, 31, embedding(0, 8, Some((1, 0.5))), 20.0);
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 30), cluster_of(&conn, 10));
        let lone = cluster_of(&conn, 31);
        assert!(lone.is_some());
        assert_ne!(lone, cluster_of(&conn, 10));
        assert_ne!(lone, cluster_of(&conn, 20));
    }

    #[test]
    fn groups_marked_as_different_people_stay_apart() {
        let conn = db();
        for k in 0..6 {
            face(&conn, 10 + k, 1 + k, embedding(0, k as usize, None), 400.0);
        }
        conn.execute_batch(
            "INSERT INTO face_clusters (id) VALUES (5), (6);
             UPDATE faces SET cluster_id = 5 WHERE id IN (10, 11, 12);
             UPDATE faces SET cluster_id = 6 WHERE id IN (13, 14, 15);
             INSERT INTO cluster_cannot_merge (cluster_a_id, cluster_b_id) VALUES (5, 6);",
        )
        .unwrap();
        regroup(&conn, 0.45).unwrap();
        assert_eq!(cluster_of(&conn, 10), Some(5));
        assert_eq!(cluster_of(&conn, 13), Some(6));
        assert_eq!(cluster_of(&conn, 15), Some(6));
    }

    #[test]
    fn people_merged_by_hand_stay_merged() {
        let conn = db();
        two_people(&conn);
        regroup(&conn, 0.45).unwrap();
        let a = cluster_of(&conn, 10).unwrap();
        let b = cluster_of(&conn, 20).unwrap();
        // The user says these are one person (the model disagrees).
        crate::db::FaceRepo::new(&conn)
            .merge_clusters(b, a)
            .unwrap()
            .unwrap();
        regroup(&conn, 0.45).unwrap();
        for k in 0..6 {
            assert_eq!(cluster_of(&conn, 10 + k), Some(a));
            assert_eq!(cluster_of(&conn, 20 + k), Some(a));
        }
    }

    #[test]
    fn only_real_doubts_are_asked_and_a_no_takes_lookalikes_along() {
        let conn = db();
        conn.execute("INSERT INTO face_clusters (id) VALUES (9)", [])
            .unwrap();
        for k in 0..6 {
            face(&conn, 10 + k, 1 + k, embedding(0, k as usize, None), 400.0);
        }
        // Three faces of someone else got into the person.
        for k in 0..3 {
            face(&conn, 30 + k, 20 + k, embedding(5, k as usize, None), 400.0);
        }
        conn.execute("UPDATE faces SET cluster_id = 9", []).unwrap();
        let asked = doubtful_faces(&conn, 9).unwrap();
        assert_eq!(asked.len(), 3);
        assert!(asked.iter().all(|id| (30..33).contains(id)));
        // Rejecting one of them takes the other two along.
        let mut along = lookalikes_in(&conn, 30, 9).unwrap();
        along.sort();
        assert_eq!(along, vec![31, 32]);
        // Nobody of the person goes with them.
        assert!(lookalikes_in(&conn, 10, 9).unwrap().is_empty());
    }
}
