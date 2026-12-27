use super::{POWER, ROWS, Rect, Settings, THUMB, TRACK_START, TRACK_WIDTH, stepper};
use crate::x4::menu::{
    Rect as Boxed,
    draw::{disk, fill, invert, outline, sheet, sun},
};
use alloc::format;
use sinopia_core::{Frame, controls::bookshelf::Labels};
use std::io;

pub(crate) fn sleeping(frame: &mut Frame) -> io::Result<()> {
    let serif = Labels::new(sinopia_fonts::SERIF).map_err(io::Error::other)?;
    frame.clear();
    disk(frame, 240, 352, 48, 0);
    disk(frame, 261, 336, 43, 255);
    serif.line(frame, 40., "Sleeping", 24..456, 454, true);
    serif.line(frame, 27., "Sinopia", 24..456, 734, true);
    Ok(())
}

impl Settings {
    pub(crate) fn draw_on(
        &self,
        frame: &mut Frame,
        battery: Option<(u8, bool)>,
        book: Option<&Frame>,
    ) -> io::Result<()> {
        sheet(frame, book, 324)?;
        let title = Labels::new(sinopia_fonts::SERIF).map_err(io::Error::other)?;
        let sans = Labels::new(sinopia_fonts::SANS).map_err(io::Error::other)?;
        if book.is_none() {
            // In global settings there is no page underneath the sliders.
            // Supply reading-size type to judge the light against.
            for (i, line) in [
                "The mist lifted over the bay.",
                "A single boat crossed the water,",
                "leaving a narrow trail of silver",
                "in its wake.",
            ]
            .into_iter()
            .enumerate()
            {
                title.line(frame, 32., line, 38..450, 84 + i * 42, false);
            }
            fill(frame, Boxed(0, 324, 480, 3));
        }
        title.line(frame, 38., "Frontlight", 24..240, 370, false);
        if let Some((n, charging)) = battery
            && n <= 100
        {
            if charging {
                sans.line(frame, 22., "Charging", 239..347, 370, true);
            }
            sans.line(frame, 22., &format!("{n}%"), 348..413, 370, true);
            outline(frame, Boxed(417, 360, 34, 20));
            fill(frame, Boxed(451, 366, 4, 8));
            fill(frame, Boxed(421, 364, 26 * usize::from(n) / 100, 12));
        }
        fill(frame, Boxed(24, 406, 432, 2));
        for (i, name) in ["Brightness", "Warmth"].into_iter().enumerate() {
            let Rect(x, top, w, _) = ROWS[i];
            let v = self.levels[i];
            let line = top + 30;
            if i == 0 {
                sun(frame, 49, line)
            } else {
                disk(frame, 49, line + 10, 9, 0);
                outline(frame, Boxed(44, line - 18, 11, 25));
                fill(frame, Boxed(48, line - 6, 3, 18));
                for d in [0, 7, 14] {
                    fill(frame, Boxed(57, line - 17 + d, 6, 2))
                }
            }
            sans.line(frame, 29., name, 84..335, line, false);
            sans.line(frame, 28., &format!("{v}%"), 370..456, line, true);
            let y = top + 98;
            for plus in [false, true] {
                let Rect(l, t, width, h) = stepper(top, plus);
                outline(frame, Boxed(l, t, width, h));
                fill(frame, Boxed(l + 22, y - 1, 28, 3));
                if plus {
                    fill(frame, Boxed(l + 35, y - 14, 3, 28))
                }
            }
            let extent = TRACK_WIDTH * usize::from(v) / 100;
            fill(frame, Boxed(TRACK_START, y - 1, TRACK_WIDTH, 2));
            fill(frame, Boxed(TRACK_START, y - 4, extent, 8));
            disk(frame, TRACK_START + extent, y, THUMB, 0);
            disk(frame, TRACK_START + extent, y, THUMB / 2, 255);
            if self.focus == i {
                if self.adjusting {
                    invert(frame, Boxed(x, top + 4, w, 52))
                } else {
                    fill(frame, Boxed(10, line - 20, 5, 40))
                }
            }
        }
        let power = if self.levels[0] > 0 {
            "Light off"
        } else {
            "Light on"
        };
        for (i, label) in [power, "Done"].iter().enumerate() {
            let Rect(x, y, w, h) = ROWS[i + POWER];
            let rect = Boxed(x, y, w, h);
            outline(frame, rect);
            sans.line(frame, 28., label, x..x + w, y + h / 2, true);
            if i == 1 {
                invert(frame, rect)
            }
            if self.focus == i + POWER {
                outline(frame, Boxed(x - 5, y - 5, w + 10, h + 10))
            }
        }
        Ok(())
    }
}
