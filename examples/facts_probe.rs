//! Where gathering facts spends its time: `cargo run --example facts_probe -- <db>`.
use std::time::Instant;

fn main() {
    let db = std::env::args().nth(1).expect("db path");
    let conn = rusqlite::Connection::open(&db).expect("open");
    let ids: Vec<i64> = serde_json::from_str(
        &conn
            .query_row("SELECT photo_ids_json FROM album_suggestions WHERE kind = 'event' LIMIT 1 OFFSET 3", [], |r| r.get::<_, String>(0))
            .unwrap(),
    )
    .unwrap();
    let today = chrono::Local::now().date_naive();
    for _ in 0..2 {
        let t = Instant::now();
        let facts = smriti::services::story::Facts::gather(&conn, &ids);
        let a = t.elapsed();
        let t = Instant::now();
        let _ = smriti::services::concepts::dominant(&conn, &ids);
        let b = t.elapsed();
        let t = Instant::now();
        let _ = smriti::services::circle::you(&conn);
        let c = t.elapsed();
        let t = Instant::now();
        let _ =
            smriti::services::title_writer::Moment::gather(&conn, "day_out", &ids, &facts, today);
        let d = t.elapsed();
        let t = Instant::now();
        let home = smriti::services::album_suggestions::home(&conn).map(|(c, k, _, _)| (c, k));
        let e = t.elapsed();
        let t = Instant::now();
        let _ = smriti::services::story::Facts::gather_with_home(&conn, &ids, home);
        let f = t.elapsed();
        eprintln!("home {e:?}, facts given home {f:?}");
        eprintln!(
            "{} photos: facts {a:?}, things {b:?}, you {c:?}, moment {d:?}",
            ids.len()
        );
    }
}
