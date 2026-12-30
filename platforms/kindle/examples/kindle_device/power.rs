//! Only the framework-free host owns the screen while powerd suspends.
use super::touch::Message;
use sinopia_kindle::Event;
use std::{
    io::{self, BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    sync::mpsc::SyncSender,
    thread,
};

pub(super) struct Listener(Child);
impl Drop for Listener {
    fn drop(&mut self) {
        // Closing stdin releases the supervisor even when the host exits
        // by signal and Rust destructors never run.
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

pub(super) fn listen(tx: SyncSender<io::Result<Message>>) -> io::Result<Listener> {
    let mut listener = Listener(
        // Only this parent holds the write end of the lifetime pipe.
        // Forward powerd output directly and close the supervisor's copy
        // so a failed listener is still reported immediately.
        Command::new("sh")
            .arg("-c")
            .arg(
                r#"
                lipc-wait-event "$@" </dev/null &
                pid=$!
                exec 1>&-
                trap 'kill -KILL "$pid" 2>/dev/null; wait "$pid" 2>/dev/null' EXIT
                trap 'exit' HUP INT TERM
                read -r ignored
            "#,
            )
            .arg("sinopia-power")
            .args([
                "-m",
                "com.lab126.powerd",
                "goingToScreenSaver,readyToSuspend,outOfScreenSaver",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let out = listener.0.stdout.take().unwrap();
    thread::Builder::new().spawn(move || {
        let mut reader = BufReader::new(out);
        let mut line = String::new();
        loop {
            line.clear();
            if !matches!(reader.by_ref().take(512).read_line(&mut line), Ok(1..=511)) {
                let _ = tx.send(Err(io::Error::other("powerd listener stopped")));
                break;
            }
            if let Some(event) = parse(&line)
                && tx.send(Ok(Message::Power(event))).is_err()
            {
                break;
            }
        }
    })?;
    Ok(listener)
}

fn parse(line: &str) -> Option<Event> {
    // A scheduled background wake can occur with the screensaver still up.
    line.split_ascii_whitespace().find_map(|word| match word {
        "goingToScreenSaver" | "readyToSuspend" => Some(Event::Sleep),
        "outOfScreenSaver" => Some(Event::Wake),
        _ => None,
    })
}

pub(super) fn sleep() -> io::Result<()> {
    super::fbink::finish(
        Command::new("lipc-set-prop")
            .args(["-i", "com.lab126.powerd", "powerButton", "1"])
            .stdin(Stdio::null())
            .spawn()?,
        "powerd sleep",
    )
}

#[test]
fn only_visible_wake_resumes() {
    assert_eq!(parse("goingToScreenSaver 1\n"), Some(Event::Sleep));
    assert_eq!(parse("readyToSuspend"), Some(Event::Sleep));
    assert_eq!(parse("wakeupFromSuspend"), None);
    assert_eq!(
        parse("com.lab126.powerd outOfScreenSaver 0"),
        Some(Event::Wake)
    );
}
