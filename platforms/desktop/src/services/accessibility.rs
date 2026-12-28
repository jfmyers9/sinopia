//! Mirror the same page and command indices as drawing and taps. Never
//! announce a window title containing draft input or credentials.
use super::{AuthService, Command, Screen, ServicesPanel, SessionConfig, config};
use crate::window::accessibility::{Action, Page, label};
use sinopia_appkit::accessibility::Role;
use winit::keyboard::NamedKey;

impl ServicesPanel {
    pub(crate) fn accessible(&self, config: &SessionConfig) -> Page {
        let mut view = self.build_view(config);
        let context = match self.screen {
            Screen::SyncReview { .. } => "sync-review",
            Screen::SyncConfirmPush { .. } => "sync-confirm",
            Screen::SyncUndo { .. } => "sync-undo",
            Screen::Busy { .. } => "service-busy",
            Screen::Note { .. } => "service-notice",
            _ => "services",
        };
        let mut page = Page::overlay(context, label(&view.title));
        // An OPDS address can include a private path or a signed query.
        // Announce the validated origin for trust decisions, never the feed URL.
        let feed = match &self.screen {
            Screen::OpdsSettings { .. }
            | Screen::AuthConfirm {
                service: AuthService::Opds,
                ..
            } => config.opds_url.as_deref(),
            Screen::OpdsUrlConfirm { url, .. } => Some(url.as_str()),
            _ => None,
        };
        if let Some(feed) = feed {
            view.info[0] = config::opds_url(feed)
                .map(|url| url.origin().ascii_serialization())
                .unwrap_or_else(|| "Invalid catalog address".into());
        }

        // Input screens always render the field last. Replace it with an
        // explicit AX field so a masked value cannot leak via a static row.
        let input = self.text_input_focused();
        if input {
            view.info.pop();
        }
        for line in view.info {
            page.text(label(&line));
        }
        let focus = self.current_focus();
        if input {
            let (title, value, cursor) = match &self.screen {
                Screen::CatalogSearch { field, .. } => (view.title, field.value(), field.cursor()),
                // Even a partially entered address can contain user info.
                _ => (format!("{}, input hidden", view.title), "", 0),
            };
            page.field(
                &title,
                Role::Input {
                    value: value.into(),
                    selection: cursor..cursor,
                },
                (focus == 1).then_some(Action::Command(Command::Up)),
                focus == 0,
            );
        }
        for (offset, action) in view.actions.iter().enumerate() {
            let index = view.page_start + offset;
            if let Screen::SyncPickBook { books, .. } = &self.screen
                && let Some(copy) = super::grouped_copy(books, index)
            {
                let status = if copy.has_save { "Saved" } else { "New" };
                page.choice(format!("{}, {status}", label(&copy.title)), index, focus);
            } else if input && index == 0 && focus == 0 {
                page.command(action, Command::Select);
            } else {
                page.choice(label(action), index, focus);
            }
        }
        if input {
            page.button("Clear input", Action::Key(NamedKey::Clear));
        }
        if view.page_start > 0 {
            page.command("Previous page of choices", Command::Left);
        }
        if self
            .paged_count()
            .is_some_and(|n| view.page_start + view.actions.len() < n)
        {
            page.command("Next page of choices", Command::Right);
        }
        match self.screen {
            Screen::Busy { .. } => page.command("Cancel", Command::Back),
            Screen::Catalog { .. } | Screen::SyncPickBook { .. } => {
                page.command("Go back", Command::Back)
            }
            _ => {}
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{
        Choice, Effect, Frame, HostContext, PAGE_SIZE, PendingTarget, ReviewSummary, SyncCandidate,
        TextField,
    };

    #[test]
    fn conflict_choices_keep_confirmation_and_undo() {
        let mut config = SessionConfig::default();
        let mut panel = ServicesPanel::open_sync(HostContext::default(), &config);
        panel.screen = Screen::SyncReview {
            summary: ReviewSummary {
                book_title: "Tide".into(),
                local_line: "Local 10%".into(),
                remote_line: "Remote 50%".into(),
                status_line: "Conflict".into(),
                local_excerpt: Some("before dawn".into()),
                remote_excerpt: Some("after dawn".into()),
                note: Some("Choose a position".into()),
                choices: vec![Choice::KeepLocal, Choice::UseRemote, Choice::PushLocal],
            },
            focus: 1,
        };
        let page = panel.accessible(&config);
        let (rows, selected) = panel.build_view(&config).visible_rows();
        assert_eq!(page.items, rows);
        assert_eq!(page.selected, selected);
        assert_eq!(page.items[selected], "Use remote");
        assert_eq!(page.actions[selected - 1], Some(Action::Choose(-1)));
        assert_eq!(page.actions[selected + 1], Some(Action::Choose(1)));
        assert!(page.actions[..selected - 1].iter().all(Option::is_none));
        assert_eq!(panel.command(Command::Down, &mut config), Effect::Redraw);
        assert_eq!(panel.command(Command::Select, &mut config), Effect::Redraw);
        let confirm = panel.accessible(&config);
        assert_eq!(confirm.heading, "Confirm upload");
        assert_eq!(confirm.items[confirm.selected], "Cancel");
        assert_eq!(confirm.items[confirm.selected + 1], "Push local");
        assert_eq!(panel.command(Command::Select, &mut config), Effect::Redraw);
        assert_eq!(panel.accessible(&config).context, "sync-review");
        panel.screen = Screen::SyncUndo {
            book_title: "Tide".into(),
            focus: 0,
        };
        let undo = panel.accessible(&config);
        assert_eq!(undo.items[undo.selected + 1], "Undo");
        assert_eq!(undo.actions[undo.selected + 1], Some(Action::Choose(1)));
    }

    #[test]
    fn credentials_and_signed_urls_never_reach_accessibility() {
        let mut config = SessionConfig::default();
        let mut panel = ServicesPanel::open_opds(HostContext::default(), &config);
        panel.command(Command::Select, &mut config);
        panel.paste_text("https://private-user:private-pass@books.example/");
        let draft = panel.accessible(&config);
        assert!(!format!("{draft:?}").contains("private"));
        assert!(
            matches!(&draft.roles[draft.selected], Role::Input { value, .. } if value.is_empty())
        );
        let url = "https://books.example/private-path?token=private-token";
        panel.screen = Screen::OpdsUrlConfirm {
            url: url.into(),
            focus: 0,
        };
        let trust = panel.accessible(&config);
        assert_eq!(trust.items[0], "https://books.example");
        assert!(!format!("{trust:?}").contains("private"));
        config.opds_url = Some(url.into());
        panel.screen = Screen::AuthUser {
            service: AuthService::Opds,
            field: TextField::new("private-user", false, 256),
            focus: 0,
            after: PendingTarget::None,
        };
        assert!(!format!("{:?}", panel.accessible(&config)).contains("private"));
        panel.command(Command::Select, &mut config);
        panel.paste_text("private-pass");
        let password = panel.accessible(&config);
        assert!(password.heading.contains("password"));
        assert!(!format!("{password:?}").contains("private"));
        panel.command(Command::Select, &mut config);
        let confirm = panel.accessible(&config);
        assert_eq!(confirm.items[0], "https://books.example");
        assert!(!format!("{confirm:?}").contains("private"));
        assert!(!panel.pending_work());
    }

    #[test]
    fn picker_mirrors_one_page_with_global_tap_and_relative_press_indices() {
        let mut config = SessionConfig::default();
        let mut panel = ServicesPanel::open_sync(HostContext::default(), &config);
        let books = (0..10000)
            .map(|index| SyncCandidate {
                expected_id: None,
                path: "fixture.epub".into(),
                title: format!("Book {index}"),
                has_save: false,
            })
            .collect();
        panel.screen = Screen::SyncPickBook {
            books,
            focus: PAGE_SIZE + 1,
        };
        let view = panel.build_view(&config);
        assert_eq!(view.actions.len(), PAGE_SIZE);
        let frame = Frame::new(320, 400, 128_000).unwrap();
        assert!((0..400).any(|y| view.map_tap(&frame, 160, y) == Some(PAGE_SIZE + 1)));
        let page = panel.accessible(&config);
        assert_eq!(page.items.len(), PAGE_SIZE + 3);
        assert_eq!(page.items[page.selected], "[New] Book 8");
        assert_eq!(page.actions[0], Some(Action::Choose(-1)));
        assert_eq!(
            page.actions[PAGE_SIZE + 1],
            Some(Action::Command(Command::Right))
        );
        assert_eq!(panel.command(Command::Right, &mut config), Effect::Redraw);
        assert_eq!(panel.accessible(&config).items[0], "[New] Book 14");
    }
}
