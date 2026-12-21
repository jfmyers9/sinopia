//! A single terminal review. The caller rechecks the snapshots before applying a choice.
use sinopia_core::ReadingPosition;
use sinopia_kosync::{Evidence, Local, Passage, Preview, Sender};
use sinopia_reader::sync::manual::{Choice, Review, Status};
use std::io::{self, BufRead, Read, Write};

// Quote untrusted fields on one line, escaping control and formatting characters.
// Keep printable Unicode in book excerpts and bound even an unterminated field.
fn quoted(value: &str) -> String {
    let mut chars = value.chars();
    let snippet: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        format!("{snippet:?} …")
    } else {
        format!("{snippet:?}")
    }
}

fn anchor(position: ReadingPosition) -> String {
    match position.chapter {
        Some(chapter) => format!("chapter {chapter}, byte {}", position.byte_offset),
        None => "unknown location".into(),
    }
}

fn event(time: Option<u64>) -> String {
    match time {
        Some(t) if t != 0 => format!("{t} (Unix seconds)"),
        _ => "unknown".into(),
    }
}

fn passage(output: &mut impl Write, passage: Option<&Passage>) -> io::Result<()> {
    let Some(pair) = passage else {
        return writeln!(output, "  No unique passage mapping.");
    };
    let evidence = match pair.evidence {
        Evidence::ClientVerified => "client-verified",
        Evidence::EpubDerived => "EPUB location",
        Evidence::Approximate => "approximate, local only",
        Evidence::Synthetic => "synthetic, review only",
    };
    writeln!(output, "  Passage ({evidence})  {}", quoted(&pair.text))
}

