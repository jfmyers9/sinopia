//! The GT911 stays on the reader task. Keep only completed inputs from
//! keyboard refreshes, never reports or a second owner of the I2C bus.
use super::super::{Board, Bus, Input, Panel, Reader, touch};
use sinopia_core::{Display, Frame, PixelFormat};
use sinopia_esp32::x4::daily::Host;
use std::{
    io,
    time::{Duration, Instant},
};

const CAPACITY: usize = 8;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default)]
pub(crate) struct Keyboard {
    queue: [Option<Input>; CAPACITY],
    first: Option<Instant>,
}

impl Keyboard {
    fn push(&mut self, event: Option<Input>) {
        let Some(input) = event else { return };
        if input == Input::Sleep {
            *self = Self::default();
        }
        // On overflow keep the ordered prefix, never overwrite an edit
        // with a later confirmation. Power always takes priority.
        if let Some(slot) = self.queue.iter_mut().find(|s| s.is_none()) {
            self.first.get_or_insert_with(Instant::now);
            *slot = Some(input);
        }
    }

    fn pop(&mut self) -> Option<Input> {
        let next = self.queue[0].take()?;
        self.queue.rotate_left(1);
        if self.queue[0].is_none() {
            self.first = None;
        }
        Some(next)
    }

    pub(crate) fn next(&mut self, fresh: Option<Input>) -> Option<Input> {
        if self
            .first
            .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
        {
            *self = Self::default();
        }
        if fresh == Some(Input::Sleep) {
            *self = Self::default();
            return fresh;
        }
        let Some(next) = self.pop() else { return fresh };
        self.push(fresh);
        Some(next)
    }

    /// Normal navigation and sensitive transitions are never staged. Drop
    /// any trailing touches captured against the old controls at the boundary.
    pub(crate) fn step<B: Bus>(
        &mut self,
        reader: &mut Reader<'_>,
        board: &mut Board,
        panel: &mut Panel<B>,
        action: Input,
        mut sample: impl FnMut(&mut Option<touch::Touch>) -> Option<Input>,
    ) -> Result<Step> {
        let mut step = Step::default();
        let mut timed = Timed {
            panel,
            step: &mut step,
            partial: reader.is_fast_key(action),
            poll: None,
        };
        if !reader.can_buffer_key(action) {
            *self = Self::default();
            timed.step.turn = reader.is_page_turn(action);
            // Boundary presses and rejected presentations are not turns.
            // Compare only in RAM and never send a book position to diagnostics.
            let prior = (timed.step.turn && reader.diagnostics_enabled())
                .then(|| reader.app().session().displayed());
            timed.step.sleep = reader.step(&mut timed, action, board)?;
            step.advanced =
                prior.is_some_and(|p| reader.reading() && p != reader.app().session().displayed());
            return Ok(step);
        }

        // Buffered keys only edit the active draft. Temporarily lend touch to
        // the synchronous display, then restore it even on a panel error.
        let mut device = board.touch.take();
        let mut captured = Self::default();
        let mut poll = || captured.push(sample(&mut device));
        timed.poll = Some(&mut poll);
        let result = self.edit(reader, board, &mut timed, action);
        board.touch = device;
        if let Err(error) = result {
            *self = Self::default();
            return Err(error);
        }
        if self.first.is_none() {
            *self = captured;
        } else {
            while let Some(input) = captured.pop() {
                self.push(Some(input));
            }
        }
        step.edit = true;
        Ok(step)
    }

