use sinopia_core::{
    Frame, TextError, TextReader, View,
    controls::{Command, draw_list},
};
use sinopia_statistics::Totals;

#[derive(Default, PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum Panel {
    #[default]
    Closed,
    Menu(usize),
    Statistics,
    Loading,
    Dictionary,
}

impl Panel {
    pub(super) fn next(self, key: Command) -> Self {
        match (self, key) {
            (Self::Menu(i), Command::Up) => Self::Menu(i.saturating_sub(1)),
            (Self::Menu(i), Command::Down) => Self::Menu((i + 1).min(2)),
            (Self::Menu(0), Command::Select) => Self::Statistics,
            (Self::Menu(1), Command::Select) => Self::Loading,
            (Self::Menu(_) | Self::Statistics, Command::Select) => Self::Closed,
            _ => self,
        }
    }

    pub(super) fn draw(
        self,
        reader: &TextReader<'_>,
        frame: &mut Frame,
        font: &[u8],
        totals: &Totals,
        _saved: bool,
    ) -> Result<(), TextError> {
        reader.render(frame);
        match self {
            Self::Menu(i) => draw_list(
                frame,
                font,
                "Reading tools",
                &["Statistics", "Dictionary", "Back"],
                i,
            ),
            Self::Statistics => draw_list(
                frame,
                font,
                "Statistics",
                &[&format!("Page turns  {}", totals.turns), "Back"],
                1,
            ),
            Self::Loading => draw_list(frame, font, "Dictionary", &["Checking index", "Back"], 1),
            _ => Ok(()),
        }
    }
}
