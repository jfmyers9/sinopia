//! Settings runs at most one resource operation at a time. Large file checks
//! and copies stay off AppKit's thread. Only the event loop updates the sheet.
use super::{Mac, WindowView};
use crate::{
    launcher::resume,
    resources::{self, Kind, Menu},
    typography::settings_dir,
};
use std::{io, path::Path, thread};

pub(super) struct Snapshot {
    lists: Vec<(Kind, Menu)>,
    message: String,
}

const HELP: &str = "In a book, press A to choose a font or D to look up a word. Press D again to switch dictionaries.";

fn change(root: &Path, kind: Kind, op: &str, value: &str) -> io::Result<String> {
    match op {
        "install" => {
            let name = resources::install(root, kind, Path::new(value))?;
            Ok(format!("Installed {name}. {HELP}"))
        }
        "enable" => {
            resources::enable(root, kind, value)?;
            Ok(format!("Enabled {value}. {HELP}"))
        }
        "replace" | "remove" => {
            // Names cannot contain controls. The picker path is the final
            // field so a newline in a parent directory is preserved.
            let mut fields = value.splitn(3, '\n');
            let name = fields.next().unwrap_or_default();
            let token = fields.next().ok_or(io::ErrorKind::InvalidInput)?;
            let result = match (op, fields.next()) {
                ("replace", Some(source)) => {
                    resources::replace(root, kind, name, token, Path::new(source))?;
                    "Replaced"
                }
                ("remove", None) => {
                    resources::remove(root, kind, name, token)?;
                    "Removed"
                }
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            };
            let hint = match kind {
                Kind::Font => "Quit and reopen Sinopia to refresh loaded fonts.",
                Kind::Dictionary => "The change applies the next time you open lookup.",
            };
            Ok(format!("{result} {name}. {hint}"))
        }
        "disable" => {
            resources::disable(root, kind, value)?;
            let hint = match kind {
                Kind::Font => "Reload Sinopia to release fonts already in use.",
                Kind::Dictionary => "The change applies the next time you open lookup.",
            };
            Ok(format!("Disabled {value}. {hint}"))
        }
        _ => Err(io::Error::other("Unknown resource action.")),
    }
}

fn snapshot(root: &Path, request: Option<(Kind, &str, &str)>) -> io::Result<Snapshot> {
    let message = match request {
        Some((kind, op, value)) => change(root, kind, op, value).unwrap_or_else(|e| e.to_string()),
        None => HELP.into(),
    };
    let mut lists = Vec::new();
    for kind in [Kind::Font, Kind::Dictionary] {
        lists.push((kind, resources::menu(root, kind)?));
    }
    Ok(Snapshot { lists, message })
}

impl Mac {
    pub(in crate::window) fn installing(&self) -> bool {
        self.settings_task.is_some()
    }

    fn settings_ready(&self, message: &str) {
        self.native
            .settings_ready(resume::enabled(settings_dir().as_deref()), message);
    }

    pub(super) fn settings_action(
        &mut self,
        view: &dyn WindowView,
        action: &str,
        value: &str,
    ) -> bool {
        if action == "reopen" {
            let settings = settings_dir();
            let dir = settings.as_deref();
            let enabled = value == "on";
            let saved = resume::set_enabled(dir, enabled).and_then(|()| {
                if enabled {
                    resume::record(dir, view.current_book())?;
                }
                Ok(())
            });
            let message = match saved {
                Ok(()) if enabled => {
                    "Quit with a book open to resume it next time. Opening a file directly takes priority."
                }
                Ok(()) => "Sinopia will start without reopening a book.",
                Err(e) => {
                    self.settings_ready(&format!("Couldn’t save the startup preference. {e}"));
                    return true;
                }
            };
            self.settings_ready(message);
            return true;
        }
        let request = match action.split_once('-') {
            Some(("settings", "open")) => None,
            Some((
                op @ ("enable" | "disable" | "install" | "replace" | "remove"),
                name @ ("font" | "dictionary"),
            )) => {
                let kind = if name == "font" {
                    Kind::Font
                } else {
                    Kind::Dictionary
                };
                Some((kind, op.to_owned(), value.to_owned()))
            }
            _ => return false,
        };
        if self.installing() {
            return true;
        }
        match thread::Builder::new()
            .name("sinopia-settings".into())
            .spawn(move || {
                let result = settings_dir()
                    .ok_or_else(|| io::Error::other("Settings folder unavailable"))
                    .and_then(|dir| {
                        snapshot(
                            &dir,
                            request
                                .as_ref()
                                .map(|(k, op, v)| (*k, op.as_str(), v.as_str())),
                        )
                    });
                result.unwrap_or_else(|e| Snapshot {
                    lists: vec![],
                    message: format!("Couldn’t read installed items. {e}"),
                })
            }) {
            Ok(task) => self.settings_task = Some(task),
            Err(e) => self.settings_ready(&format!("Couldn’t start updating settings. {e}")),
        }
        true
    }

