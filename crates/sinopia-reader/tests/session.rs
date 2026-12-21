use sinopia_core::{
    FrameError, TextReader, TextStyle,
    controls::{Cause, Change, Command, ReaderScreen},
};
use sinopia_reader::{Effects, Limits, Refresh, Session, WorkBudget};

const FONT: &[u8] =
    include_bytes!("../../../platforms/desktop/assets/fonts/LiberationSerif-Regular.ttf");

#[test]
fn obscured_windows_and_modals_share_one_visibility_interval() {
    let mut session = Session::default();
    assert!(session.visible());
    assert_eq!(
        session.changed(Change::Opened).events,
        [Some(Cause::Hidden), None]
    );
    assert_eq!(session.set_occluded(true), None);
    assert_eq!(session.changed(Change::Closed).events, [None, None]);
    assert!(!session.visible());
    assert_eq!(session.set_occluded(false), Some(Cause::Shown));
    assert_eq!(session.set_occluded(false), None);
    assert_eq!(session.changed(Change::Exit), Effects::default());
    let jump = session.jumped();
    assert!(jump.save_position);
    assert_eq!(jump.events, [Some(Cause::Jump), None]);
}

#[test]
fn two_panel_orientations_share_the_same_actions_and_storage_rules() {
    let limits = Limits::embedded();
    assert!(matches!(
        limits.frame(481, 800),
        Err(FrameError::OverBudget { .. })
    ));
    for (width, height) in [(480, 800), (800, 480)] {
        let frame = limits.frame(width, height).unwrap();
        let mut reader = TextReader::new(
            "A page of text. ".repeat(1000),
            FONT,
            &frame,
            TextStyle::new(24),
        )
        .unwrap();
        let mut batch = WorkBudget::new(limits.pages_per_step);
        let before = reader.indexed_pages();
        assert_eq!(batch.index_pages(&mut reader).unwrap(), None);
        assert_eq!(reader.indexed_pages(), before + 1);
        let mut cancelled = WorkBudget::new(10);
        cancelled.cancel();
        assert_eq!(cancelled.index_pages(&mut reader).unwrap(), None);
        assert_eq!(reader.indexed_pages(), before + 1);

        let mut screen = ReaderScreen::new(reader, FONT, 24);
        let mut session = Session::default();
        let mut step =
            |screen: &mut ReaderScreen<'_>, key| session.dispatch(screen, key, &frame).unwrap().1;
        assert_eq!(step(&mut screen, Command::Left), Effects::default());
        let turn = step(&mut screen, Command::Right);
        assert_eq!(turn.events, [Some(Cause::Turn), None]);
        assert!(turn.save_position && !turn.save_settings);
        let position = screen.anchor();
        assert_eq!(step(&mut screen, Command::Menu).refresh, Refresh::Overlay);
        assert_eq!(step(&mut screen, Command::Right).refresh, Refresh::Overlay);
        let apply = step(&mut screen, Command::Select);
        assert_eq!(apply.events, [Some(Cause::Reflow), Some(Cause::Shown)]);
        assert!(apply.save_settings && !apply.save_position);
        assert_eq!(apply.refresh, Refresh::Layout);
        assert_eq!(screen.anchor(), position);
    }
}
