use super::*;
use crate::{
    Key::{Back, Connect, Down, Menu as Tools, Right, Select, Touch, Up},
    card,
    connected::{read_until_connect, visit},
};
use sinopia_core::{Frame, touch::Gesture::Tap};
use std::{cell::Cell, fs, rc::Rc};

const DEVICES: [Device; 4] = [Device::X4Pro, Device::Waveshare, Device::Pw5, Device::Pw6];

#[derive(Default)]
struct Panel {
    shown: usize,
    reject: Option<usize>,
}

impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, _: &Frame) -> io::Result<()> {
        self.shown += 1;
        if self.reject == Some(self.shown) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }
}

#[test]
fn only_explicit_launch_settings_can_read_sync_environment() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let id = crate::connected::sync::card_id(state);
    let no_shell = |_: &str| panic!("unexpected environment access");
    let signed_in = Login::Session("account".into(), "local".into());
    assert_eq!(credentials(&Login::SignedOut, state, no_shell), None);
    assert_eq!(
        credentials(&signed_in, state, no_shell),
        Some(("account".into(), "local".into(), id.clone()))
    );
    let launch = |device: Option<String>| {
        credentials(&Login::FromLaunch, state, |name| match name {
            "SINOPIA_SYNC_USER" => Some("user".into()),
            "SINOPIA_SYNC_PASSWORD" => Some("fixture".into()),
            "SINOPIA_SYNC_DEVICE_ID" => device.clone(),
            _ => panic!("wrong service"),
        })
    };
    assert_eq!(
        launch(Some("test-host".into())),
        Some(("user".into(), "fixture".into(), "test-host".into()))
    );
    assert_eq!(launch(None).unwrap().2, id);
}

#[test]
fn tap_read_with_sync_then_a_fresh_book_without_ambient_sign_in() {
    let root = tempfile::tempdir().unwrap();
    card::prepare(root.path(), None).unwrap();
    let mut config = Config::new("https://example.org".into(), true);
    config.opds = Login::Session("only".into(), "catalog".into());
    let mut service = Some(config);
    let mut display = Panel::default();
    // Fourth BookOrbit action, first EPUB, cancel the KOReader username,
    // then leave BookOrbit. No credential or server access.
    let mut keys = [Touch(Tap(240, 335)), Touch(Tap(240, 155)), Back, Back].into_iter();
    let mut menu = Menu::new(Device::X4Pro, &mut display, &mut keys).unwrap();
    assert!(
        visit(&mut menu, root.path(), Device::X4Pro, &mut service)
            .unwrap()
            .is_none()
    );
    assert_eq!(keys.len(), 0);
    assert_eq!(display.shown, 5);
    assert_eq!(root.path().join("Sinopia").read_dir().unwrap().count(), 0);
}

fn pending(root: &Path, device: Device, closed: Rc<Cell<bool>>) -> Reading {
    let path = books::available(root).unwrap().pop().unwrap().1;
    let save = root.join("Sinopia/9ad7e5a436520384.position");
    Reading {
        path,
        close: Some(Box::new(move |cancel| {
            assert!(cancel.check().is_ok());
            assert!(!closed.replace(true));
            let expected = if device == Device::Waveshare {
                "2:0:519"
            } else {
                "2:1:0"
            };
            assert_eq!(fs::read_to_string(save).unwrap(), expected, "{device:?}");
            Err("Remote progress changed.".into())
        })),
    }
}

#[test]
fn shelf_ends_sync_after_save_before_further_input_even_when_a_conflict_is_reported() {
    for device in DEVICES {
        let (w, h) = device.dimensions();
        for leave in [Back, Touch(Tap(w / 2, h - 10))] {
            let root = tempfile::tempdir().unwrap();
            card::prepare(root.path(), None).unwrap();
            let closed = Rc::new(Cell::new(false));
            let book = pending(root.path(), device, closed.clone());
            let mut panel = Panel::default();
            let tools = if device.is_kindle() { Up } else { Tools };
            let mut keys = [Touch(Tap(w / 2, h / 2)), Back, tools, Back, Right, leave]
                .into_iter()
                .inspect(|_| assert!(!closed.get()))
                // Acknowledge the conflict, open the book offline and turn
                // again. No new opt-in, even when reopening the same book.
                .chain(
                    [Select, Select, Right, Back]
                        .into_iter()
                        .inspect(|_| assert!(closed.get())),
                );
            assert!(
                !read_until_connect(device, root.path(), &mut panel, &mut keys, Some(book))
                    .unwrap()
            );
            assert!(closed.get());
            assert_eq!(keys.next(), None);
            let expected = match device {
                Device::X4Pro => "2:1:628",
                Device::Waveshare => "2:1:0",
                _ => "2:2:0",
            };
            assert_eq!(
                fs::read_to_string(root.path().join("Sinopia/9ad7e5a436520384.position")).unwrap(),
                expected
            );
        }
    }
}

#[test]
fn connect_and_clean_eof_close_after_save_but_rejected_turn_never_sends() {
    for device in DEVICES {
        for end in [None, Some(Connect)] {
            let root = tempfile::tempdir().unwrap();
            card::prepare(root.path(), None).unwrap();
            let mut panel = Panel::default();
            let closed = Rc::new(Cell::new(false));
            let book = pending(root.path(), device, closed.clone());
            let mut keys = [Right].into_iter().chain(end).chain(end.map(|_| Select));
            let connect =
                read_until_connect(device, root.path(), &mut panel, &mut keys, Some(book)).unwrap();
            assert_eq!(connect, end.is_some());
            assert_eq!(keys.next(), None);
            assert!(closed.get());
            assert_eq!(panel.shown, if connect { 3 } else { 2 });
        }
        let root = tempfile::tempdir().unwrap();
        card::prepare(root.path(), None).unwrap();
        let mut panel = Panel {
            reject: Some(2),
            ..Panel::default()
        };
        let closed = Rc::new(Cell::new(false));
        let book = pending(root.path(), device, closed.clone());
        let mut keys = [Right, Down].into_iter();
        let err =
            read_until_connect(device, root.path(), &mut panel, &mut keys, Some(book)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!closed.get());
        assert_eq!(keys.next(), Some(Down));
        assert!(
            !root
                .path()
                .join("Sinopia/9ad7e5a436520384.position")
                .exists()
        );
    }
}
