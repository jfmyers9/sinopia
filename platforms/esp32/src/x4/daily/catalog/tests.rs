use super::super::{Check, Outcome, Reviewer};
use super::*;
use sinopia_core::ReadingPosition;
use std::{fs, path::Path};

#[derive(Default)]
struct Station {
    pending: Option<Box<connect::Form>>,
    starts: usize,
    cancels: usize,
}

impl Host for Station {
    fn has_catalog(&self) -> bool {
        true
    }
    fn reviewer(&mut self) -> Option<&mut dyn Reviewer> {
        Some(self)
    }
    fn light(&mut self, _: u8, _: u8) -> io::Result<()> {
        Ok(())
    }
    fn battery(&mut self) -> Option<(u8, bool)> {
        None
    }
}

impl Reviewer for Station {
    fn begin(
        &mut self,
        _: Check,
        _: Box<connect::Form>,
        _: &Path,
        _: ReadingPosition,
    ) -> core::result::Result<(), Outcome> {
        panic!("unexpected sync")
    }
    fn poll(&mut self) -> Option<Outcome> {
        panic!("unexpected sync")
    }
    fn start_catalog(
        &mut self,
        form: Box<connect::Form>,
        path: String,
        epub: bool,
        _: &Path,
    ) -> core::result::Result<(), Outcome> {
        assert_eq!(path, ROOT);
        assert!(form.catalog && !epub && self.pending.is_none());
        self.starts += 1;
        self.pending = Some(form);
        Ok(())
    }
    fn poll_catalog(&mut self) -> Option<Reply> {
        Some(Reply::Feed(self.pending.take().unwrap(), Vec::new()))
    }
    fn cancel(&mut self) {
        self.cancels += 1;
        self.pending = None;
    }
}

#[derive(Default)]
struct Panel {
    reject: bool,
    image: u32,
}
impl Display for Panel {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if core::mem::take(&mut self.reject) {
            return Err(io::Error::other("panel rejected refresh"));
        }
        self.image = crc32fast::hash(frame.pixels());
        Ok(())
    }
}

#[test]
fn failed_catalog_refresh_retires_controls_and_keeps_empty_home_reachable() {
    let root =
        std::env::temp_dir().join(std::format!("sinopia-opds-repaint-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut host = Station::default();
    let mut panel = Panel::default();
    let mut reader = Reader::open(&root, &mut host).unwrap();
    reader.start(&mut panel).unwrap();
    let home = panel.image;
    let choose = Event::Button(Button::Middle);
    for (index, reject) in [true, false].into_iter().enumerate() {
        reader.open_setup(&mut panel, &mut host, true).unwrap();
        reader.browse(&mut panel, &mut host, choose).unwrap();
        assert!(reader.loading());
        panel.reject = reject;
        let result = reader.step(&mut panel, Input::Reader(Event::Poll), &mut host);
        assert_eq!(result.is_err(), reject);
        assert!(!reader.loading() && host.pending.is_none());
        assert_eq!(host.cancels, 1);
        // After failure, an old Select can only return Home. A second
        // attempt can then show and dismiss the new feed normally.
        reader
            .step(&mut panel, Input::Reader(choose), &mut host)
            .unwrap();
        assert_eq!(panel.image, home);
        assert_eq!(host.starts, index + 1);
    }
    drop(reader);
    fs::remove_dir(root).unwrap();
}
