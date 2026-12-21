//! Top-level library and reader navigation. Hosts resolve modal input first,
//! describe the currently presented surface, and perform the returned work.
//! A failed open or presentation must never advance the reported surface.
//! The router retains no paths, book identities, handles or pending frames.

/// What the host can do when leaving the shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Return {
    /// A reading session is still available underneath the shelf.
    Resume,
    /// A root shelf in a closable window.
    Exit,
    /// A persistent root shelf with no open book.
    Stay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Library(Return),
    Reading { library: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Unavailable,
    /// The actual retained session, not just a matching title or recent book.
    Retained,
    Book,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Open(Selection),
    Library,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Route {
    Stay,
    Open,
    Resume,
    Library,
    Exit,
}

/// Resolve one user intent in constant space. Open requests local loading only.
/// Stay allows local feedback without changing books or advancing progress.
pub const fn navigate(surface: Surface, intent: Intent) -> Route {
    use Surface::{Library, Reading};
    match (surface, intent) {
        (Library(_), Intent::Open(Selection::Book)) => Route::Open,
        (Library(Return::Resume), Intent::Open(Selection::Retained) | Intent::Back) => {
            Route::Resume
        }
        (Library(Return::Exit), Intent::Back) | (Reading { library: false }, Intent::Back) => {
            Route::Exit
        }
        (Reading { library: true }, Intent::Back | Intent::Library) => Route::Library,
        _ => Route::Stay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_values_fit_in_five_bytes() {
        // By-value inputs and result only. No persistent router or book data.
        assert!(size_of::<Surface>() + size_of::<Intent>() + size_of::<Route>() <= 5);
    }

    #[test]
    fn navigation_matrix() {
        use Intent::{Back, Open};
        use Route::{Exit, Library, Resume, Stay};
        use Selection::{Book, Retained, Unavailable};
        let intents = [
            Open(Unavailable),
            Open(Retained),
            Open(Book),
            Intent::Library,
            Back,
        ];
        for (surface, expected) in [
            (
                Surface::Library(Return::Exit),
                [Stay, Stay, Route::Open, Stay, Exit],
            ),
            (
                Surface::Library(Return::Stay),
                [Stay, Stay, Route::Open, Stay, Stay],
            ),
            (
                Surface::Library(Return::Resume),
                [Stay, Resume, Route::Open, Stay, Resume],
            ),
            (
                Surface::Reading { library: true },
                [Stay, Stay, Stay, Library, Library],
            ),
            (
                Surface::Reading { library: false },
                [Stay, Stay, Stay, Stay, Exit],
            ),
        ] {
            assert_eq!(intents.map(|intent| navigate(surface, intent)), expected);
        }
    }
}
