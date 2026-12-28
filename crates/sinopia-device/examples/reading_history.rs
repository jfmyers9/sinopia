//! Read a stable copy of the device's Sinopia folder without editing it.
//! Keep lifetime totals separate from the calendar across all books.
use sinopia_core::{EpubLimits, Publication};
use sinopia_device::{activity::calendar, overview::OverviewScan};
use sinopia_storage::ReadSeekReader;
use std::{env, fs::File, io, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(
        args.next()
            .ok_or("Expected a Sinopia folder and optional EPUB paths")?,
    );
    if !root.join("statistics").is_dir() && !root.join("days").is_dir() {
        return Err("No statistics or days folder found".into());
    }
    for path in args.map(PathBuf::from) {
        let source = ReadSeekReader::new(File::open(&path)?);
        let book = Publication::with_limits(source, EpubLimits::embedded())
            .map_err(|_| io::Error::other("Cannot identify EPUB"))?;
        println!("{}  {}", book.book_id(), path.display());
    }

    println!("\nBook              Openings  Turns  Active time (h:mm:ss.mmm)");
    let mut books = OverviewScan::open(&root)?;
    while !books.advance_with(32, |id, totals| {
        println!(
            "{id}  {:8}  {:5}  {}",
            totals.sessions,
            totals.turns,
            duration(totals.active_ms)
        );
        Ok(())
    })? {}
    if books.skipped() != 0 {
        eprintln!("Skipped {} unreadable records", books.skipped());
    }

    println!("\nAll books combined by UTC day. These totals overlap the book totals.");
    println!("Date        Turns  Active time (h:mm:ss.mmm)");
    for (date, day) in calendar::saved_days(&root)? {
        println!("{date}  {:5}  {}", day.turns, duration(day.active_ms));
    }
    Ok(())
}

fn duration(ms: u64) -> String {
    format!(
        "{}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}
