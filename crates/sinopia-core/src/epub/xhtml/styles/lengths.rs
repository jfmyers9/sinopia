//! CSS values that can be resolved against the reader's text size.
//! Pixels occupy 0..=127. Values 128..=254 represent sixteenths of an em.
//! Normalize zero so an explicit reset always differs from no declaration.

const UNSET: u8 = 255;
const INDENT: usize = 0;
const MARGIN_TOP: usize = 1;
const MARGIN_BOTTOM: usize = 2;
const PADDING_TOP: usize = 3;
const PADDING_BOTTOM: usize = 4;
const COUNT: usize = 5;

#[derive(Clone, Copy)]
pub(super) struct Lengths {
    values: [u8; COUNT],
    important: u8,
}

impl Default for Lengths {
    fn default() -> Self {
        Self {
            values: [UNSET; COUNT],
            important: 0,
        }
    }
}

impl Lengths {
    pub fn bytes(self) -> [u8; 6] {
        let [i, mt, mb, pt, pb] = self.values;
        [i, mt, mb, pt, pb, self.important]
    }

    pub fn is_empty(self) -> bool {
        self.values == [UNSET; COUNT]
    }

    fn set(&mut self, property: usize, value: u8, important: bool) {
        let mask = 1 << property;
        if important || self.important & mask == 0 {
            self.values[property] = value;
            if important {
                self.important |= mask;
            }
        }
    }

    pub fn parse(&mut self, name: &str, value: &str, important: bool) {
        if name.eq_ignore_ascii_case("text-indent") {
            if let Some(v) = length(value) {
                self.set(INDENT, v, important);
            }
            return;
        }
        let (property, side) = name.split_at(name.find('-').unwrap_or(name.len()));
        let margin = property.eq_ignore_ascii_case("margin");
        if !margin && !property.eq_ignore_ascii_case("padding") {
            return;
        }
        let top = if margin { MARGIN_TOP } else { PADDING_TOP };
        let vertical = |s: &str| {
            if margin && s.eq_ignore_ascii_case("auto") {
                Some(0)
            } else {
                length(s)
            }
        };
        let block = side.eq_ignore_ascii_case("-block");
        if side.is_empty() || block {
            // Validate every token before committing either side. A percentage
            // on the horizontal axis needs no conversion to a line width.
            let mut parts = value.split_ascii_whitespace();
            let Some(first) = parts.next().and_then(vertical) else {
                return;
            };
            let mut last = first;
            for (n, part) in parts.enumerate() {
                if n >= 3 || (block && n >= 1) {
                    return;
                }
                if block || n == 1 {
                    let Some(v) = vertical(part) else { return };
                    last = v;
                } else if vertical(part).is_none()
                    && !part.strip_suffix('%').is_some_and(|s| decimal(s).is_some())
                {
                    return;
                }
            }
            self.set(top, first, important);
            self.set(top + 1, last, important);
        } else if let Some(v) = vertical(value) {
            if side.eq_ignore_ascii_case("-top") || side.eq_ignore_ascii_case("-block-start") {
                self.set(top, v, important);
            } else if side.eq_ignore_ascii_case("-bottom")
                || side.eq_ignore_ascii_case("-block-end")
            {
                self.set(top + 1, v, important);
            }
        }
    }

    pub fn cascade(self, specificity: u8, result: &mut Self, ranks: &mut [u8; COUNT]) {
        for (n, rank) in ranks.iter_mut().enumerate() {
            let score = specificity | (((self.important >> n) & 1) << 7);
            if self.values[n] != UNSET && score >= *rank {
                *rank = score;
                result.values[n] = self.values[n];
            }
        }
    }

    pub fn indent(self, inherited: Option<u8>) -> Option<u8> {
        if self.values[INDENT] == UNSET {
            inherited
        } else {
            Some(self.values[INDENT])
        }
    }

    pub fn edges(self) -> (u8, u8) {
        let get = |i: usize| {
            if self.values[i] == UNSET {
                0
            } else {
                self.values[i]
            }
        };
        let edge = |margin, padding| {
            let (a, b) = (get(margin), get(padding));
            match (a >= 128, b >= 128) {
                (false, false) => (a + b).min(127),
                (true, true) => a.saturating_add(b - 128).min(254),
                // The span carries one unit. Prefer font-relative spacing
                // when both contribute and would need different scales.
                _ => a.max(b),
            }
        };
        (
            edge(MARGIN_TOP, PADDING_TOP),
            edge(MARGIN_BOTTOM, PADDING_BOTTOM),
        )
    }
}

// Bounded decimal parser, retaining five fractional digits. Integer
// magnitudes over 128 already saturate every supported unit.
const SCALE: u32 = 100_000;
fn decimal(s: &str) -> Option<u32> {
    let negative = s.starts_with('-');
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (whole, fraction) = match s.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (s, ""),
    };
    if s.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|c| c.is_ascii_digit())
        || (negative && whole.bytes().chain(fraction.bytes()).any(|c| c != b'0'))
    {
        return None;
    }
    let mut number = 0;
    for digit in whole.bytes() {
        number = (number * 10 + u32::from(digit - b'0')).min(128);
    }
    let mut result = number * SCALE;
    let mut scale = SCALE;
    for digit in fraction.bytes().take(5) {
        scale /= 10;
        result += u32::from(digit - b'0') * scale;
    }
    Some(result)
}

fn length(token: &str) -> Option<u8> {
    let n = token
        .bytes()
        .position(|c| c.is_ascii_alphabetic())
        .unwrap_or(token.len());
    let (number, unit) = token.split_at(n);
    let v = decimal(number)?;
    if unit.is_empty() {
        return number
            .bytes()
            .all(|c| matches!(c, b'0' | b'.' | b'+' | b'-'))
            .then_some(0);
    }
    if unit.eq_ignore_ascii_case("em") || unit.eq_ignore_ascii_case("rem") {
        let steps = ((v * 16 + SCALE / 2) / SCALE).min(126) as u8;
        Some(if steps == 0 { 0 } else { 128 + steps })
    } else if unit.eq_ignore_ascii_case("px") {
        Some(((v + SCALE / 2) / SCALE).min(127) as u8)
    } else if unit.eq_ignore_ascii_case("pt") {
        Some(((v * 4 + 3 * SCALE / 2) / (3 * SCALE)).min(127) as u8)
    } else {
        None
    }
}
