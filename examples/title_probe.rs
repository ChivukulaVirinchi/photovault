//! Titles for a library copy, with timings: `cargo run --example title_probe -- <db>`.
use std::time::Instant;

fn main() {
    let db = std::env::args().nth(1).expect("db path");
    let conn = rusqlite::Connection::open(&db).expect("open");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS written_titles (key TEXT PRIMARY KEY, drafts TEXT NOT NULL);",
    )
    .expect("table");
    let today = chrono::Local::now().date_naive();
    let t = Instant::now();
    let cards = smriti::services::memories::generate_for_today(&conn, today).expect("memories");
    eprintln!(
        "== memories: {} cards in {:.1}s",
        cards.len(),
        t.elapsed().as_secs_f32()
    );
    for c in &cards {
        eprintln!("MEMORY {:?}: {}", c.kind, c.title);
    }
    let mut stmt = conn
        .prepare("SELECT kind, title, photo_ids_json FROM album_suggestions WHERE kind IN ('event','gathering') LIMIT 25")
        .expect("ideas");
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("rows")
        .flatten()
        .collect();
    let t = Instant::now();
    for (kind, old, ids) in &rows {
        let ids: Vec<i64> = serde_json::from_str(ids).unwrap_or_default();
        let one = Instant::now();
        let new = smriti::services::album_suggestions::fresh_title(
            &conn,
            kind,
            &ids,
            &[],
            &smriti::services::title_writer::Budget::new(std::time::Duration::from_secs(600)),
        );
        eprintln!(
            "IDEA {kind} ({} photos, {} ms): {old}  =>  {new:?}",
            ids.len(),
            one.elapsed().as_millis()
        );
    }
    eprintln!(
        "== {} ideas in {:.1}s",
        rows.len(),
        t.elapsed().as_secs_f32()
    );
}
