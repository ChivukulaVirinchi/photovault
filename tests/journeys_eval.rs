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
    // SMRITI_JOURNEYS_HOME="lat,lon": a home set in Settings.
    let home = std::env::var("SMRITI_JOURNEYS_HOME").ok().and_then(|v| {
        let (a, b) = v.split_once(',')?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    });
    let found = journeys::find_with_home(&conn, home);
    let took = started.elapsed();
    let summaries = journeys::route::summaries(&conn, &found, &Default::default());
    println!("{} journeys in {took:?}", found.len());
    for s in &summaries {
        if let Some(j) = found.iter().find(|j| j.id == s.id) {
            let r = journeys::route::route(&conn, j, &Default::default());
            let named: Vec<&str> = r.stops.iter().filter_map(|s| s.name.as_deref()).collect();
            println!(
                "      from {:?} via {:?} .. to {:?}",
                named.first(),
                named[named.len().min(1)..named.len().saturating_sub(1)]
                    .iter()
                    .take(4)
                    .collect::<Vec<_>>(),
                named.last()
            );
        }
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
    // SMRITI_JOURNEY=<id, or the start of its date, or "all">: its route.
    let which = std::env::var("SMRITI_JOURNEY").unwrap_or_default();
    let shown = |j: &&journeys::Journey| {
        which == "all"
            || (!which.is_empty() && (j.id == which || j.start.to_string().starts_with(&which)))
    };
    for j in found.iter().filter(shown) {
        let started = std::time::Instant::now();
        let r = journeys::route::route(&conn, j, &Default::default());
        println!("\n{} — route in {:?}", r.title, started.elapsed());
        for s in &r.stops {
            println!(
                "  {:?} {:?} {} photos, {:?}",
                s.role, s.name, s.photo_count, s.arrive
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
        for f in &r.flights {
            let end = |i: Option<usize>| match i {
                Some(i) => {
                    let p = &r.photos[i];
                    let stop = p.stop.and_then(|s| r.stops[s].name.as_deref());
                    format!("{} {:.2},{:.2} {stop:?}", &p.taken[5..16], p.lat, p.lon)
                }
                None => "home".to_string(),
            };
            let on_it = f.to.unwrap_or(r.photos.len()) - f.from.map_or(0, |i| i + 1);
            println!(
                "  flight {} -> {} ({on_it} photos on it)",
                end(f.from),
                end(f.to)
            );
        }
        println!("  stats {:?}", r.stats);
        println!(
            "  approximate {}",
            r.photos.iter().filter(|p| p.approximate).count()
        );
        // SMRITI_JOURNEY_DUMP=file.json (or a folder, for a file a
        // journey): the route as JSON, to look at.
        if let Ok(out) = std::env::var("SMRITI_JOURNEY_DUMP") {
            let out = std::path::PathBuf::from(out);
            let file = match out.is_dir() {
                true => out.join(format!("{}.json", &r.start[..10])),
                false => out,
            };
            std::fs::write(file, serde_json::to_string(&r).unwrap()).unwrap();
        }
    }
}