    fn edit(
        &mut self,
        reader: &mut Reader<'_>,
        board: &mut Board,
        timed: &mut impl Display<Error = io::Error>,
        action: Input,
    ) -> Result<()> {
        // No allocation for a single edit. On a burst, stage only consecutive
        // eligible edits. A no-op at the end must not lose the last redraw.
        let mut stage = self.queue[0]
            .filter(|&next| reader.can_buffer_key(next))
            .and_then(|_| Frame::with_format(480, 800, PixelFormat::Mono1, 48_000).ok())
            .filter(|f| board.check_frame(f.pixels()).is_ok())
            .map(|frame| Stage {
                frame,
                dirty: false,
            });
        if let Some(stage) = &mut stage {
            reader.step(stage, action, board)?;
            while let Some(next) = self.queue[0].filter(|&next| reader.can_buffer_key(next)) {
                self.pop();
                reader.step(stage, next, board)?;
            }
            if stage.dirty {
                timed.present(&stage.frame)?;
            }
        } else {
            reader.step(timed, action, board)?;
        }
        Ok(())
    }
}

struct Stage {
    frame: Frame,
    dirty: bool,
}

impl Display for Stage {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        if (frame.width(), frame.height(), frame.format()) != (480, 800, PixelFormat::Mono1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for (dst, src) in self
            .frame
            .rows_mut()
            .zip(frame.pixels().chunks_exact(frame.stride()))
        {
            dst.copy_from_slice(src);
        }
        self.dirty = true;
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.frame.clear();
    }
}

#[derive(Default)]
pub(crate) struct Step {
    pub presented: Option<(u64, u64)>,
    pub turn: bool,
    partial: bool,
    advanced: bool,
    pub edit: bool,
    pub sleep: bool,
}

impl Step {
    pub(crate) fn turn_sample(&self, elapsed: u64) -> Option<[u32; 4]> {
        let (start, end) = self.presented?;
        let ms = |value: u64| value.min(u32::MAX.into()) as u32;
        self.advanced.then(|| {
            [
                ms(elapsed),
                ms(end.saturating_sub(start)),
                self.partial.into(),
                0,
            ]
        })
    }
}

struct Timed<'a, B> {
    panel: &'a mut Panel<B>,
    step: &'a mut Step,
    partial: bool,
    poll: Option<&'a mut dyn FnMut()>,
}

impl<B: Bus> Display for Timed<'_, B> {
    type Error = io::Error;
    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.present_with_work(frame, &mut || {})
    }
    fn present_with_work(&mut self, frame: &Frame, prepare: &mut dyn FnMut()) -> io::Result<()> {
        let start = self.panel.0.now_ms();
        if let Some(poll) = self.poll.as_mut() {
            self.panel.present_key(frame, self.partial, poll)?;
        } else if self.step.turn {
            self.step.partial = self.panel.partial_turn();
            self.panel.reader_turn(frame, prepare)?;
        } else {
            self.panel.present(frame)?;
        }
        self.step.presented = Some((start, self.panel.0.now_ms()));
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn bounded_prefix_no_reordering_expiry_and_power_priority() {
    use sinopia_core::touch::Gesture;
    use sinopia_esp32::x4::Event;
    let tap = |x| Input::Reader(Event::Touch(Gesture::Tap(x, 326)));
    let mut keyboard = Keyboard::default();
    for i in 0..12 {
        keyboard.push(Some(tap(i)));
    }
    assert_eq!(keyboard.next(Some(tap(12))), Some(tap(0)));
    for i in 1..CAPACITY {
        assert_eq!(keyboard.next(None), Some(tap(i as u16)));
    }
    assert_eq!(keyboard.next(None), Some(tap(12)));
    assert_eq!(keyboard.next(None), None);
    keyboard.push(Some(tap(1)));
    keyboard.first = Some(Instant::now() - Duration::from_secs(4));
    assert_eq!(keyboard.next(Some(tap(2))), Some(tap(2)));
    for i in 0..12 {
        keyboard.push(Some(tap(i)));
    }
    keyboard.push(Some(Input::Sleep));
    assert_eq!(keyboard.next(None), Some(Input::Sleep));
    assert_eq!(keyboard.next(None), None);
    keyboard.push(Some(tap(3)));
    assert_eq!(keyboard.next(Some(Input::Sleep)), Some(Input::Sleep));
    assert_eq!(keyboard.next(None), None);
}