/// Read just one command, including at most four command bytes, CRLF and one
/// extra byte to detect overflow. Invalid input ends the review without a write.
fn command(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<Vec<u8>> {
    write!(output, "> ")?;
    output.flush()?;
    let mut line = Vec::with_capacity(7);
    input.take(7).read_until(b'\n', &mut line)?;
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    Ok(line)
}

/// Review the same local snapshot used for the pull. Times are advisory.
pub fn choose<S: Sender>(
    local: &Local,
    preview: &Preview<'_, S>,
    review: &Review,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<Choice> {
    let digest = local.document.digest();
    if preview.remote().is_some_and(|r| r.document != digest)
        || preview
            .outgoing()
            .is_some_and(|p| p.position != local.position)
        || local.position.chapter.is_none()
        || !(0.0..=1.0).contains(&local.whole_book_fraction)
    {
        writeln!(
            output,
            "Local snapshot mismatch. Keep both positions unchanged."
        )?;
        return Ok(Choice::KeepLocal);
    }

    writeln!(output, "Document {digest}  (chapters and bytes start at 0)")?;
    writeln!(
        output,
        "Local  {}  ({:.2}%)",
        anchor(local.position),
        local.whole_book_fraction * 100.0
    )?;
    writeln!(output, "  Reading event  {}", event(Some(local.modified)))?;
    if let Some(pair) = preview.outgoing() {
        writeln!(output, "  XPointer  {}", quoted(&pair.pointer))?;
    }
    passage(output, preview.outgoing())?;

    if let Some(remote) = preview.remote() {
        writeln!(output, "Remote  {:.2}%", remote.percentage * 100.0)?;
        writeln!(output, "  Timestamp  {}", event(remote.timestamp))?;
        if let Some(device) = &remote.device {
            writeln!(output, "  Device  {}", quoted(device))?;
        }
        if let Some(id) = &remote.device_id {
            writeln!(output, "  Device ID  {}", quoted(id))?;
        }
        writeln!(
            output,
            "  XPointer  {}",
            remote
                .progress
                .as_deref()
                .map_or_else(|| "missing".into(), quoted)
        )?;
        if let Some(pair) = preview.incoming() {
            writeln!(output, "  {}", anchor(pair.position))?;
        }
        passage(output, preview.incoming())?;
    }

    let summary = match review.status() {
        Status::Approximate => {
            "Estimated from percentage. Check the excerpt before jumping. Upload disabled."
        }
        Status::Empty => "No remote record.",
        Status::Same => "Both positions match.",
        Status::Unmapped => {
            "Remote position unresolved. A percentage alone cannot identify a passage."
        }
        Status::UnknownOrder => "Conflict. Different passages with unknown event order.",
        Status::EqualTimes => "Conflict. Different passages with equal timestamps.",
        Status::RemoteOlder => "Remote event is older. Using it replaces a newer local position.",
        Status::RemoteNewer => "Remote event is newer. Sending local progress could overwrite it.",
    };
    writeln!(output, "{summary}")?;

    if review.missing_settings() {
        writeln!(
            output,
            "Cannot send progress. Missing SINOPIA_SYNC_DEVICE_ID or, for BookOrbit, SINOPIA_SYNC_MODIFIED."
        )?;
    }
    let choices = review.choices();
    if choices.len() == 1 {
        writeln!(output, "Keep both positions unchanged.")?;
        return Ok(Choice::KeepLocal);
    }
    for choice in choices {
        let line = match choice {
            Choice::KeepLocal => "  keep  Leave both positions unchanged (default)",
            Choice::UseRemote => "  use   Replace the local save with the remote position",
            Choice::JumpNear => "  near  Jump to the approximate passage locally",
            Choice::PushLocal => "  push  Send the local position to the server",
            // The terminal cannot create a new BookOrbit event.
            Choice::SetNow => return Ok(Choice::KeepLocal),
        };
        writeln!(output, "{line}")?;
    }
    let selected = match command(input, output)?.as_slice() {
        b"near" => Choice::JumpNear,
        b"use" => Choice::UseRemote,
        b"push" => Choice::PushLocal,
        _ => Choice::KeepLocal,
    };
    Ok(if choices.contains(&selected) {
        selected
    } else {
        Choice::KeepLocal
    })
}

/// Called only after a successful local restore. Undo never changes the server.
pub fn undo(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<bool> {
    writeln!(
        output,
        "Type undo to restore the previous local position, or press Enter to keep this one."
    )?;
    Ok(command(input, output)? == b"undo")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sinopia_kosync::{Client, Document, Passages, Request, Response, Service, TransportError};
    use std::io::Cursor;

    struct OneGet(Option<Vec<u8>>);

    impl Sender for OneGet {
        fn send(&mut self, request: Request) -> Result<Response, TransportError> {
            assert_eq!(request.method, "GET");
            Ok(Response {
                status: 200,
                headers: vec![],
                body: self.0.take().expect("only the initial pull may do I/O"),
            })
        }
    }

    const REMOTE: &str =
        r#""progress":"remote","timestamp":120,"device":"Reader","device_id":"r1""#;

    fn snapshots() -> (Local, Passages) {
        let document = Document::fingerprint(Cursor::new(b"sample epub")).unwrap();
        let pair = |chapter, byte_offset, name: &str| Passage {
            position: ReadingPosition {
                chapter: Some(chapter),
                byte_offset,
            },
            pointer: name.into(),
            text: format!("{name} passage"),
            evidence: Evidence::ClientVerified,
        };
        let entries = vec![pair(0, 123, "local"), pair(3, 456, "remote")];
        let local = Local {
            document: document.clone(),
            position: entries[0].position,
            whole_book_fraction: 0.25,
            modified: 100,
        };
        (local, Passages { document, entries })
    }

    fn client(service: Service, local: &Local, fields: &str) -> Client<OneGet> {
        let body = if fields.is_empty() {
            "{}".to_owned()
        } else {
            format!(
                r#"{{"document":"{}","percentage":0.75,{fields}}}"#,
                local.document.digest()
            )
        };
        Client::loopback(
            OneGet(Some(body.into_bytes())),
            1,
            service,
            "fixture",
            "fixture",
            "test",
            "test",
        )
        .unwrap()
    }

    fn prompt(
        local: &Local,
        preview: &Preview<'_, impl Sender>,
        ready: bool,
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> io::Result<Choice> {
        use sinopia_reader::sync::manual::Upload;
        let upload = if ready {
            Upload::KoSync
        } else {
            Upload::NoDevice
        };
        let review = crate::session::manual(local, preview, upload);
        choose(local, preview, &review, input, output)
    }

    fn review(local: &Local, map: &Passages, fields: &str, mut input: &[u8]) -> (Choice, String) {
        let mut client = client(Service::KoSync, local, fields);
        let preview = client.pull(local, map).unwrap();
        let mut output = vec![];
        let decision = prompt(local, &preview, true, &mut input, &mut output).unwrap();
        (decision, String::from_utf8(output).unwrap())
    }

    #[test]
    fn both_services_show_the_two_snapshots_and_leave_undo_for_a_separate_prompt() {
        let (local, map) = snapshots();
        for service in [Service::KoSync, Service::BookOrbit] {
            let mut client = client(service, &local, REMOTE);
            let preview = client.pull(&local, &map).unwrap();
            let mut input = &b"use\r\nundo\r\n"[..];
            let mut output = vec![];
            assert_eq!(
                prompt(&local, &preview, true, &mut input, &mut output).unwrap(),
                Choice::UseRemote
            );
            let screen = String::from_utf8(output).unwrap();
            for field in [
                local.document.digest(),
                "chapter 0, byte 123",
                "25.00%",
                "100 (Unix seconds)",
                "chapter 3, byte 456",
                "75.00%",
                "120 (Unix seconds)",
                "Reader",
                "r1",
                "local passage",
                "remote passage",
                "client-verified",
                "Remote event is newer",
                "  keep ",
                "  use ",
                "  push ",
            ] {
                assert!(screen.contains(field), "missing {field} in {screen}");
            }
            assert!(undo(&mut input, &mut vec![]).unwrap());
            assert!(input.is_empty());
            assert_eq!(
                prompt(&local, &preview, true, &mut &b"push\n"[..], &mut vec![]).unwrap(),
                Choice::PushLocal
            );
        }
    }

    #[test]
    fn missing_upload_settings_block_push_without_blocking_a_verified_restore() {
        let (local, map) = snapshots();
        for fields in ["", REMOTE] {
            let mut client = client(Service::BookOrbit, &local, fields);
            let preview = client.pull(&local, &map).unwrap();
            let mut output = vec![];
            assert_eq!(
                prompt(&local, &preview, false, &mut &b"push\n"[..], &mut output).unwrap(),
                Choice::KeepLocal
            );
            let screen = String::from_utf8(output).unwrap();
            assert!(!screen.contains("  push "));
            assert!(screen.contains("SINOPIA_SYNC_DEVICE_ID"));
            assert!(screen.contains("BookOrbit") && screen.contains("SINOPIA_SYNC_MODIFIED"));
            if preview.remote().is_some() {
                assert!(screen.contains("  use "));
                assert_eq!(
                    prompt(&local, &preview, false, &mut &b"use\n"[..], &mut vec![]).unwrap(),
                    Choice::UseRemote
                );
            }
        }
    }

    #[test]
    fn empty_slot_allows_only_verified_push_and_keep() {
        let (local, mut map) = snapshots();
        let (choice, screen) = review(&local, &map, "", b"push\n");
        assert_eq!(choice, Choice::PushLocal);
        assert!(screen.contains("No remote record"));
        assert!(!screen.contains("  use "));
        assert_eq!(review(&local, &map, "", b"use\n").0, Choice::KeepLocal);
        map.entries[0].evidence = Evidence::Synthetic;
        assert_eq!(review(&local, &map, "", b"push\n").0, Choice::KeepLocal);
        map.entries.clear();
        assert_eq!(review(&local, &map, "", b"push\n").0, Choice::KeepLocal);
    }

    #[test]
    fn verified_remote_can_be_used_even_without_an_outbound_mapping() {
        let (local, mut map) = snapshots();
        for synthetic in [true, false] {
            if synthetic {
                map.entries[0].evidence = Evidence::Synthetic;
            } else {
                map.entries.remove(0);
            }
            let (choice, screen) = review(&local, &map, REMOTE, b"push\n");
            assert_eq!(choice, Choice::KeepLocal);
            assert!(!screen.contains("  push "));
            assert_eq!(review(&local, &map, REMOTE, b"use\n").0, Choice::UseRemote);
        }
    }

    #[test]
    fn matching_synthetic_unknown_percentage_only_and_ambiguous_records_are_read_only() {
        let (local, mut map) = snapshots();
        let read_only = |map: &Passages, fields: &str| {
            for command in [b"use\n".as_slice(), b"push\n"] {
                let (choice, screen) = review(&local, map, fields, command);
                assert_eq!(choice, Choice::KeepLocal);
                assert!(!screen.contains("  use ") && !screen.contains("  push "));
            }
        };
        read_only(&map, r#""progress":"local""#);
        read_only(&map, r#""progress":"unrecognized""#);
        read_only(&map, r#""timestamp":121"#);
        map.entries[1].evidence = Evidence::Synthetic;
        read_only(&map, REMOTE);
        map.entries[1].evidence = Evidence::ClientVerified;
        map.entries.push(Passage {
            position: map.entries[1].position,
            pointer: "other".into(),
            text: "repeated".into(),
            evidence: Evidence::ClientVerified,
        });
        read_only(&map, REMOTE);
    }

    #[test]
    fn event_order_is_advisory_and_unknown_times_are_never_ranked() {
        let (mut local, map) = snapshots();
        for (modified, fields, description) in [
            (0, REMOTE, "unknown event order"),
            (100, r#""progress":"remote""#, "unknown event order"),
            (
                100,
                r#""progress":"remote","timestamp":0"#,
                "unknown event order",
            ),
            (120, REMOTE, "equal timestamps"),
            (121, REMOTE, "Remote event is older"),
        ] {
            local.modified = modified;
            let (choice, screen) = review(&local, &map, fields, b"\n");
            assert_eq!(choice, Choice::KeepLocal);
            assert!(screen.contains(description));
            if description == "unknown event order" {
                assert!(!screen.contains("older") && !screen.contains("newer"));
            }
        }
    }

    #[test]
    fn untrusted_fields_are_quoted_and_truncated_on_character_boundaries() {
        let (local, mut map) = snapshots();
        map.entries[0].text = format!("Café\r\n\u{1b}[2J\u{202e}{}END", "字".repeat(4000));
        map.entries[0].pointer = "where\u{009b}31m".into();
        let fields =
            r#""device":"\u001b]0;title\u0007","device_id":"\u2028","progress":"\r\npush\u2029""#;
        let (_, screen) = review(&local, &map, fields, b"push\n");
        assert!(screen.contains("Café") && screen.contains("字") && screen.contains('…'));
        assert!(!screen.contains("END"));
        assert!(!screen.contains([
            '\r', '\u{1b}', '\u{7}', '\u{009b}', '\u{2028}', '\u{2029}', '\u{202e}'
        ]));
        assert!(!screen.contains("\npush"));
        assert!(screen.len() < 1500);
    }

    #[test]
    fn a_changed_anchor_or_failed_output_does_not_consume_a_command() {
        let (local, map) = snapshots();
        let mut client = client(Service::KoSync, &local, REMOTE);
        let preview = client.pull(&local, &map).unwrap();
        let mut input = &b"use\n"[..];
        let mut changed = local.clone();
        changed.position.byte_offset += 1;
        assert_eq!(
            prompt(&changed, &preview, true, &mut input, &mut vec![]).unwrap(),
            Choice::KeepLocal
        );
        assert!(prompt(&local, &preview, true, &mut input, &mut &mut [][..]).is_err());
        assert_eq!(input, b"use\n");
        let mut input = &b"undo\n"[..];
        assert!(undo(&mut input, &mut &mut [][..]).is_err());
        assert_eq!(input, b"undo\n");
    }

    #[test]
    fn near_and_use_are_not_interchangeable_and_a_cancelled_jump_does_no_io() {
        use sinopia_reader::sync::manual::Upload;
        let (local, mut map) = snapshots();
        assert_eq!(review(&local, &map, REMOTE, b"near\n").0, Choice::KeepLocal);
        map.entries[1].evidence = Evidence::Approximate;
        for service in [Service::KoSync, Service::BookOrbit] {
            let mut client = client(service, &local, REMOTE);
            let preview = client.pull(&local, &map).unwrap();
            for (mut input, expected) in [
                (b"near\n".as_slice(), Choice::JumpNear),
                (b"use\n", Choice::KeepLocal),
                (b"push\n", Choice::KeepLocal),
                (b"", Choice::KeepLocal),
            ] {
                let review = crate::session::manual(&local, &preview, Upload::KoSync);
                let mut screen = vec![];
                let choice = choose(&local, &preview, &review, &mut input, &mut screen).unwrap();
                let screen = String::from_utf8(screen).unwrap();
                assert!(screen.contains("  near ") && screen.contains("Upload disabled"));
                assert!(!screen.contains("  use ") && !screen.contains("  push "));
                assert_eq!(choice, expected);
                assert_eq!(
                    review.confirm(choice, || true, || panic!("cancelled")),
                    Ok(None)
                );
            }
        }
    }

    #[test]
    fn only_exact_commands_work_and_input_is_bounded() {
        let (local, map) = snapshots();
        for mut invalid in [
            b"".as_slice(),
            b"\n",
            b"keep\n",
            b"USE\n",
            b" push\n",
            b"use \n",
            b"push\0",
            b"push!\n",
            b"use\xff\n",
            b"undo \n",
            b"UNDO\n",
            b"undoX",
            b"use\r",
            b"no\npush\n",
        ] {
            assert_eq!(review(&local, &map, REMOTE, invalid).0, Choice::KeepLocal);
            assert!(!undo(&mut invalid, &mut vec![]).unwrap());
        }
        let mut client = client(Service::KoSync, &local, REMOTE);
        let preview = client.pull(&local, &map).unwrap();
        let mut oversized = Cursor::new([b'x'; 4096]);
        oversized.get_mut()[..4].copy_from_slice(b"push");
        assert_eq!(
            prompt(&local, &preview, true, &mut oversized, &mut vec![]).unwrap(),
            Choice::KeepLocal
        );
        assert_eq!(oversized.position(), 7);
        oversized.set_position(0);
        oversized.get_mut()[..4].copy_from_slice(b"undo");
        assert!(!undo(&mut oversized, &mut vec![]).unwrap());
        assert_eq!(oversized.position(), 7);
    }
}
