//! Run with `cargo run -p sinopia-statistics --example replay`.
#[path = "../tests/common/mod.rs"]
mod common;

use sinopia_statistics::{History, Session, Update};

fn main() {
    let mut events = common::trace();
    let open = events.next().unwrap();
    let mut history = History::new(open.book);
    let mut session = Session::start(history.next_id().unwrap(), open, common::IDLE_MS).unwrap();
    println!("{}  Open", open.book);
    for event in events {
        let update = session.apply(event);
        let record = session.record();
        println!(
            "{:>5}s  {:?}  {}ms active  {} turns  {update:?}",
            event.elapsed_ms / 1000,
            event.cause,
            record.active_ms(),
            record.turns()
        );
        if update == Update::Flush {
            history.insert(record);
        }
    }
    println!("{:?}", history.totals(None));
}
