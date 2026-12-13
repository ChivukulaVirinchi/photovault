//! Lists the journeys found in a real library, for a look by eye. Reads
//! only; run against a library's database or a copy:
//!
//! ```text
//! SMRITI_JOURNEYS_DB=path/to/photovault.db cargo test --test journeys_eval -- --ignored --nocapture
//! ```
//!
//! Names come from the GeoNames data when it's installed
//! (`SMRITI_ASSET_DIR` points at it otherwise).

use rusqlite::{Connection, OpenFlags};
use smriti::services::journeys;

#[test]
#[ignore = "needs a real library"]
fn journeys_as_found() {
    let Ok(path) = std::env::var("SMRITI_JOURNEYS_DB") else {
        eprintln!("SMRITI_JOURNEYS_DB not set");
        return;
    };
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let started = std::time::Instant::now();
    let found = journeys::find_with_home(&conn, None);
    let took = started.elapsed();
    let summaries = journeys::route::summaries(&conn, &found);
    println!("{} journeys in {took:?}", found.len());
    for s in &summaries {
        println!(
            "{:<12} {} .. {}  {:>3} days {:>5} photos {:>6.0} km  top {:>5}  {}",
            format!("{:?}", s.kind),
            &s.start[..10],
            &s.end[..10],
            s.days,
            s.photo_count,
            s.km,
            s.highest_m.map(|h| format!("{h:.0}")).unwrap_or_default(),
            s.title
        );
    }
    if let Ok(id) = std::env::var("SMRITI_JOURNEY") {
        let j = found
            .iter()
            .find(|j| j.id == id || j.start.to_string().starts_with(&id))
            .unwrap();
        let started = std::time::Instant::now();
        let r = journeys::route::route(&conn, j);
        println!("\n{} — route in {:?}", r.title, started.elapsed());
        for s in &r.stops {
            println!(
                "  {:?} {:?} {} photos, top {:?}, {:?}",
                s.role,
                s.name,
                s.photo_count,
                s.highest_m.map(|h| h as i64),
                s.arrive
            );
        }
        for c in &r.chapters {
            println!(
                "  Day {} {} {:?} ({} photos)",
                c.day, c.date, c.label, c.photo_count
            );
        }
        let modes: Vec<String> = r
            .segments
            .iter()
            .map(|s| format!("{:?}:{}", s.mode, s.points.len()))
            .collect();
        println!("  segments {}", modes.join(" "));
        println!("  stats {:?}", r.stats);
        println!(
            "  approximate {}",
            r.photos.iter().filter(|p| p.approximate).count()
        );
    }
}
