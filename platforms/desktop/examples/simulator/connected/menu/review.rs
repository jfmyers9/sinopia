//! Drive the actual saved-book chooser, BookOrbit review and confirmation
//! against the bundled book on a disposable card. Only the peer and the
//! verification attestation are simulated.
use super::*;
use crate::connected::{
    config::{Config, Login},
    review,
};
use sinopia_core::touch::Gesture::Tap;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Duration,
};

struct Panel {
    shown: usize,
    reject: Option<usize>,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        self.shown += 1;
        if self.reject == Some(self.shown) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

fn serve(listener: TcpListener, done: mpsc::Receiver<()>) -> usize {
    let mut gets = 0;
    loop {
        let mut socket = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if done.recv_timeout(Duration::from_millis(2))
                    == Err(mpsc::RecvTimeoutError::Disconnected)
                {
                    return gets;
                }
                continue;
            }
            Err(_) => panic!("loopback accept failed"),
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut lines = BufReader::new(&socket).lines();
        let request = lines.next().unwrap().unwrap();
        for line in lines {
            if line.unwrap().is_empty() {
                break;
            }
        }
        let body = if gets == 0 {
            assert!(request.starts_with("GET /api/v1/koreader/users/auth "));
            r#"{"authorized":"OK"}"#
        } else {
            assert!(request.starts_with(
                "GET /api/v1/koreader/syncs/progress/cb7cb42d05988b4a87504f2163a6af36 "
            ));
            r#"{"document":"cb7cb42d05988b4a87504f2163a6af36","progress":"/fixture/sea","percentage":0.03,"timestamp":100}"#
        };
        gets += 1;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
}

fn exercise(keys: &[u16], reject: Option<usize>, expected_gets: usize, expected_save: &str) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("card");
    crate::card::prepare(&root, None).unwrap();
    let save = root.join("Sinopia/9ad7e5a436520384.position");
    fs::write(&save, "2:1:439").unwrap();
    let map = temp.path().join("fixture.tsv");
    fs::write(&map, concat!(
        "sinopia-kosync\t1\tclient-verified\t9ad7e5a436520384\tcb7cb42d05988b4a87504f2163a6af36\n",
        "chapter\tbyte\txpointer\texcerpt\n",
        "0\t54\t/fixture/sea\tsea went missing\n",
        "1\t439\t/fixture/key\tneed the other key\n",
    )).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut config = Config::new(format!("http://{}", listener.local_addr().unwrap()), false);
    config.sync = Login::Session("fixture".into(), "disposable".into());
    config.map = Some(map);
    let mut display = Panel { shown: 0, reject };
    let mut input = keys.iter().map(|&y| Key::Touch(Tap(240, y)));
    let mut menu = Menu::new(Device::X4Pro, &mut display, &mut input).unwrap();
    let (result, gets) = thread::scope(|scope| {
        let (stop, done) = mpsc::channel();
        let worker = scope.spawn(move || serve(listener, done));
        let result = review(&mut menu, &root, Device::X4Pro, &mut config);
        drop(stop);
        (result, worker.join().unwrap())
    });
    if reject.is_some() {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    } else {
        assert_eq!(
            result.unwrap().unwrap(),
            root.join("Books/The Tide Clock.epub")
        );
    }
    assert_eq!(gets, expected_gets);
    assert_eq!(fs::read_to_string(save).unwrap(), expected_save);
}

#[test]
fn restoring_and_undoing_each_need_a_separate_tap_on_the_presented_confirmation() {
    // Fixed 480 × 800 coordinates, independent of panel layout code.
    let (book, use_remote, confirm, undo, back) = (85, 265, 175, 205, 780);
    exercise(&[book, use_remote], None, 2, "2:1:439");
    exercise(&[book, use_remote, use_remote, back], None, 2, "2:1:439");
    exercise(&[book, use_remote, confirm, undo, back], None, 3, "2:0:54");
    exercise(
        &[book, use_remote, confirm, undo, confirm],
        None,
        3,
        "2:1:439",
    );
}

#[test]
fn failed_confirmation_or_status_display_aborts_before_the_second_progress_get() {
    // 1 checking books, 2 book picker, 3 comparing, 4 review, 5 confirm,
    // 6 checking progress. No queued tap can stand in for presentation.
    for frame in [4, 5, 6] {
        exercise(&[85, 265, 175], Some(frame), 2, "2:1:439");
    }
}
