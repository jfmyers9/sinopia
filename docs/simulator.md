# Try a device on your desktop

## Try the X4 Pro daily firmware controls

From the repository root run

```sh
cargo run --locked -p sinopia --example simulator -- --device x4-daily
```

On first launch tap **Library** on Home, then *The Tide Clock*. Turn
with a swipe, a tap on either side, or the arrow keys. Press **Home** to see the current book, reading time and page turns.
Tap the totals to explore **Week**, **Month** and **Books**.
Tap the jacket or **Continue reading** to resume.

To try footnotes on a separate virtual card, run

```sh
cargo run --locked -p sinopia --example simulator -- --device x4-daily --root target/notes-card --book examples/northern-reach.epub
```

Open **Library → Northern Reach** and tap the underlined **tide table**.
Short notes leave the passage visible. Long notes fill the screen and
show the current note page and total. Use the arrows or page keys to
turn within the note. Notes follow the book’s font, size and line
spacing. **Close** keeps your place in the book. Open the note again and choose
**Go to**, then tap page center → **Jump back**. For small markers, use
page center → **Notes & links** to pick a link by name.

To try **Contents**, tap the page center, choose **Contents** and tap *The Green Buoy*. Close and reopen the simulator to check the
passage. From a page, **Enter → Enter** opens Contents with the
current chapter highlighted. Choose with **↑ / ↓** and **Enter**, or
press **Esc** to stay put.

In **Library**, tap a row to read. Tap **…** or long-press a book for **Book details**.
Choose **Back** to keep the same row highlighted. Use **Previous** and
**Next** to change pages. The center label shows the current page and
total. Each file takes one slot, even when copies share a reading position.

Use the top-right layout button for **Cover list** (the default, five books),
**Cover grid** (four) or **Compact list** (eight). Use **All books** and
**Card order** below the title to change collection and file order.
Choose a layout and file order, then press **P** twice to sleep and wake.
Reopen Library to check the same settings. Filters reset to All books.

Hold a word for half a second and release. Drag either round handle to
another word. The selection snaps into place on release. Tap a handle to
make it the filled one and press **↑ / ↓** to move it one word at a time.
Choose **Define**, **Highlight** or **Cancel**. The selection stays on this
page. **Esc** cancels and **Enter** saves a highlight.

The reading menu also offers **Bookmarks → Highlight text**. Use the
page keys to move by word and **Enter** to choose each endpoint, or tap
two words, adjust **Start** or **End**, then choose **Save**. Turn a page and
return via **Bookmarks** and the **Highlights** filter. In **Book page**, tap the footer for chapter shortcuts.
Try **Quiet page** in **Reading defaults** or **Text & layout** to hide
the footer while keeping the same lines on the page. To reverse the
left and right edge taps, use **Home → Settings → Device & USB → Tap zones**.

In **Book page**, tall marks bracket the current chapter on the book
progress line. The left label counts pages within that chapter. For a long
chapter it can show an approximate percentage until the count is ready.
In the X4 daily window, counting starts after 500 ms without input and
continues in small steps at 50 ms intervals. In a scripted `x4-daily`
replay, each `idle` advances one step without producing a frame. Turn a
page or tap the footer to see the updated total.

To benchmark the daily reader with synthetic 15- and 81-page chapters, run
`cargo test --locked --release -p sinopia-esp32 --features catalog --test x4_chapter_progress -- --ignored --nocapture`.
Each `BENCH` row gives paragraph repetitions, trial (0 warms up), book open
and chapter entry in microseconds, peak requested Rust heap bytes, combined
idle work in microseconds, page count and twelve turn times in microseconds.
`SCAN` gives repetitions, trial, idle calls, slowest call in microseconds
and additional peak heap bytes. This uses host files and a frame checksum.
It excludes scheduling delays, physical card and panel latency, and device
memory outside the measured Rust allocations.

Try **Home → Settings → Reading defaults → Advanced layout**. Change
**Para gap** and apply. At 0 px, paragraphs follow the normal line spacing.
At 8 px, both the book and its footnotes add eight pixels between paragraphs.
Open **Text & layout** in the book for an override, then
**Use reading defaults** to reset it. To try a custom font, put a
standalone TTF in the virtual card’s `Sinopia/Fonts/` and restart the simulator.

Choose **Home → Settings → Frontlight** or open the same control
in the reading menu. Try 50% brightness, change Warmth and choose **Done**. Click
**Power** once to sleep and again to wake. The simulator creates a fresh reader and
reopens the saved passage. It stores light settings, but cannot model
physical light output, battery use or panel timing.

