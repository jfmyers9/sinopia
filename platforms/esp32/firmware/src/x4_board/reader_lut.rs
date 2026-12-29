//! Optional QY bench comparison. FreeInk SDK 564922d1,
//! Uc8179Driver::startBwRefresh, S3 reader branch (non-windowed).
//! Do not combine the one-pass grayscale path with these B/W planes.

// MIT License
//
// Copyright (c) 2026 FreeInk
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use super::{Bus, io};

pub(super) fn load(bus: &mut impl Bus) -> io::Result<()> {
    // Four transition profiles share two timing groups. The last
    // register holds unchanged black pixels without driving them.
    for (command, first, second) in [
        (0x20, 0, 0),
        (0x21, 0x20, 0),
        (0x22, 0xaa, 0xa0),
        (0x23, 0x55, 0x50),
    ] {
        let mut row = [0; 42];
        row[..12].copy_from_slice(&[first, 6, 1, 6, 6, 1, second, 2, 4, 0, 0, 1]);
        bus.command(command, &row)?;
    }
    let mut hold = [0; 42];
    hold[1] = 10;
    hold[5] = 1;
    bus.command(0x24, &hold)
}
