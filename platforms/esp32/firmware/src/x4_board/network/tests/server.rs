//! Each confirmation executes on a new worker thread. Require the fresh
//! GET before accepting one PUT, then serve that exact record for read-back.
use super::{demo_get, tide_reply};
use std::cell::RefCell;

#[derive(Default)]
enum Phase {
    #[default]
    New,
    Checked,
    Written(String),
    Done,
}
thread_local! {
    static STATE: RefCell<Phase> = const { RefCell::new(Phase::New) };
}

fn response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

pub(super) fn serve(sent: &[u8], host: &str) -> Vec<u8> {
    if sent.starts_with(b"GET /api/v1/opds") {
        return super::catalog::serve(sent, host);
    }
    progress(sent, host).into_bytes()
}

fn progress(sent: &[u8], host: &str) -> String {
    if demo_get(sent, host) {
        return tide_reply();
    }
    let (headers, body) = std::str::from_utf8(sent)
        .unwrap()
        .split_once("\r\n\r\n")
        .unwrap();
    let user = headers
        .split("\r\nX-Auth-User: ")
        .nth(1)
        .unwrap()
        .split("\r\n")
        .next()
        .unwrap();
    let (prefix, media) = match user {
        "publish" | "uncertain" => ("/api/v1/koreader", "application/json"),
        "send" => ("", "application/vnd.koreader.v1+json"),
        _ => panic!("unexpected fixture account"),
    };
    let doc = "cb7cb42d05988b4a87504f2163a6af36";
    let auth = format!(
        "HTTP/1.1\r\nHost: {host}\r\nAccept: {media}\r\nX-Auth-User: {user}\r\nX-Auth-Key: ca65c9472573cc381b190e5764039326\r\n"
    );
    if headers.starts_with("POST ") {
        assert_eq!(user, "publish");
        assert_eq!(
            headers,
            format!(
                "POST /api/v1/koreader/plugin/page-stats {auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close",
                body.len()
            )
        );
        assert!(body.contains(&format!(r#""hash":"{doc}""#)));
        assert!(body.contains(r#""deviceId":"x4-"#));
        assert!(body.contains(r#""deviceModel":"Sinopia X4 Pro""#));
        assert!(body.contains(r#""totalPages":1000"#));
        assert!(!body.contains("progress"));
        assert!(STATE.with_borrow(|phase| matches!(phase, Phase::Checked)));
        let times = body
            .split(r#""startTime":"#)
            .skip(1)
            .map(|v| v.split(',').next().unwrap().parse::<u32>().unwrap());
        let count = times.clone().count();
        assert!((1..=128).contains(&count));
        let stamp = times.max().unwrap();
        return response(&format!(r#"{{"results":[{{"hash":"{doc}","accepted":{count},"duplicates":0,"watermark":{stamp}}}],"unmatched":[]}}"#)).replacen("200 OK","201 Created",1);
    }
    STATE.with_borrow_mut(|phase| {
        let prior = std::mem::replace(phase, Phase::Done);
        if headers.starts_with("GET ") {
            assert_eq!(headers, format!("GET {prefix}/syncs/progress/{doc} {auth}Connection: close"));
            assert!(body.is_empty());
            match prior {
                Phase::New => {
                    *phase = Phase::Checked;
                    tide_reply()
                }
                Phase::Written(record) if user != "uncertain" => response(&record),
                Phase::Written(_) => tide_reply(), // receipt followed by stale read-back
                _ => panic!("unexpected GET"),
            }
        } else {
            assert!(matches!(prior, Phase::Checked));
            assert_eq!(headers, format!("PUT {prefix}/syncs/progress {auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close", body.len()));
            assert!(body.contains(&format!(r#""document":"{doc}""#)));
            assert!(body.contains(r#""progress":"/body[1]/DocFragment["#));
            assert_eq!(body.contains(r#""timestamp":"#), user != "send");
            // Use a fixed server receipt time for standard KOSync. For
            // BookOrbit the server echoes the explicitly chosen time.
            let (record, timestamp) = if user == "send" {
                (format!(r#"{},"timestamp":1700000000}}"#,body.strip_suffix('}').unwrap()), 1700000000)
            } else {
                let stamp = body.split(r#""timestamp":"#).nth(1).unwrap().split([',','}']).next().unwrap().parse::<u64>().unwrap();
                assert!(stamp > 0);
                (body.to_string(), stamp)
            };
            *phase = Phase::Written(record);
            response(&format!(r#"{{"document":"{doc}","timestamp":{timestamp}}}"#))
        }
    })
}

#[derive(Default)]
pub(super) struct Local {
    sent: Vec<u8>,
    reply: Option<std::io::Cursor<Vec<u8>>>,
}

impl super::http::Stream for Local {
    fn write(&mut self, bytes: &[u8]) -> super::Result<usize> {
        let n = bytes.len().min(11);
        self.sent.extend_from_slice(&bytes[..n]);
        Ok(n)
    }

    fn read(&mut self, bytes: &mut [u8]) -> super::Result<usize> {
        use std::io::Read;
        let reply = self
            .reply
            .get_or_insert_with(|| std::io::Cursor::new(serve(&self.sent, "reader.example")));
        let n = bytes.len().min(7);
        reply
            .read(&mut bytes[..n])
            .map_err(|_| super::Error::Offline)
    }
}