Choose **Home → Settings → Device & USB → Sleep screen** and try Power
with an EPUB that includes cover art. **Book cover** fits the jacket on
white without labels. **Minimal** shows the moon. **Custom image** uses
the installed picture or Minimal when missing. The simulator window has
no USB driver. The [virtual serial test](../platforms/desktop/tests/usb_font.rs)
exercises [image installation](usb.md#install-a-sleep-image) separately.

**Home** simulates the pad below the screen. It always goes Home while
awake. **Esc** simulates holding Previous for Back. **Enter** simulates
holding Next to select. **P** is Power. The script equivalents are
`home`, `back`, `select` and `power`. The simulator also accepts **M** for
settings, **S** for sleep and **W** for wake. After building,
run `python3 -B tests/conformance/x4_daily.py -v` for the [offline replay](../tests/conformance/x4_daily.py).
It compares the page on every turn and wake, checks Home and shelf
navigation, and injects failed saves and a rejected turn.

## Try connected reading

The default portrait profile includes BookOrbit and uses a separate
virtual card. Start it with *The Tide Clock*.

```sh
cargo run --locked -p sinopia --example simulator -- --device x4-pro
```

Tap the right side to reach *The Green Buoy*. Tap the center, then
**+** beside **Size** and **Apply**. Close the window and run the same
command again. The passage and size should be unchanged. For a slower
display, add `--delay-ms 350` (0–5000 ms). Wait for the panel to settle
before tapping again. Resizing scales the panel.

## Try shelf navigation

Turn a page, tap near the bottom center to reach the shelf, then tap the
current book. The same passage should reappear. On X4 Pro, **Esc** opens
the shelf and a second **Esc** resumes the retained reader.

To check all four profiles with disposable cards, run the following.
The replay selects another edition with the same title and author,
rejects its first display, retries and checks both the page and the turn
count after restarting.

```sh
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/navigation.py -v
```

## Try sleep and wake

With a book open in the `x4-pro` simulator, press **S** to sleep. The
last page stays visible. Try turning a page or opening BookOrbit. Both
inputs should be ignored. Press **W** to wake. The same page or open
menu repaints, and reading time resumes only when the page is visible.
This models retained memory. It cannot measure battery life.

To replay the firmware scenario with a disposable card, run these
commands from the repository root. They also check that a rejected
turn leaves the previous page visible on restart.

```sh
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/x4_power.py -v
```

The default check runs the firmware diagnostic on the host. After
[booting the X4 Pro diagnostic in QEMU](../platforms/esp32/README.md#reproduce-the-comparison),
compare the simulator images with that boot's serial output.

```sh
python3 -B tests/conformance/x4_power.py -v --uart \
  platforms/esp32/firmware/target/xtensa-esp32s3-espidf/release/qemu-uart.log
```

For a window replay, add `--demo 'swipe:left sleep right wake left'`
to the simulator command and use a fresh `--root` for the sample.

For a cold restart, the same test turns two pages, enlarges the type
and reopens the card in a new process. The [persistent firmware replay](../platforms/esp32/README.md#persistent-virtual-reader)
compares the restored page and history with two independent Xtensa boots.
It uses a disposable virtual filesystem and requires no physical reader.

## Touch controls

Use a finger or the primary mouse button. A gesture takes effect on
release. When switching between mouse and touch, pause briefly so the
simulator can ignore duplicate clicks. Keep the pointer inside the
displayed page, clear of the dark borders and toolbar.

| Where | Gesture | Result |
| --- | --- | --- |
| Reading | Tap left or right third, or swipe right or left | Previous or next page |
| Middle third | Tap top quarter | Reading tools, including statistics |
| Middle third | Tap center | Typography. Tap the left or right half of a setting, then Apply or Cancel |
| Middle third | Tap bottom quarter | Library |
| Text | Hold a word still for at least half a second | Dictionary lookup. Choose a source if prompted |
| Definition | Swipe up or down, or tap the center | Scroll or close |
| Library | Tap a book, hold a row or swipe vertically | Open, show actions or move through the list |
| BookOrbit | Tap a row, swipe vertically or tap the Back footer | Select, scroll or go back |

**BookOrbit** on the toolbar (or **C**) opens [in-app setup](bookorbit.md).
Tap the on-screen keyboard to enter a server or account. **Shift** toggles
case, **Sym** opens punctuation and **Done** submits a field. A password
is masked. You can also type, press **Enter** to submit or **Esc** to
cancel. While typing, C, M and Q enter letters.

## Try the touch walkthrough

This demo uses a disposable card, two sample dictionaries and a private
loopback catalog. It starts with a different book so you can see when
the download opens. No real BookOrbit account is needed.

```sh
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/touch.py --play x4-pro
```

1. Tap **BookOrbit → Set up BookOrbit**. Enter the loopback address
   printed in the terminal, including its port. Tap **Remember server**.
2. Choose **OPDS · Sign in**. Use the disposable credentials printed by
   the demo and tap **Test and sign in**. Tap **Continue**, then **Done ·
   Browse or review**.
3. Choose **Browse OPDS → The Tide Clock → Download and open**.
4. Swipe left. Tap the center, increase the size one step and apply.
   Hold **Buoy** in the heading and choose **Dictionary 1**. Tap the
   center to dismiss the definition.
5. Close the window to discard the card and stop the server. To skip
   account entry, try the [preconfigured demo](bookorbit.md#try-it-without-an-account).

The standard build includes networking and starts offline. The script key
is `connect`. For a build without the host HTTP client, run
`cargo run --locked -p sinopia --no-default-features --features window --example simulator`.

## Choose a profile

| `--device` | Panel | Start | Turn | Typography | Reading tools |
| --- | --- | --- | --- | --- | --- |
| `x4-daily` (offline) | 480 × 800 Mono1 | Home or saved book | ↑ / ↓ | Center → Text & layout | Center → Reading tools |
| `x4-pro` (default) | 480 × 800 Mono1 | Page | ↑ / ↓ | Enter | M |
| `waveshare` | 800 × 480 Mono1 | Page | ↑ / ↓ | Enter | M |
| `pw5` | 1236 × 1648 Gray8 | Shelf, Enter opens | ← / → | M | ↑ |
| `pw6` | 1264 × 1680 Gray8 | Shelf, Enter opens | ← / → | M | ↑ |

For the connected profiles, use the toolbar or keyboard. **Enter** selects, **Esc** goes back or
opens the shelf from a page, **M** opens shelf actions and **Q** quits.
On SD, **Enter**, **Esc** and **M** stand for Middle, holding Middle
and holding Up + Down. In Aa, **M** cycles fields. On Kindle, use ↑ / ↓
to choose a field and ← / → to adjust it. From the Kindle shelf, **Esc**
exits. X4 Pro uses virtual page keys and shares the SD menu shortcuts
with Waveshare. The virtual touch reports and panel orientation remain
assumptions until checked against a physical board.

## Books and state

The default card is `target/simulator/<device>` relative to your launch
directory. A new card starts with the sample unless you supply a book.
For a card that survives `cargo clean`, use a dedicated directory outside
`target`. For example, the following copies a local EPUB onto a PW5 card.

```sh
cargo run --locked -p sinopia --example simulator -- \
  --device pw5 --root "$HOME/Sinopia-PW5" --book examples/the-tide-clock.epub
```

Use one process per card. Choose a new or empty directory, or reuse a
marked simulator card. Keep it separate from mounted devices and real
libraries. The simulator stores copies in `Books/` and saves in `Sinopia/`.
A file with the same name and different contents is refused. Imports
accept non-hidden regular EPUB files up to 64 MiB. A book can pass import
and still fail during reading. On an existing card, find imports on the
shelf. Save frame captures outside the card.

To try lookup, quit after the first launch and generate the two
[sample dictionaries](dictionaries.md#try-two-dictionaries) once.

```sh
python3 tools/dictionaries/sample.py target/simulator/x4-pro/Sinopia
```

Reopen the reader. Press **M**, **Down**, **Enter** and choose a source.
Select a word with the arrows. **Enter** opens its definition and returns
to the word on the next press. **Esc** returns to the same page.

## Reproduce a problem

Use `tap:x,y`, `hold:x,y` or `swipe:left` (also right, up or down).
On `x4-daily`, use `drag:x1,y1,x2,y2` for a handle drag. On a fresh
card with the sample EPUB, `--script 'select select down hold:110,50 drag:170,65,225,50 tap:216,120'` highlights “Green Buoy”.
Coordinates start at the top left of the logical panel. For example,
`--device x4-pro --demo 'swipe:left tap:240,400 tap:350,304 tap:240,496'`
turns a page and increases the type size on a fresh card. The script
action `connect` opens BookOrbit. Use disposable accounts for tests.
Traces of key coordinates can reveal what you typed.

The same device adapters accept `up down left right select back menu`.
Use `--demo` to watch the steps in a native window that closes on completion.
Use `--script` to run without a window. These examples isolate their saves.

```sh
cargo build --locked -p sinopia --example simulator
sim=target/debug/examples/simulator
run=$(mktemp -d)
"$sim" --device pw5 --root "$run/kindle" --demo 'select right menu right select'
"$sim" --root "$run/card" --script 'down select down select' --frames "$run/first"
"$sim" --root "$run/card" --script '' --frames "$run/reopened"
cmp "$run/first/0005.pgm" "$run/reopened/0001.pgm"
```

The capture directory must be new. Each displayed frame produces one
numbered grayscale PGM, starting at 1. To reject the next page after
the opening frame, run the following with the same variables. The first
command should exit with an injected display error. The comparison after
restart should still succeed.

```sh
"$sim" --root "$run/card" --script down --fail-frame 2
"$sim" --root "$run/card" --script '' --frames "$run/after"
cmp "$run/first/0005.pgm" "$run/after/0001.pgm"
```

## Run the checks

```sh
cargo test --locked -p sinopia --example simulator
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/simulator.py -v
python3 -B tests/conformance/touch.py -v
# With a window server, also exercise native presentation and restart.
SINOPIA_TEST_WINDOW=1 python3 -B tests/conformance/simulator.py -v Simulator.test_window
```

See the [parity tracker](parity.md) for the independent expectations and
[Linux CI](../.github/workflows/desktop-e2e.yml) for pointer and keyboard
tests. The simulator exercises reader decisions, files and host presentation.
A delay only changes when the window accepts a frame. Hardware refresh,
ghosting, wake, power loss, memory pressure and physical input still need
[separate validation](architecture.md#next-hardware-tests).