    pub(in crate::window) fn finish_settings(&mut self) {
        if self.settings_task.as_ref().is_some_and(|t| t.is_finished()) {
            match self.settings_task.take().unwrap().join() {
                Ok(snapshot) => {
                    for (kind, menu) in snapshot.lists {
                        self.native.resource_list(
                            kind == Kind::Dictionary,
                            &menu.enabled,
                            &menu.disabled,
                            &menu.tokens,
                        );
                    }
                    self.settings_ready(&snapshot.message);
                }
                Err(_) => self.settings_ready("Couldn’t finish updating settings."),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_refreshes_both_menus_after_a_copy_or_toggle() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let font = dir.join("Sail.ttf");
        std::fs::write(&font, sinopia_fonts::SANS).unwrap();
        let installed =
            snapshot(dir, Some((Kind::Font, "install", font.to_str().unwrap()))).unwrap();
        assert!(installed.message.starts_with("Installed Sail."));
        assert_eq!(installed.lists[0].1.enabled, ["Sail"]);
        assert!(installed.lists[1].1.enabled.is_empty());
        let off = snapshot(dir, Some((Kind::Font, "disable", "Sail"))).unwrap();
        assert!(off.lists[0].1.enabled.is_empty());
        assert_eq!(off.lists[0].1.disabled, ["Sail"]);
        let on = snapshot(dir, Some((Kind::Font, "enable", "Sail"))).unwrap();
        assert_eq!(on.lists[0].1.enabled, installed.lists[0].1.enabled);
        let request = format!("Sail\n{}", on.lists[0].1.tokens[0]);
        let source = dir.join("New\nedition").join("Revised.ttf");
        std::fs::create_dir(source.parent().unwrap()).unwrap();
        std::fs::write(&source, crate::DEFAULT_FONT).unwrap();
        let payload = format!("{request}\n{}", source.display());
        let changed = snapshot(dir, Some((Kind::Font, "replace", &payload))).unwrap();
        assert!(changed.message.starts_with("Replaced Sail."));
        assert_eq!(changed.lists[0].1.enabled, ["Sail"]);
        assert!(source.is_file());
        let stale = snapshot(dir, Some((Kind::Font, "remove", &request))).unwrap();
        assert_eq!(stale.lists[0].1.enabled, ["Sail"]);
        let request = format!("Sail\n{}", changed.lists[0].1.tokens[0]);
        let removed = snapshot(dir, Some((Kind::Font, "remove", &request))).unwrap();
        assert!(removed.message.starts_with("Removed Sail."));
        assert!(removed.lists[0].1.enabled.is_empty());
        assert!(font.is_file());
    }

    #[test]
    fn invalid_install_reports_error_and_refreshes_both_lists() {
        let dir = tempfile::tempdir().unwrap();
        let s = snapshot(dir.path(), Some((Kind::Font, "install", ""))).unwrap();
        assert!(!s.message.starts_with("Installed"));
        assert_eq!(s.lists.len(), 2);
        assert!(
            s.lists
                .iter()
                .all(|(_, menu)| menu.enabled.is_empty() && menu.disabled.is_empty())
        );
    }
}
