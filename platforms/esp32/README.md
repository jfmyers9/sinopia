# ESP32-S3 sample

The [adapter](src/lib.rs) reads EPUBs from microSD or the bundled *The Tide Clock* using
Liberation Serif Regular at 24 px by default and the core's embedded EPUB limits.
The [firmware](firmware/src/main.rs) checks that the packed pixels
are in PSRAM and prints memory readings and a checksum to UART0 at 115200 baud.
The sample and bundled fonts live in read-only flash. The default headless build runs
once and needs no SD card, display driver or network. The
[X4 Pro diagnostic](#x4-pro-virtual-reader) exercises the shared reading
application in QEMU. The [physical X4 Pro adapter](#physical-x4-pro)
has a separate identity check and opt-in drive profile. Enable
[`waveshare`](#full-refresh-on-the-waveshare-esp32-s3-epaper-397) only on the
Waveshare ESP32-S3-ePaper-3.97.

## Compare on a development machine

From the repository root, run the host check with Python 3 and stable Rust.

```sh
python3 platforms/esp32/verify.py
```

This runs the headless desktop simulator with the X4 Pro profile and cache
disabled. It repacks the black and white PGM samples independently, then
compares every byte with the native adapter output for both profiles.
The default portrait frame
has 800 rows of 60 bytes, most significant bit first, white set to 1.
The pinned CRC-32 is `1bdb4c1b`. Review the image and rerun the comparison
before changing `DESKTOP_CRC32` after an intentional rendering change.

The host reference now shows *sea* in italics on the opening page.
Older firmware before publisher emphasis used `221c2c74` for the X4 Pro
portrait frame, `51729001` for the rotated panel and `e25c794c` for the
Waveshare page. Use the matching checkout when verifying an older capture.

## Build the firmware

The firmware has its own Cargo workspace and lockfile. Run Cargo **from
the firmware directory** so it loads the Xtensa linker and build-std
configuration. Keep the root toolchain on stable Rust.

Install [Espressif's Rust toolchain](https://docs.espressif.com/projects/rust/book/getting-started/toolchain.html)
and ldproxy once. These commands assume a Unix shell, rustup, Git and
Python 3 with venv support. The tested Python version is 3.12.

```sh
cargo install espup --version 0.19.0 --locked
cargo install ldproxy --version 0.3.5 --locked
espup install --targets esp32s3 --std --toolchain-version 1.100.0.0 --export-file "$HOME/export-esp.sh"
```

Source the generated environment file in each new terminal. Starting at
the repository root, build the normal checksum-only firmware.

```sh
. "$HOME/export-esp.sh"
cd platforms/esp32/firmware
cargo +esp build --release --locked
```

The first build downloads ESP-IDF 5.5.5 and its build tools into
`.embuild/`. The ELF is `target/xtensa-esp32s3-espidf/release/sinopia-s3`.
Use the committed lockfile for compatible ESP-IDF bindings and libc.

## Verify Xtensa output in QEMU

Use [Espressif's QEMU](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-guides/tools/qemu.html)
with [ESP32-S3 and octal PSRAM support](https://github.com/espressif/esp-toolchain-docs/blob/main/qemu/esp32s3/README.md).
If it is not already on PATH, install the IDF version from the firmware
directory after the first build. Install the runtime libraries listed in
the QEMU guide for your OS.

```sh
export IDF_TOOLS_PATH="$PWD/.embuild/espressif"
python3 "$IDF_TOOLS_PATH/esp-idf/v5.5.5/tools/idf_tools.py" install qemu-xtensa
export PATH="$IDF_TOOLS_PATH/tools/qemu-xtensa/esp_develop_9.2.2_20260417/qemu/bin:$PATH"
```

Still in the firmware directory, enable the full UART dump for comparison.

```sh
cargo +esp build --release --locked --features dump-frame
python3 qemu.py
cd ../../..
python3 platforms/esp32/verify.py --log platforms/esp32/firmware/target/xtensa-esp32s3-espidf/release/qemu-uart.log
```

[The runner](firmware/qemu.py) packages the current release ELF, bootloader
and partition table into a fresh virtual flash image using the build's
local esptool. It boots with 8 MiB octal PSRAM and stops QEMU after the
firmware reports success or failure. It never opens a hardware port.
The verifier requires a PSRAM-backed frame, 800 ordered hex rows, a
successful checksum and exact equality with desktop. A single boot's
raw serial capture from a board can be used with the same `--log` option.

**Hardware assumptions** are 16 MiB flash, 80 MHz octal PSRAM and a
single factory app partition. This is a development layout. Before using
a physical board, verify its flash, PSRAM, partition map and recovery
procedure against the [hardware plan](../../docs/architecture.md#next-hardware-tests).
The default QEMU build does not drive pins.

## X4 Pro virtual reader

`x4-pro` and `waveshare` are mutually exclusive firmware features. The
[diagnostic](firmware/src/diagnostic.rs) runs the simulator's X4 Pro
[App](src/x4.rs) on Xtensa with the bundled EPUB and a synthetic display.
It never initializes a board driver, mounts a card or contacts a service.
Sleep retains the app in memory. This exercises input suppression and
repaint on wake, without putting the SoC into a hardware sleep mode.

### Reproduce the comparison

For the host trace alone, run this from the repository root.

```sh
cargo test --locked --offline -p sinopia-esp32 --features sdcard --test x4_diagnostic -- --nocapture
```

For Xtensa, use the Rust and QEMU setup above. These commands use the
existing local ESP-IDF 5.5.5 installation and cached Rust dependencies.
The paths below match the macOS tool versions used for this run. Set
`ESP_TOOLS` to the directory containing the installed `env.sh` and
`bin/qemu-system-xtensa`, or source your own ESP export and add QEMU
to PATH as above. Start in the repository root.

```sh
. "$ESP_TOOLS/env.sh"
cd platforms/esp32/firmware
export IDF_TOOLS_PATH="$PWD/.embuild/espressif"
export IDF_PATH="$IDF_TOOLS_PATH/esp-idf/v5.5.5" ESP_IDF_TOOLS_INSTALL_DIR=fromenv
export IDF_PYTHON_ENV_PATH="$IDF_TOOLS_PATH/python_env/idf5.5_py3.12_env"
export ESP_ROM_ELF_DIR="$(echo "$IDF_TOOLS_PATH"/tools/esp-rom-elfs/*)"
tools="$IDF_TOOLS_PATH/tools"
export PATH="$tools/ninja/1.12.1:$tools/esp32ulp-elf/2.38_20240113/esp32ulp-elf/bin:$PATH"
export PATH="$tools/xtensa-esp-elf/esp-14.2.0_20260121/xtensa-esp-elf/bin:$tools/cmake/3.30.2/CMake.app/Contents/bin:$PATH"
export PATH="$IDF_PYTHON_ENV_PATH/bin:$IDF_PATH/tools:$PATH"
export CARGO_NET_OFFLINE=true PIP_NO_INDEX=1
cargo +esp build --locked --offline --release --features x4-pro
python3 qemu.py --x4-pro
```

The reader exceeds ESP-IDF's 1,500 KiB factory slot. The runner uses the
3 MiB development slot from `waveshare.csv` **only on the virtual disk**,
checks the image size, then boots with 8 MiB octal PSRAM. It invokes
[verify_x4.py](firmware/verify_x4.py) to compare each UART event with a
fresh host run. To recheck a saved trace without booting again, run
`python3 verify_x4.py target/xtensa-esp32s3-espidf/release/qemu-uart.log`
from the firmware directory. Each QEMU launch replaces that log.

### Input and presentation assumptions

[Tuya's X4 Pro board description](https://github.com/tuya/TuyaOpen/blob/master/boards/ESP32/XTEINK_X4_PRO/board_config.h)
suggests portrait GT911 coordinates and active-low page keys. The
[input adapter](src/x4/input.rs) models status and an eight-byte contact
using the [Goodix report layout](https://github.com/torvalds/linux/blob/v6.12/drivers/input/touchscreen/goodix.c).
It accepts one contact inside 480 × 800 and classifies the gesture on
release. Truncated contacts, extra fingers, out-of-range points or a
changed ID block input until release. Virtual left and right levels
feed the existing 10 ms button sampler. Each simulated press includes
four idle, four pressed and four released samples. Power, Home, actual
bus transactions, interrupts and electrical debounce remain unverified.

### Virtual panel transactions

The [driver](src/x4/panel.rs) accepts a portrait 480 × 800 Mono1 frame.
Invalid frames fail before the transport is touched. After `begin`, the
driver rotates the pixels clockwise and calls `write_row` 480 times in
order. Each call borrows the same 100-byte scratch row for 800 pixels.
The driver updates a running CRC and allocates no second image. A
transport can stop the scan at any row by returning an error.

After `refresh`, the driver calls `busy` at most eight times. The first
ready response allows one `acknowledge` call. Success there lets the App
commit the displayed position. Eight busy responses yield `TimedOut`.
Any error from `begin` through acknowledgement calls `abort` once and
returns the original error without retry. A failed wake retains sleep
and can retry with a new full transfer. A failed page turn requires a
fresh session. The poll budget bounds virtual calls only. A physical
transport would also need measured deadlines on its individual operations.

Before opening the book, the diagnostic deliberately fails a write at
zero-based row 240 and then simulates a permanently busy refresh. The
first two `PANEL` lines must show 240 rows with no polls and 480 rows
with eight polls respectively. Each reports one abort and zero accepted
frames. The final `PANEL` line covers the reader alone, with four accepted
frames and one rejected acknowledgement. Normal virtual refreshes report
busy once, then ready. The verifier compares all three lines with the host.

Each `X4` line records the latest **attempted** portrait and clockwise
panel CRCs and the last **acknowledged** zero-based chapter and byte.
The last step rejects acknowledgement after transfer.

| Stage | Attempts | Chapter, byte | Portrait CRC | Panel CRC |
| --- | ---: | --- | --- | --- |
| Start | 1 | 0, 0 | `1bdb4c1b` | `45fc47b3` |
| Swipe left | 2 | 1, 0 | `5d3cee79` | `75f91185` |
| Sleep | 2 | 1, 0 | `5d3cee79` | `75f91185` |
| Next asleep | 2 | 1, 0 | `5d3cee79` | `75f91185` |
| Wake | 3 | 1, 0 | `5d3cee79` | `75f91185` |
| Previous | 4 | 0, 0 | `1bdb4c1b` | `45fc47b3` |
| Reject Next | 5 | 0, 0 | `5d3cee79` | `75f91185` |

The earlier release run, before publisher emphasis, used one 48,000-byte
PSRAM frame. Peak heap deltas from the post-boot baseline were 14,728
bytes internal and 92,168 bytes external. Both pools returned to
baseline. The 32 KiB main task stack had 11,976 bytes minimum unused.
These numbers exclude boot allocations, physical peripheral drivers,
card I/O and networking. They cover this sample only. This flash-only
replay has no persistent save.

**Do not flash this image to an X4 Pro.** Verify the board revision,
panel controller and orientation, touch axes, rail sequencing, boot
straps, security state and actual partitions first. Follow the
[recovery plan](../../docs/architecture.md#next-hardware-tests) and
the [offline checks](#crosspoint-recovery-check). The QEMU partition
layout provides no OTA rollback.

### Persistent virtual reader

From the firmware directory with the same environment, use a separate
build for the [two-boot test](firmware/qemu_persistent.py). The runner
creates a disposable 16 MiB virtual flash, including a 1 MiB wear-levelled
FAT volume. It accepts no device or external image path. **Never flash
this build or its partition table.**

```sh
cargo +esp build --locked --offline --release --features x4-persistent
python3 -B qemu_persistent.py --check-guard
python3 -B qemu_persistent.py > target/persistent.log
cd ../../..
cargo build --locked -p sinopia --example simulator
python3 -B tests/conformance/x4_power.py --persistent-log platforms/esp32/firmware/target/persistent.log
```

The guard check corrupts the fixture marker and requires the entire FAT
partition to remain unchanged. On a fresh boot, the inspection used by
the board build finds two books without creating reader state. The shelf
starts with zero sessions. Simulated key levels select the second book.
The reader enlarges the type, turns by key and tap, visits the shelf,
suspends, wakes and suspends again. A fresh process opens the same
volume without reformatting. Its first page must match the one saved.
The last command independently repacks the desktop simulator's pixels
and compares both boot records with the host. For *The Tide Clock* the
saved chapter index is 1, byte 774, size 25, turns 2 and panel CRC
`06d9bfc1`.

For this sample, peak increases from the post-boot baseline were 67,212
bytes of internal heap and 126,132 bytes of PSRAM. The dedicated 48 KiB
reader stack had at least 11,248 bytes free. The runner rejects less
than 4 KiB free on either boot. This measures an orderly restart on
emulated flash. Physical SD, power loss during a write, drivers and
networking remain outside the measurement.

### Routine X4 Pro updates

For an authorized app-only update on the same reader, keep the original
CrossPoint backups and reuse the verified recovery baseline. Skip the
full offline replacement and restore rehearsal.

1. Match the USB identity and installed app to the last verified install.
   Check the candidate image, its size and the active slot. Confirm the
   bootloader, partition table and OTA selector still match the baseline.
2. Back up settings privately and verify the copy. Write only the app
   in the active slot. Verify the resulting slot and unchanged settings
   and boot metadata. Check startup and close the serial port after use.

Stop on unexpected differences. Recheck recovery before switching devices,
changing boot metadata, flash layout or the restore procedure, exceeding
the previously verified restore footprint, or replacing uncertain backups.
The flash backups exclude the microSD card.

### CrossPoint recovery check

Before rehearsing a daily, fast or connected build, check the uncompressed
application image for duplicate font arrays. This requires no backup files.

```sh
python3 -B platforms/esp32/firmware/check_x4_fonts.py "$APP_BIN"
```

Only the main session may access the reader. Keep flash images, settings,
credentials and the SD backup outside the repository in private storage.
After two independent reads, compare them with the exact installed
CrossPoint build. Run from the repository root with the two backup paths
and the directory holding `bootloader.bin`, `partitions.bin` and
`firmware.bin`.

```sh
python3 -B platforms/esp32/firmware/check_recovery.py "$FIRST" "$SECOND" "$CROSSPOINT_BUILD"
```

The [checker](firmware/check_recovery.py) reads files only. It recognizes
one 16 MiB layout with two 0x640000-byte app slots and an initial app0
selector. It checks both complete reads, the partition table, selector,
bootloader and installed application. Add `--candidate "$APP_BIN"` to
simulate an app-only replacement and restore in memory, with 4 KiB sector
erases. It rejects a candidate larger than the installed app and compares
every byte of the restored slot, including the final sector's unused tail.
This checks byte preservation only. It cannot establish that a candidate
is appropriate for the board. Investigate any discrepancy before continuing.
A match leaves SD data (including hidden `.crosspoint/`), automatic rollback
and physical restoration unverified. See the [hardware test plan](../../docs/architecture.md#next-hardware-tests)
before considering a separately authorized device write.

After USB access, close the port and check input on the installed app.
After restoring CrossPoint, check it responds too. A reset message or a retained e-ink page cannot confirm startup.
If the reader is unresponsive, stop further trials and use the owner's
CrossPoint power and reset procedure before proceeding.

## Physical X4 Pro

The [board adapter](firmware/src/x4_board.rs) mounted an ordinary SD card
and completed a shelf refresh on one physical X4 Pro. See the
[trial record](../../docs/parity.md#x4-pro-evidence) for input and wake checks.
The X4 Pro has multiple display variants.
Neither the model name nor an NVS record can authorize the display sequence.

**Build the X4 Pro app.** With the [cached ESP-IDF tools and pinned
MicroLink and TinyUSB checkouts](tailnet/README.md#reproduce-offline), run this from
the repository root.

```sh
python3 -B platforms/esp32/build_x4.py
```

The command builds and validates `sinopia-x4-pro.bin` in
`platforms/esp32/firmware/target/tailnet/xtensa-esp32s3-espidf/release/`.
It does not access the device. This is the standard reader build. It
includes fast page turns, offline reading, fonts, OPDS, KOReader Sync
and optional Tailscale. The Cargo profiles below allow developers to
isolate board, display, memory and networking issues.

| Firmware feature | Behavior |
| --- | --- |
| `x4-pro` | Pin-free reader replay in QEMU. |
| `x4-persistent` | Separate virtual-media boot experiment with the persistence module. |
| `x4-board` | Physical reset and identity reads only. Returns after reporting the result. |
| `x4-uc8179` | QY UC8179 full refresh after identification. Bundled book and page turns only, no card. |
| `x4-inspect` | Probe, mount and check the first page of books in `/Books`. Report the count over serial without opening reader state or refreshing the panel. |
| `x4-offline` | QY display, marked test card, two-key navigation and retained pause. |
| `x4-touch` | Offline build with GT911 touch and Home. A failed touch bus leaves button controls available. |
| `x4-daily` | Ordinary FAT card, Home, touch and page keys, frontlight, battery and Power wake. Full refreshes. |
| `x4-fast` | Daily reader with experimental differential page turns on an identified QY panel. |
| `x4-connected` | Experimental fast build with [BookOrbit downloads and manual KOReader Sync](x4-networking.md). No native Tailscale. |
| `x4-tailnet` | Experimental [combined build](tailnet/README.md) for KOSync, BookOrbit sync and OPDS downloads. [Direct HTTPS or native Tailscale](x4-networking.md#which-connection-should-i-use) selected in Settings. |

Keep the physical build separate from the virtual features, Waveshare and
`dump-frame`. The compiler rejects inspection combined with a writable
mode. The two connected profiles start Wi-Fi only for explicit network actions. Daily builds enable the
frontlight, battery checks and hardware sleep. The probe drives display GPIO
and **is a physical operation** if executed on a board. Follow the recovery checks above before considering
deployment. The QEMU partition layout and Waveshare packaging commands
do not apply here.

### Reading on the X4 Pro with x4-daily

The [daily reader](firmware/src/x4_board/daily.rs) accepts a personal FAT
card without the test marker. It never formats the card. Sinopia reads
EPUBs in place and limits card writes to `/Sinopia`. The native Tailscale
profile also stores its own identity in internal flash. Flash recovery does not
restore SD contents. Leave the card in place while the reader is running.

These controls apply to the updated daily and fast builds. The original
round 24 build uses a short Power press for settings and a hold for sleep.

| Control | While awake | While sleeping |
| --- | --- | --- |
| Top Reset | Hardware restart. Use only if stuck. Unsaved changes can be lost. | Restarts the board. Leave both page keys released. |
| Top-right Power | Press and release once to save and sleep. Longer presses do the same. | Press once to wake. |
| Side keys | Previous and Next turn pages or move focus up and down. Hold Previous for Back or Next to select. | Leave both released. |
| Home pad below the screen | Tap once to open Home. Double-tap to toggle the frontlight. While reading, hold for 800 ms and release to check KOReader Sync. | Inactive |
| Touchscreen | Tap visible controls. In a book, tap the center for the reading menu. | Inactive |

**Home.** On first use, tap **Library** to browse the card. Tap a row
to read or hold it for actions. Previous and Next below the list change
pages. Tap Home at the top left to leave the shelf. Connected builds
also offer [Catalog](x4-networking.md#download-books-from-bookorbit)
on Home. The current book’s jacket uses its declared PNG or JPEG cover when
it fits the [memory limits](../../docs/architecture.md#x4-pro-application).
Other books use a monochrome illustration. Tap the reading totals for
**Week**, **Month** and **Books**. Choose a day or title for details.
Use the page keys to move the outline and Middle to inspect a day or
book. Hold Middle to go back. The weekly bars and monthly underlines show
time relative to the busiest day. Best streak counts consecutive days
within the displayed period. The average excludes days without activity.
Books reads three library files per page. Choose **Continue counting** to
include another 16 history entries in the lifetime totals.

Dated views use up to 64 days of UTC activity. If the clock is unavailable,
**Books** still shows the saved per-book totals. Tap **Back** to return.
Tap the jacket or **Continue reading**
to go back. On startup, an available saved book reopens directly.

**Library views.** Use the top-right layout button or **Settings → Library**
to choose **Cover list** (default, five books), **Cover grid** (four) or
**Compact list** (eight). Below the title, choose a collection or file
order. Tap **…**, hold a book or hold both page keys to open **Book details**. From there you can mark a favourite, change finished status, open saved passages or inspect the file.
Choose **Continue reading** for the current book and books with saved
positions. Marking a book finished removes it from this view without
clearing the position. Choose **All books** to leave any collection. The reader
remembers the layout and file order across sleep. A new Library
opens on All books so a previous filter cannot hide new additions.
The footer shows the current page and total. Each file gets its own slot,
including copies that share a reading position. The list uses filenames
to distinguish copies on the same page. Sorted views and collections
cover up to 128 paths and 24 KiB of path names. File order folds ASCII
case. Filtering checks at most five EPUBs per poll. Cancel between batches
to keep the original shelf. The path limits apply per view and exclude
ID tables, parser buffers and covers.
Use card order for larger libraries. Cover layouts decode up to five jackets
per page. A missing or oversized image gets a fallback.

**While reading**, tap the left or right third to turn or swipe horizontally.
**Home → Settings → Device & USB → Tap zones** can reverse the sides or make
both advance. **Page buttons** reverses the short presses independently.
Tap the center for the [chapter panel](src/x4/menu.rs). Tap an arrow to
jump a chapter, **Text** to adjust this book or **Frontlight** to change
brightness and warmth. **Sync** appears on connected builds. Tap the
visible page above the panel or choose **Resume** to return. Tap the Home
pad below the screen once to open Home, or twice quickly to turn on the
frontlight from the current screen.
[Try the same controls on your desktop](../../docs/simulator.md#try-the-x4-pro-daily-firmware-controls).

**Notes and links.** Tap a footnote marker or an internal link directly,
even near the edge of the page. For small markers, open the chapter panel
and choose **Notes & links** when available. Hold Next to select and
hold Previous to go back. Hold both page keys to browse links inside
a note. Dismissing a preview preserves the passage.
An explicit jump saves the new position after the panel accepts it.
Use **Jump back** in the chapter panel to return to an earlier passage.
The return history belongs to this open book and resets on cold wake.

**Select text.** Hold a word for half a second, then lift your finger.
Drag either handle to another word on this page. The display updates on
release. The filled handle moves one word with each press of Previous or
Next. Tap the other handle to switch. Choose **Define** to look up the
selection, **Highlight** to save it or **Cancel** to return to the page.
Holding Next saves and holding Previous cancels.

**Saved passages.** Tap page center → **Bookmarks**. Choose **Bookmark
page** or **Highlight text**. Tap the first and last words on the page.
Use the arrows beside **Start** and **End** to move either boundary by a
word, then choose **Save**. With the side buttons, move by word and hold
Next to select each endpoint. **All**, **Bookmarks** and **Highlights**
show separate counts. Swipe left or right or use **Next** and **Prev**
to move four entries at a time. Open a row to jump or remove it. Holding
a row goes directly to the removal prompt with **Cancel** selected.
The two types share 32 local slots per book.

**Reading footer.** Tap the footer for book progress, chapter shortcuts
and Contents. The left count (`13 / 81`) shows the page and chapter total
at the current text size. While the reader counts a long chapter between
inputs, `p. 13 · ~15%` gives an estimate within that chapter. The exact
count appears on the next redraw without an extra e-ink refresh.

Short ticks on the progress line mark chapter boundaries. Two taller
ticks bracket the current chapter. Chapters follow EPUB spine files,
so several headings in one file share a range. Nearby ticks can merge.
The line and center percentage estimate how far the end of the page is
through the book, weighted by chapter size. They do not determine the
saved passage or sync position. The battery appears on the
right when the gauge is available. It updates on startup, when you open
light settings and every eight turns.

**Chapter navigation.** Choose **Contents** for a chapter list. When
the EPUB provides nested navigation, expand a part to see its chapters.
With buttons, hold Next twice from the page, then move with the side keys and hold Next to
jump. Hold Previous to return without moving. Choosing the current chapter
reopens its first page. A chapter jump saves the new passage after the
display accepts it and leaves the page-turn count alone.

**Reading defaults.** Choose **Home → Settings → Reading defaults** for
the page mode, font, size, margins, line gap and left or justified alignment.
The sample changes as you edit. **Preview** uses a sample for defaults and
the current passage for a book. Tap **−** or **+** or use the page keys
to adjust size in the preview. **Back** returns to the draft. With buttons,
cycle past the advanced reset to **Preview**, then hold Next to open it.
Hold Next again to return.
**Book page** shows the footer by default. **Quiet page** hides it and
extends your usual tap zones to the bottom edge. Both modes keep the
same line breaks and reserve room for the highlight controls. In Quiet page, tap the center to see the current chapter and percentage.
**Advanced layout** sets each edge separately, paragraph spacing, first-line
indent, heavier strokes and optional hyphenation.

- **Indent → Auto** follows the book's indentation. Where the book gives
  no rule, ordinary paragraphs indent by one em at your current font size.
  Tap **+** once for an explicit **0 px** or keep going for a fixed indent.
  Tap **−** at zero to return to **Auto**. Older saved values of zero
  become Auto. Existing positive indents stay fixed.
- **Book spacing** starts on. Turn it off to ignore the publisher's CSS
  indentation and vertical spacing. Structural scene breaks still apply.
- **Para gap** controls extra space between ordinary paragraphs in the book
  and footnotes. At **0 px** it adds none. An intentional section break
  can still leave a gap.

Choose **Done → Apply** to save. **Reset** in Advanced layout restores Auto
and Book spacing in the draft. The X4 Pro starts with **Justified** and
**Hyphens** on. Saved reading defaults and book overrides take priority.
Justified text balances adjacent body lines and leaves headings and
paragraph endings unstretched. **Hyphens**
uses offline patterns for US and British English, French and Spanish.
Untagged books use US English. Other languages use only breaks supplied
by the publisher and ordinary word wrapping.
**Text & layout** in a book changes only that book. **Apply** keeps
the passage. **Use reading defaults** clears the override, including
an older per-book size. Press both page keys to switch rows, use either
key to adjust, hold Next to apply or hold Previous to cancel.

**USB Drive.** On the full build, choose **Home → Settings → Device & USB
→ USB transfer → USB Drive** to [manage the whole card in Finder](../../docs/usb.md#usb-drive).
The reader closes its files first. The computer can write anywhere on the
card. Eject it on the computer to restart the reader.

**Install fonts.** Choose **Home → Settings → Device & USB → USB transfer
→ Serial transfer** (formerly **Start transfer**) and run [`sinopia install-font`](../../docs/usb.md) on
a Mac or Linux computer. Inspect the preview and choose **Use as default**
or **Done**. Revisit any face under **Installed fonts**. Bookerly and
Literata transferred over USB. Touch recovery awaits a physical retest.

You can also turn off the reader and copy standalone TrueType files
you have permission to use into `/Sinopia/Fonts/` on the card. Reinsert
the card and restart. The filename appears in the font selector.
The reader tries up to 12 TTFs in filename order within the first 128
entries, reads up to 4 MiB and keeps up to four usable faces (1.5 MiB
each, 2 MiB total). A missing font falls back to the built-in serif.
Font files stay on the card. No custom fonts ship in the app.

Hold a word and tap **Define** to [look it up](../../docs/dictionaries.md)
without leaving the page. Choose **Full entry** to read more or **Change word** to adjust the selection. **Home → Settings → Dictionaries** shows the
installed count and lets you turn long-press selection on or off.

**Frontlight and battery.** The frontlight illuminates the page in dim
rooms. Double-tap the Home pad within 400 ms to toggle the light.
Turning it off keeps the brightness and warmth, even across sleep and
wake. If no brightness is saved, the light starts at 35%.
Choose **Home → Settings → Frontlight** or open
the same control in the reading menu. Tap halfway along Brightness for
50%. Warmth shifts the light from cool white to amber. **Done**, Home and
sleep save changes. Battery appears only after a valid gauge reading.

**Diagnostics.** Under **Home → Settings → Device & USB → Diagnostics**,
turn recording on for a reading trial. It starts off. The reader offers
the latest 256 events for [private CSV export over USB](../../docs/usb.md#export-diagnostics).
Turning it off retains saved events. **Clear history** removes them.

**Sleep screen.** Select **Home → Settings → Device & USB → Sleep screen**.
The default **Book cover** centers the current jacket with no overlays.
**Custom image** displays a [PNG or JPEG installed by USB](../../docs/usb.md#install-a-sleep-image).
**Minimal** shows the moon and doubles as the fallback for absent or
unreadable artwork.

**Sleep.** Use Power or choose Sleep. Inactivity also requests sleep
after 15 minutes by default. **Device & USB** offers 5, 15 or 30 minutes
and **Never**. It also sets full refresh to every page, every six pages
or every twelve pages on supported panels. Wait for the sleep screen to finish refreshing, then press
top-right Power with both page keys released. The reader reopens the
saved passage. A save warning keeps it awake. To check battery operation,
repeat the sequence with USB disconnected throughout. Reconnecting USB
can start the board and cannot establish whether Power woke it.

**Button shortcuts.** Hold Next for about a second and release to select,
edit or open the reading menu. Hold Previous to go back one level, return
Home from the shelf or page, or continue the book from Home. Hold both
keys together for Book actions on the shelf or reading tools on the page.

**Book actions.** Long-press a book or highlight it with the side keys
and hold both keys together. Either gesture opens the same menu directly.
Choose Favourite, Mark finished, Statistics, All books, Sync info or Back.
The page number between Previous and Next is a label.

The shelf checks `/Books` first, then the card root and conventional
folders such as `/eBooks`, `/EPUB`, `/EPUBs`, `/Library` and `/Documents`.
Names are case insensitive. One more level of collection folders is
supported. Move past a shelf boundary to reach the next folder. Discovery
stops at 64 directories or 4,096 entries. A scan error leaves the books
in place. Hidden entries and the CrossPoint state directory are excluded.

### Offline reading on designated test media

Use a separate, disposable FAT card with two distinct EPUBs directly in
`/Books`. Keep personal and CrossPoint data off it. The [inspection](src/sdcard.rs)
visits at most 256 entries plus an overflow check, opens up to 32 candidate
EPUBs and budgets 8 MiB of positioned reads, charging at least 512 bytes
per request. It holds one publication and frame at a time. Invalid books
are skipped. A scan limit is an error. This path performs no application
writes. The driver does not enforce hardware write protection.

For `x4-offline` and `x4-touch`, the root file `SINOPIA.TST` must contain exactly
`sinopia-x4-test` followed by one LF. The firmware never creates this
marker or formats a card. [Startup](firmware/src/offline.rs) checks the
marker before opening the reader. Saves live under `/Sinopia`. The marker
prevents accidental selection of an ordinary card. It cannot protect
against a card swap during operation.

1. On a fresh card, use short Previous/Next presses to move focus. Hold
   Next for about a second and release to open the second book.
2. Turn twice. Hold Next to open typography, tap Next to enlarge the
   type and hold Next to apply. Hold Previous for Back and the shelf.
   Hold both page buttons for actions. The touch build also accepts a
   tap or swipe and Home for Back.
3. Power pauses and resumes the reader in RAM. The board still draws
   power. Confirm input is ignored while paused and the page returns.
4. After an orderly restart check the book, passage, size and turn count.
   Record the physical observations separately from the virtual replay.

### Build and test without a device

The [native Tailscale experiment](tailnet/README.md) has separate
build steps and an offline QEMU check. The [offline trace checker](verify_x4_trace.py)
accepts a private, saved single-book log. Compare it with independently
counted turns. A missing sequence, failed save or USB restart invalidates
a continuous run. Use `--source synthetic` for generated traces.

```sh
python3 -B platforms/esp32/verify_x4_trace.py "$TRACE" --source device --presses 50 --min-streak 50
```

Only add `--wakes 10 --require-battery` for a capture spanning ten
verified Power resumes with gauge samples. Charging and USB-powered
measurements cannot establish overnight battery drain.

From the repository root, run the mock bus tests. They use the actual
reader, button decoder and QY wire order with synthetic register responses.

```sh
cargo test --locked --offline --manifest-path platforms/esp32/firmware/Cargo.toml --features x4-touch --bin sinopia-s3
cargo test --locked --offline --manifest-path platforms/esp32/firmware/Cargo.toml --features x4-daily --bin sinopia-s3
cargo test --locked --offline --manifest-path platforms/esp32/firmware/Cargo.toml --features x4-fast --bin sinopia-s3
cargo test --locked --offline --manifest-path platforms/esp32/firmware/Cargo.toml --features x4-connected --bin sinopia-s3
```

With the ESP environment from the virtual reader section loaded, run
these build-only commands from `platforms/esp32/firmware`. All builds
write the same ELF path, so check the selected feature on every build.

```sh
cargo +esp build --locked --offline --release --features x4-board
cargo +esp build --locked --offline --release --features x4-uc8179
cargo +esp build --locked --offline --release --features x4-inspect
cargo +esp build --locked --offline --release --features x4-offline
cargo +esp build --locked --offline --release --features x4-touch
cargo +esp build --locked --offline --release --features x4-daily
cargo +esp build --locked --offline --release --features x4-fast
cargo +esp build --locked --offline --release --features x4-connected
```

### Page turn performance

After 500 ms without input on a reading page, the X4 Pro prepares one
forward page in the current chapter. It checks for input between slices
spaced 50 ms apart. A slice attempts layout with at most one 4 KiB decoder
step or paints up to three lines. The idle chapter count continues once
the page is ready or skipped. A turn never waits for preparation to finish.

The optional frame uses 48,000 bytes of PSRAM. The board requires 512 KiB
free and a contiguous 128 KiB block before starting, then verifies the
actual frame address. The reader limits speculative decoding to eight
blocks and the saved page text to 8 KiB. Large pages, failed allocations,
chapter transitions and backward turns use normal rendering. Menus and
layout changes release the preview. Only a real Next commits the layout
and adds the live footer and link underlines. The display must still
acknowledge the frame before the save and statistics advance.

To measure on the host with a generated EPUB and temporary card, run

```sh
cargo test --locked --release -p sinopia-esp32 --features catalog --test x4_chapter_progress measure -- --ignored --nocapture --test-threads=1
```

`measure_chapters` covers 264 turns with the short and long chapters
already indexed. Each turn includes the host save and a screen checksum.
`measure_turn_stages` reports 48 additional turns. Each `STAGES` row
gives the turn index, host step, isolated page paint and two QY plane
scans in microseconds, then paint allocation count, peak live bytes
during paint and CRCs for the text and displayed frame. Paint and scan
are separate replays. Do not sum them with the step.

`measure_prerender` alternates immediate and prepared runs on identical
fresh cards. Each `AHEAD` row gives paragraph count, trial, turn, whether
preparation ran, time to the display call, total step, idle work, slowest
idle slice (all times in microseconds), idle ticks, peak additional Rust
heap bytes during preparation and the displayed CRC. Idle work excludes
the scheduler delays. The test compares positions, turn counts and CRCs.
The benchmarks exclude panel waits, physical SD and driver allocations.

The daily firmware stages the position in the usual FAT `.new` file
after the panel asserts BUSY on a page turn. The same reader task does
the write and sync. It does not rotate the primary or backup, record a
turn or advance reading time until the display succeeds. A failed panel
can leave an unpublished scratch file. A failed stage keeps the ordinary
pending-save retry. The simulator runs the same work on the first busy
sample. The board keeps the original BUSY deadline, but a slow SD call
can delay the next poll.

On the reader, compare the same passages and type settings before and
after a change. Record at least two full refresh cycles and separate
partial and full results. Pair `X4 refresh` with the following `X4 step`
for each turn. The step covers sampled input through post-display work,
excluding key debounce. Transfer includes encoding and old-plane sync.
Panel time includes power sequencing. The preceding `X4 phases` line
splits out power-on, refresh command to BUSY completion, staging and
power-off. Staging overlaps the waveform and must not be added to it.
The trace verifier also accepts older captures without these lines.
Check image clarity, input count,
save and resume, internal memory and minimum stack alongside latency.
See [measurements](../../docs/parity.md#x4-pro-page-turn-performance).

### Hardware reference and limits

The hardware reference is FreeInk SDK revision
`564922d1cf4d66f6df3829c3ffb94c171f7d143e`. Its
`docs/xteink-x4pro-support.md`, `BoardConfig.h` XTEINK_X4_PRO profile,
`XteinkDetect.cpp`, `Uc8179Driver.{cpp,h}` and `UcVcom.cpp` supply
the pin mapping, probe timing and full monochrome profile. No SDK library
is linked. The separate bench profile uses the attributed register data
in [reader_lut.rs](firmware/src/x4_board/reader_lut.rs).

- The [GPIO bus](firmware/src/x4_board/pins.rs) uses SCLK 12, bidirectional
  data 11, CS 13, DC 18, reset 14 and BUSY_N 6. Software SPI is mode 0,
  MSB first. Identification reads FLG at `0x71` and VER at `0x70` with the
  data pin released to input. Both reset passes (1 ms then 50 ms low)
  must yield FLG `13` and VER `00 00 01 ff ff`. Other IDs, floating data
  or disagreement stop before controller initialization.
- After both probes and controller initialization, `x4-daily` hands the
  clock and data pins to [SPI2](firmware/src/x4_board/pins/spi.rs) at
  16 MHz. The driver requests DMA and sends eight 100-byte rows per
  transaction. The CPU encodes the next eight rows while the previous
  transfer runs. It waits for completion before reusing the single DMA
  slot, and drains the last white band before any other command. If
  initialization fails it tries the FIFO path before
  any transmission, sending each row in two chunks of 64 and 36 bytes
  under one chip select. Check `X4 SPI dma=true` at startup. Only one
  transaction can be pending. A timeout stops the write. Other physical
  profiles keep the software bus.
- The drive profile uses S3 stock 26120701 settings, including the SDK's
  documented `0x14` VCOM fallback after power-on. This is a fixed profile,
  with no measurement, calibration lookup, custom waveform or NVS write.
  Do not select it for a panel requiring different calibration.
- One 48,000-byte PSRAM framebuffer feeds an eight-row encoder.
  The controller addresses 800 × 600. DTM2 receives portrait columns
  0 to 479, top pixel first, followed by 120 white rows. The old plane
  is 600 white rows for a full refresh. This rotates the initial
  upside-down trial by 180°. The full-only path sends 120,000 pixel bytes.
- [Differential turns](firmware/src/x4_board/differential.rs) are opt-in
  with `x4-fast`. Full refreshes seed controller RAM. Each successful
  refresh copies the 60,000-byte new plane into the controller’s old
  plane. Only ordinary page turns use a whole-panel partial cycle. The
  next refresh after five partials is full. Startup, wake, menus and
  uncertain controller state require a full cycle. No extra framebuffer
  or custom waveform table is needed. Check for ghosting on real glass.
- The optional `x4-bench-lut` comparison profile selects FreeInk's
  stock-derived S3 B/W transition tables only for differential reader
  turns. Normal firmware builds omit the module. Both paths keep the
  explicit old-plane copy, the same voltage and the same cleanup interval.
  Compare ordinary and full turns separately, with at least five seconds
  between forward presses. Check a dense page followed by a nearly empty
  page in identical light. Inspect fine strokes, margins and white space
  before the sixth turn and after cleanup. Stop on any regression. Host
  traces cannot establish contrast, retention or a faster waveform.
- BUSY_N must go low within 50 ms of the refresh and return high within
  30 seconds. Power-on and power-off also have bounded idle waits.
  A failed transfer stops the reading loop. After a power-on attempt,
  the adapter requests power-off once if the controller is idle. If it
  remains busy, power-off is unconfirmed and no further commands are sent.
  Only a completed refresh and power-off acknowledge a page.
- The [card driver](firmware/src/x4_board/card/idf.rs) uses one-bit
  SDMMC on GPIO41/42/40. Up to four attempts cycle the active-low GPIO5
  gate, mount FAT without formatting and read sector zero into 512 bytes
  of internal DMA memory. A failed unmount stops retries. Before daily
  sleep, the reader retries failed position and typography saves for the
  displayed book, checks its selection and saves changed light levels.
  A failed checkpoint leaves the reader awake with a warning.
- The [touch driver](firmware/src/x4_board/touch.rs) checks the GT911 ID
  before polling. Each poll reads status, at most one point and clears
  the ready report before dispatch. Mixed contacts cancel. Physical keys
  take priority. After each daily refresh the driver checks one status
  byte and clears any stale report. An interrupted contact cannot become
  a tap on the next screen. If a read or acknowledgement fails, keep
  the shared bus open. Retry after 20 ms, doubling the delay up to two
  seconds. Verify the GT911 at its original address and drain a pending
  report before accepting input. Page keys remain available during retries.
- [Frontlight](firmware/src/x4_board/power.rs) channels on GPIO8 and
  GPIO9 share one 10-bit brightness budget at 25 kHz. Power on GPIO3 is
  the only active-low EXT1 wake source. Keep the RTC pull-up powered.
  The daily firmware drives the GPIO1 battery latch high before probing
  peripherals and holds it through sleep. Separate holds keep touch and
  card gates inactive and panel reset high. A deep-sleep reset with
  EXT1 mask `0x8` logs `power_wake=true`. A cold boot cannot prove wake.
  The shared touch bus reads the CW2017
  gauge and checks charge status on GPIO21 when settings open.
- Active-low page keys use pull-ups on GPIO0 (previous) and GPIO7 (next).
  GPIO0 is a boot strap. Keep it released during reset. The daily
  [key worker](firmware/src/x4_board/daily/input.rs) samples every 10 ms,
  including during a redraw, and retains one pending action for up to
  three seconds. Further presses can be dropped. Changing screens cancels
  pending page keys. If the worker cannot start, foreground sampling
  can still miss presses during refresh. Wait for refresh before tapping
  the screen. Touch contacts during redraw are discarded.

The host tests cover signature mismatches, row orientation, padding,
timeouts with a stalled clock, cleanup and rejected turns. See the
[physical observations](../../docs/parity.md#x4-pro-evidence) for the
limits of current device testing.

<a name="waveshare-full-refresh"></a>

## Full refresh on the Waveshare ESP32-S3-ePaper-3.97

This board uses the SSD1677 display controller and AXP2101 power management chip.
Confirm the [board pinout](https://docs.waveshare.com/ESP32-S3-ePaper-3.97)
and the development flash layout above. The X4 Pro requires its own board
adapter. Do not use this image on it.

| Interface | Configuration |
| --- | --- |
| SPI2 | 4 MHz, mode 0, SCK 11, MOSI 12, CS 10 active low |
| Control | D/C 9, RESET 46 active low, BUSY 3 active high |
| I²C0 | SDA 41, SCL 42, 100 kHz, AXP2101 at 0x34, ALDO3 at 3.3 V |
| Side keys | Up 4, Middle 5, Down 6, active low with internal pull-ups |
| SDMMC slot 1 | 4-bit, 20 MHz, CLK 16, CMD 17, D0 15, D1 7, D2 8, D3 18 |

### Read from microSD

1. Copy DRM-free reflowable EPUBs into `/Books` on a FAT32 card. If that
   directory is absent, the firmware checks the root instead. It skips
   hidden files and subdirectories. EPUB extensions are case insensitive.
2. With the board powered off, insert the card and start the normal
   `waveshare` build. It reopens the last selected book by ID, even after
   a rename. If the book is gone, it opens the first readable EPUB in
   directory order. If the card cannot mount or no book opens, the
   bundled sample starts on page one. The firmware never formats the card.
   Power off before removing or replacing it. Hot swapping and exFAT are
   unsupported.
3. Hold Middle while reading to open the library on the current book.
   Use Up and Down to move the highlight across rows and pages. Tap
   Middle to open the selection, or hold Middle to return to your page.
   An arrow beside the page number means there are more files below.
4. To check resume, use two different EPUBs from the card. In the first
   book, turn several pages, apply a new type size and wait for
   `TYPE Reflow` on UART. Open the second book from the library, turn
   several pages and apply a different size. Note each passage and the
   `size` value reported by `TYPE Reflow`.
5. Reset the board. Verify that it reopens the second book at its saved
   passage and that `READER ready` reports its size. Open the library and
   check that the first book shows **Resume**. Select it and verify that
   it restores its own passage and size. The `LIBRARY Closed` line reports
   the size of the selected book.
6. With the board off, rename the first EPUB on the card and put a
   different EPUB at its old name. Restart and check that the renamed
   book opens with its original passage and size.
7. Highlight the second book in the library. Hold Up and Down together
   for about 0.8 s, release both and tap Middle to choose **Favourite**.
   Repeat the hold, press Down once and tap Middle for **Mark finished**.
   Check for **Fav · Done** on the second book. Restart and verify that
   the first book still opens at the same passage. In the library, check
   both marks on the second book, then undo each separately.

The library reads up to five files at a time in directory order. Marks
are stored on the card by book ID and follow copies and renames. They
take priority over **Reading** for the current book and **Resume** for
another book with a saved position. The browser loads marks and resume
indicators for the visible page and reuses them while the highlight moves.
Opening the book checks the saved passage against its text. A stale
position opens the first page.

The library groups copies on the same page. Copies on different pages can
appear separately and share progress by book ID. Files with unreadable
metadata show **Unavailable**. A failed open leaves you in the library
with the previous book still available. Close and reopen the library to rescan.

The firmware reserves `/Sinopia` on the card. Once a book is displayed,
the firmware saves its 16-digit hexadecimal book ID in `last.id` using
the FAT backup scheme below, then updates the filename hint in `last.txt`.
Startup compares the hint only against filenames found in the book
directory. If the ID differs or the name is missing, startup can inspect
every EPUB package, one at a time, to find the same book. It skips chapter
layout and progress reads for mismatches. If neither `last.id` nor
`last.bak` is valid, older cards can still resume by filename.

For each book, `<book-id>.position` stores the chapter and
normalized byte offset, and `sizes/<book-id>.txt` stores the applied font
size. Both records follow the book ID when you rename the EPUB.

The firmware tries the book's size record first, then its `.bak` if the
record is missing or malformed. If neither yields a valid size, it tries
the legacy card-wide `/Sinopia/size.txt` and its backup, then uses 24 px.
After the display acknowledges a typography change, the firmware saves the
size first, then passes the applied settings and book ID to the shared
[typography store](../../crates/sinopia-device/src/typography.rs) under
`/Sinopia`. If the saved layout cannot fit, the reader retries the same
chapter in Liberation Serif at the recovered size before restoring the
passage. The FAT adapter syncs a `.new` record before rotating the
previous record to `.bak`. Leave these files together. If a write fails,
the firmware logs the error and you can keep reading. The bundled sample
starts each boot at 24 px and keeps any size changes for that session only.

The [slot driver](firmware/src/sdmmc.rs) follows the
[Waveshare SDMMC example](https://github.com/waveshareteam/ESP32-S3-ePaper-3.97/blob/main/examples/esp-idf/08_ESP32-S3_e-Paper-3.97/components/sdcard_bsp/sdcard_bsp.c)
and uses [ESP-IDF FatFs](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-reference/storage/fatfs.html)
with long UTF-8 names. The [reading session](src/sdcard.rs) streams from
a seekable file. The [library browser](src/sdcard/library.rs) releases its
rows and directory cursor when you return to reading.

### Stage a book from a Tailscale shelf

Use a computer already connected to the tailnet. It handles enrollment,
MagicDNS, HTTPS and any account credentials. The Waveshare firmware has
no Tailscale client, OPDS downloader or background sync. Reading and
resume work with the computer disconnected. These instructions cover the
Waveshare SD adapter. Native X4 Pro hardware support remains separate.

1. Create an empty staging directory on the computer. From the repository
   root, replace the example hostname with the private shelf's full HTTPS
   MagicDNS name and supply the existing directory.

   ```sh
   cargo run --locked -p sinopia --no-default-features --features networking -- \
     --tailscale-device https://books.example.ts.net/opds.xml /path/to/staging
   ```

2. Select one book and enter a new filename ending in `.epub`. Wait for
   the [device import checks](../../docs/networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader)
   and the successful import message. Quit the catalog. The file stays
   on the computer until you copy it.
3. Power off the board and mount the FAT32 card on the computer. Copy
   only the completed EPUB into `/Books` under an unused temporary name
   such as `0001.epub.part`. Verify that the copy matches the download,
   then rename it to an unused name such as `0001.epub`. The library skips
   `.part` files. Retry an interrupted copy before renaming. Keep account
   files, Tailscale keys, host settings and the rest of the staging folder
   off the card. Leave the card's `/Sinopia` state intact.
4. Eject the card safely, insert it with power off and start the reader.
   If another book opens, hold Middle and select the new book. Turn a
   page and restart to check the saved passage.

For a host-only check, download the repository's unmodified *The Tide
Clock* through the catalog and supply the completed file directly.

```sh
python3 platforms/esp32/verify_tailnet.py /path/to/staging/0001.epub
```

The [SD simulator test](tests/waveshare/tailnet.rs) copies the supplied
bytes to a disposable card, checks an interrupted transfer and compares
the finished file byte for byte with the fixture. It checks the SD path,
both display planes, button turns, restart and the files left on the card.
It runs offline and leaves the download untouched. It does not verify
tailnet access, physical card I/O or other EPUBs.

### Review KOSync or BookOrbit progress on a computer

The computer handles the service connection, credentials and review.
The Waveshare reader stays offline and reads its usual position file
when it next opens the book. This workflow requires the desktop
[sync example](../desktop/examples/sync/main.rs) with host review support.

1. The review needs an existing `<BookId>.position`. Hold Middle to
   open the library and highlight the EPUB. Hold Up and Down together
   for about 0.8 s, release both, press Down seven times and tap Middle
   for **Sync info**. Note the book ID, zero-based chapter and normalized
   UTF-8 byte offset. Tap Middle to return to the same library row.
   If there is no save, open the book and turn a page to create one.
   Wait for the refresh and save, then power off before removing the card.
2. Mount the card on the computer. Close any other reader using this save
   and keep the board off until the review is complete. Use the exact EPUB
   from the card and the card's `Sinopia` directory as `STATE_DIR`.
   Leave the position, backup and staging files together.
3. From the repository root, use the following command format. Replace
   `SERVICE` with `kosync` or `bookorbit` and `ORIGIN` with the service's
   HTTPS origin. Supply credentials only on the computer. Keep `--fat`
   for the SD card. The optional `MAP` is a client-verified passage map
   for this EPUB. Omit the brackets when supplying it.

   ```sh
   cargo run -p sinopia --no-default-features --features networking --example sync -- \
     SERVICE ORIGIN EPUB STATE_DIR [MAP] --fat
   ```

   For a sync service on the tailnet, put `--tailscale` before `kosync`
   or `bookorbit`. Use the sync service's bare HTTPS origin and its own
   credentials. The private shelf only serves books and reader assets.
   Follow the [host review guide](../../docs/sync.md) for authentication
   and verified maps. This example compares positions without a map.

   ```sh
   cargo run --locked -p sinopia --no-default-features --features networking --example sync -- \
     --tailscale kosync https://sync.example.ts.net \
     /Volumes/CARD/Books/0001.epub /Volumes/CARD/Sinopia --fat
   ```

4. Compare the passages before accepting a change. Keep local progress
   if the pointer is unknown, the match is ambiguous or only a percentage
   is available. A verified mapping is required to transfer a passage.
5. Finish the review, safely eject the card and reinsert it with the
   board off. Restart and open the same EPUB. Check the passage before
   turning a page. A transferred byte can fall inside the displayed page.
   The next successful turn replaces it with the new page's anchor.

**Sync info** reads the highlighted book's local save. It can recover a
missing or malformed primary from `.bak` and ignores unpublished `.new`
files. It leaves the files untouched. Opening the book validates the
passage against the text.

The [offline tests](tests/waveshare/sync.rs) exercise the buttons, FAT
write and restart with a temporary card directory and a simulated display.
They check the exact passage, backup, font settings and turn count without
contacting either service. Run them from the repository root with
`cargo test --locked --offline -p sinopia-esp32 --features sdcard --test waveshare sync::`.

### Read with the side buttons

| Gesture | Reading | Aa on microSD | Library |
| --- | --- | --- | --- |
| Up | Previous page | Decrease or previous font | Previous row |
| Down | Next page | Increase or next font | Next row |
| Tap Middle | Open Aa | Apply | Open selection |
| Hold Middle for about 0.8 s | Open library | Cancel | Return to reading |
| Hold Up and Down together for about 0.8 s | Open reading tools | Next field | Book actions |

In **Book actions**, use Up and Down to move and tap Middle to select.
Changing either mark returns to the library. Choose **Statistics** to
inspect the highlighted book. Hold Middle or repeat the Up and Down
gesture to dismiss the menu or details. You can manage a book without
opening it. Hold Middle again from the library to resume reading at the
same passage with your settings intact.

To find another book, choose **Next favourite**, **Next finished** or
**Next unfinished**. If no match appears in the next five files, tap
Middle on **Continue** to check the next window. The search wraps once.
Hold Middle to cancel without moving the highlight.

For saved reading totals across the card, open **Book actions**, press
Down six times to highlight **All books** and tap Middle. Each tap checks
up to 16 entries in `/Sinopia/statistics/`. If **Continue** appears, tap
Middle again to scan the next batch. Hold Middle or hold Up and Down
together to cancel and return to the same library row. Tap Middle on the
completed summary or an error to dismiss it.

**All books** counts saved history once per book ID, even after a rename.
It shows sessions, turns and active time without assigning calendar dates.
Unsaved activity and the bundled sample are excluded. The scan keeps a
directory cursor and running totals alongside the five-file shelf, reuses
the reading framebuffer and waits for input between batches.

For a card book, tap Middle to open **Aa** on **Size** (12–64 px).
Hold Up and Down together, then release both, to move through **Font**,
**Margins**, **Line gap** and back to **Size**. Choose Liberation Serif
(the default) or Liberation Sans. Margins and line gap scale with size
until you adjust either value. The bundled sample retains its size-only
menu for calibration.

Tap Middle on any field to apply the entire draft. Hold Middle to discard
it. A hold fires once, without a tap on release. If the text does not fit,
reduce the size or margins and apply again. Changing the layout keeps
the same passage visible. Only a successful page turn moves the saved
position.

To check the controls, turn a page, open Aa, cycle to Font, select Sans
and increase Line gap. Apply and note the `TYPE Reflow` checksum. Open
Aa again, change the draft and cancel. Check that `TYPE Closed` restores
that checksum and that Statistics still shows the same turn count.

BOOT remains unused. The [pin assignments and polarity](https://github.com/waveshareteam/ESP32-S3-ePaper-3.97/blob/main/examples/esp-idf/08_ESP32-S3_e-Paper-3.97/components/button_bsp/button_bsp.c)
follow Waveshare's board example.

Release all keys after boot and between presses. Four consecutive samples
10 ms apart confirm each press and release. Holding a key does not repeat.
Up and Down act on release, so either key can start the tools gesture.
Releasing the pair one key at a time never turns a page. Short chords
and combinations with Middle are ignored until all keys are released.
One extra tap can wait during a refresh. Further taps while that slot is
full are ignored. The first and last pages stay put at the book edges.

To check the sample without a card, wait for `READER ready` at 115200 baud. Press Up once,
then Down six times, waiting for each refresh. The sample has three chapters
of two pages each. Expect an initial `EDGE Previous`, five `TURN Next` lines
and a final `EDGE Next`. Press Up five times to return to the opening page.
Each `TURN` reports one-based chapter and chapter-local page, elapsed time
including refresh, and framebuffer CRC-32. An `EDGE` must cause no flash.

### Reading tools

Hold Up and Down together while reading, then release both. Tap Middle
for **Statistics**, or press Down once and tap Middle for **Dictionary**.
For card books with references, press Down twice for **Notes & links**.
Use Up and Down in the list or longer notes. Tap Middle to select a link,
or hold Middle to dismiss. After a jump, **Return to passage** appears
in the tools menu. **Back** remains the last row. Hold Middle to close
tools, including during dictionary validation.

In **Statistics**, Down shows the current session's turns and active
time alongside the average session time for this book. Up returns to
book totals. Tap Middle or hold Middle on either screen to resume reading.

The [tools controller](../../crates/sinopia-device/src/lib.rs) uses the
card's `/Sinopia` directory for a card book. It saves per-book totals in
`/Sinopia/statistics/`. The bundled sample keeps only session totals.

### Offline dictionaries on microSD

On X4 Pro, open [USB Drive](../../docs/usb.md#usb-drive). For a card
reader, power off before removing the card. Copy a StarDict folder such
as `GCIDE` to `/Sinopia/Dictionaries/`. Inside that folder, keep the
matching `.ifo`, `.idx`, `.dict` or `.dict.dz`, and optional `.syn` files.
Unpack the outer archive first. The reader supports StarDict 2.4.2 and
3.0.0 with 32-bit offsets, plain text or HTML and DictZip compression.

The reader discovers files directly in `Dictionaries` and one directory
below. It checks at most 128 entries total and up to eight subfolders,
skipping hidden names. Four sets fit. Existing numbered sets keep their
slots, and named sets fill the remaining positions in path order.
For example, the older layout with two sets still works.

```text
/Sinopia/dictionary.ifo    /Sinopia/dictionary.idx    /Sinopia/dictionary.dict
/Sinopia/dictionary2.ifo   /Sinopia/dictionary2.idx   /Sinopia/dictionary2.dict
```

To try the two [sample dictionaries](../../tools/dictionaries/README.md),
run `python3 tools/dictionaries/sample.py target/tide-dictionaries` from
the repository root with a fresh output directory. Copy the six files
into empty slots as shown above. Open *The Tide Clock* from the card and
compare **Harbour** in **Dictionary 1** and **Dictionary 2**.

Eject the drive safely and open a book from the card. On X4 Pro, hold
a word and tap **Define**. Lookups stay local. For button navigation
on Waveshare, follow these steps.

1. Hold Up and Down together, release both, then press Down once and
   tap Middle for **Dictionary**. A single installed set opens directly.
   With both sets above installed, press Down once more and tap Middle
   to choose the second. Hold Middle to cancel while the index is checked.
2. Use Up and Down to move between words on the page. Tap Middle to
   look up the underlined word. Up and Down page through long definitions.
3. Tap Middle on a definition to return to the same word. Move to the
   next word and tap Middle for a second lookup. Hold Middle to close
   from either the selection or the definition and resume reading.

The first lookup validates up to 64 records per step. Intermediate
steps cause no redraw. Each index allows 250,000 records in 8 MiB.
Definitions are limited to 128 KiB before formatting. Dismissal closes
all dictionary files and can retain one set of sparse checkpoints.
For multi-step sets, the reader also tries to save up to 64 KiB plus
a header in `/Sinopia/word-index-N.bin`. A failed cache write leaves
lookup available. The cache uses file stamps and samples from each
index. On FAT, if you replace files while preserving their names, sizes
and timestamps, remove the matching cache file before ejecting.

To benchmark a local GCIDE installation on the host, set
`SINOPIA_GCIDE` to the absolute path of the folder containing
`stardict.ifo`, `stardict.idx`, `stardict.dict.dz` and `stardict.syn`.
Run `cargo test --locked --release -p sinopia-esp32 --features catalog --test x4_dictionary bench::gcide -- --ignored --nocapture`.
The test copies these files to a disposable card and times page turns
and Define through frame presentation. Heap measurements start before
selection. They exclude earlier allocations, stack and OS buffers. Host
timings exclude hardware scheduling, physical SD and panel refresh.

To verify, turn once and note the `TURN` checksum. Open Statistics, return
to reading, then try Dictionary and return again. Each `TOOLS Closed`
checksum should match that page. Check that the count stays unchanged
until another successful turn. Time in tools, Aa and the library is
excluded from reading time.

Run the [SD button tests](tests/waveshare/dictionary.rs) offline with
`cargo test --locked --offline -p sinopia-esp32 --features sdcard --test waveshare dictionary::`.
The host uses temporary sets and a separate reference frame to check the
definitions, including `ÉCOLE` → `école` and `Reader’s` → `reader's`.

### Panel and firmware

The [driver](src/waveshare.rs) follows the [Waveshare full-refresh sequence](https://github.com/waveshareteam/Waveshare-ESP32-components/blob/c98841fb730c1b9e50f86391d149c872541d0919/display/epaper/epaper_3in97/epaper_3in97.c)
and the board's [power configuration](https://github.com/waveshareteam/ESP32-S3-ePaper-3.97/blob/main/examples/esp-idf/08_ESP32-S3_e-Paper-3.97/components/axpPower/axp_prot.cpp).
It checks the PMIC ID before changing ALDO3. It uses one 48,000-byte
PSRAM frame, 480 rows of 100 bytes each. The SPI FIFO takes at most 64
bytes per blocking write. Both black/white and reference planes receive
the same bytes. The panel enters deep sleep after each full update and
the driver disables its rail. The last image should remain visible.

From `platforms/esp32/firmware` with the ESP environment loaded, build the
board image. Use `--features waveshare,dump-frame` in place of
`--features waveshare` to run the two calibration cards before reading
and dump all three startup frames over UART. This build bypasses microSD.
The [development partition table](firmware/waveshare.csv) keeps the factory
app at `0x10000` and gives it 3 MiB for the reader and both fonts. The
SDK's default 1500 KiB app slot is too small. Run the offline packaging
check after each build and stop if the image does not fit.

```sh
cargo +esp build --release --locked --features waveshare
D=target/xtensa-esp32s3-espidf/release
PY=$(echo .embuild/espressif/python_env/idf5.5_*/bin/python)
"$PY" package_waveshare.py
```

**The following command overwrites the bootloader, partition table and
factory app.** Use it only on a backed-up Waveshare ESP32-S3-ePaper-3.97 with
confirmed recovery access and the matching 16 MiB layout. Set `PORT` to its
serial device. Keep the three binaries from the same build together.

```sh
"$PY" -m esptool --chip esp32s3 --port "${PORT:?Set PORT to the Waveshare device}" write_flash \
  0x0 "$D/bootloader.bin" 0x8000 "$D/waveshare-partitions.bin" 0x10000 "$D/waveshare-app.bin"
```

### Optional calibration capture

With `dump-frame`, monitor UART0 at 115200 baud and reset the board. Each card stays up for
five seconds after refresh. A full serial dump adds time before each update.

| Order | CRC-32 | Inspect on glass |
| --- | --- | --- |
| Resolution | `8e7eed4b` | Complete perimeter, black-to-white ramp, vertical lines, horizontal lines and checkerboards at 1, 2, 4 and 8 px |
| Cover | `d4817a03` | Upright artwork and legible wordmark without mirroring |
| Page | `7bd33bc4` | “The Harbour Bell” at upper left, dark text on white, no residual pattern or clipping |

`DISPLAY` records separate rendering and presentation times. Presentation
includes power, reset, both plane writes, the waveform and shutdown. A
missing BUSY assertion within 100 ms or a high signal lasting 10 seconds
fails the run. Check the rail, wiring and board version before retrying.
The startup capture ends with `SINOPIA PASS crc32=7bd33bc4`, then button
navigation begins. Later turns print checksums only. Check a raw
single-boot dump from the repository root with
`python3 platforms/esp32/verify.py --log waveshare-uart.log`.

Run `cargo test --locked -p sinopia-esp32 --features sdcard` with Python 3
available to test library paging, book actions and marks after restart,
book switching, progress and size recovery, button debounce,
forward and backward navigation, frame checksums and refresh counts with
a recording bus. Tests also cover missing BUSY, stuck BUSY and SPI failures.

The same command runs the pick-up-where-you-left-off scenario in CI. It
drives the real button sampler, shelf, SD-backed session and panel driver
with a temporary card directory and a recording bus. After a power cycle
and rename, it selects the EPUB from the shelf and checks the saved size,
exact passage anchor and pixels sent to both display planes.

To run just the [All books checks](tests/waveshare/overview.rs), use
`cargo test --locked --offline -p sinopia-esp32 --features sdcard --test waveshare all_books`.
They compare the highlighted book's statistics with the card totals after
turning a page in a different book. They also exercise restart after a
rename, both cancellation gestures and an unreadable statistics directory.

[ESP32-S3 QEMU](https://github.com/espressif/esp-toolchain-docs/blob/main/qemu/README.md)
lacks SDMMC, the PMIC and the panel. The hardware build should fall back
to the sample and stop at the AXP2101 read there. Check card I/O, glass
orientation, ghosting and refresh timing on a physical board.

## Read the memory measurements

[ESP-IDF's allocator](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-guides/external-ram.html)
prefers PSRAM for allocations above 4 KiB, with 32 KiB reserved for
internal allocations. The firmware checks the actual frame address and
fails if placement falls back to internal RAM.

Each `MEM` line reports bytes for one 8-bit-capable heap. `free` is the
current free space, `largest` is the largest available block and `min_free`
tracks the [local low-water mark](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-reference/system/heap_debug.html)
since the monitor started. Subtract the final `min_free` from baseline
`free` separately for each pool. These minima can occur at different times
and include system activity. `stack_min_free` is the main task's lifetime
minimum unused stack, repeated for both pools. The interactive build
requests a separate 6 KiB stack for input. Compare the `buttons` and
`turned` checkpoints with `menu`, `reflow` and `library` while the book stays
open. For a browser-only regression check on the host, run the
[memory benchmark](../../docs/architecture.md#memory-regression-checks).

| Headless release in QEMU with frame dump | Baseline free | Minimum free | After release |
| --- | ---: | ---: | ---: |
| Internal heap | 356,399 B | 348,363 B | 356,399 B |
| PSRAM heap | 8,386,128 B | 8,293,960 B | 8,386,128 B |

The 48,000-byte frame reduced free PSRAM by 48,132 bytes including
allocator overhead. The 32 KiB main task stack had 17,184 bytes remaining
at its low point. These measurements cover one sample page in emulation.
Repeat on hardware with real books, chapter changes, SD I/O and display
transfers before setting production limits.
