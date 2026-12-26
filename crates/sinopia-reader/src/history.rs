//! A short trail of explicit jumps for one book. Page turns and layout changes
//! never modify it. Use the original anchor, even after a reflow.
use sinopia_core::{Input, ReadingPosition};

const LIMIT: usize = 32;

/// Back entries grow from the left, forward entries from the right. A trip
/// between the two sides replaces one destination with the departure point.
pub struct History {
    positions: [ReadingPosition; LIMIT],
    back: usize,
    forward: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            positions: [ReadingPosition {
                chapter: None,
                byte_offset: 0,
            }; LIMIT],
            back: 0,
            forward: LIMIT,
        }
    }
}

impl History {
    /// Record a successful new jump. Discard the abandoned forward branch.
    pub fn record(&mut self, from: ReadingPosition, to: ReadingPosition) {
        if from == to {
            return;
        }
        self.forward = LIMIT;
        if self.target(Input::Previous) == Some(from) {
            return;
        }
        if self.back == LIMIT {
            self.positions.copy_within(1.., 0);
            self.back -= 1;
        }
        self.positions[self.back] = from;
        self.back += 1;
    }

    pub fn target(&self, direction: Input) -> Option<ReadingPosition> {
        match direction {
            Input::Previous => self.positions[..self.back].last(),
            Input::Next => self.positions.get(self.forward),
        }
        .copied()
    }

    /// Failed or rejected restores must leave both directions unchanged.
    pub fn navigate<E>(
        &mut self,
        direction: Input,
        from: ReadingPosition,
        restore: impl FnOnce(ReadingPosition) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let Some(to) = self.target(direction) else {
            return Ok(false);
        };
        if !restore(to)? {
            return Ok(false);
        }
        match direction {
            Input::Previous => {
                self.back -= 1;
                self.forward -= 1;
                self.positions[self.forward] = from;
            }
            Input::Next => {
                self.forward += 1;
                self.positions[self.back] = from;
                self.back += 1;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Input::*;

    fn at(n: u64) -> ReadingPosition {
        ReadingPosition {
            chapter: Some(1),
            byte_offset: n,
        }
    }

    #[test]
    fn history_is_bounded_and_branching_discards_forward_only_after_success() {
        let mut h = History::default();
        for n in 0..40 {
            h.record(at(n), at(n + 1));
        }
        assert_eq!(h.navigate(Previous, at(40), |_| Err("bad")), Err("bad"));
        assert_eq!(
            h.navigate(Previous, at(40), |_| Ok::<_, ()>(false)),
            Ok(false)
        );
        for n in (8..40).rev() {
            assert_eq!(h.target(Previous), Some(at(n)));
            assert!(
                h.navigate(Previous, at(n + 1), |_| Ok::<_, ()>(true))
                    .unwrap()
            );
        }
        assert_eq!(h.target(Previous), None);
        assert!(h.navigate(Next, at(8), |_| Ok::<_, ()>(true)).unwrap());
        assert_eq!(h.target(Previous), Some(at(8)));
        h.record(at(9), at(9));
        assert_eq!(h.target(Next), Some(at(10)));
        h.record(at(9), at(23));
        assert_eq!(h.target(Next), None);
        assert_eq!(h.target(Previous), Some(at(9)));
    }
}
