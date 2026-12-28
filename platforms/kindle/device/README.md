# Try Sinopia on a Paperwhite

This experimental foreground reader uses the same EPUB shelf, progress,
typography, statistics and tools as the [host simulator](../README.md).
The build and launch tests run on a computer. No physical Kindle, firmware
version or launcher combination has been qualified yet.

## Paperwhite 5 with KMC and KOReader

For an 11th-generation Paperwhite already running KOReader in no-framework
mode, build the Sinopia scriptlets from the repository root with Clang
available. The connected build uses rustls and cross-compiles ring with
the Rust toolchain's LLVM archiver.

```sh
rustup target add armv7-unknown-linux-musleabihf
rustup component add llvm-tools
python3 -B platforms/kindle/device/build_pw5.py
```

The result is `target/Sinopia-PW5.zip`. An optional output argument selects
a different, unused path. Follow the [copy, check and recovery steps](PW5.md).
No KUAL entry or KPM registration is required. **Sinopia Check** runs the ARM
reader's display and touch probes with the Kindle UI up. **Sinopia (no
framework)** repeats those checks, uses the same Upstart job as
[KOReader's launcher](https://github.com/koreader/koreader/blob/master/platform/kindle/koreader.sh)
and requests UI recovery on exit, including failed starts and handled signals.
The launcher leaves passcodes, system files and network configuration alone.

[KOReader builds FBInk without image support](https://github.com/koreader/koreader-base/blob/master/thirdparty/fbink/CMakeLists.txt).
The PW5 path requires its [geometry report](https://github.com/NiLuJe/FBInk/blob/master/fbink.c)
to identify a PaperWhite 5, portrait 1236 × 1648, non-inverted 8 bpp and
1236–1280 bytes per row. It writes only the visible bytes of the first
framebuffer, leaving [row padding and the second buffer](https://github.com/adiglase/alpine-kindle/blob/main/docs/COMPATIBILITY.md)
alone. It requests a full refresh with `fbink -q -f -w -s`. The reader
acknowledges only a successful helper exit. On redraw it resets the
powerd screen timeout at most once per minute. It does not disable sleep.

Each probe checks event nodes 0–31 once, retaining one candidate while
examining the next. Both probes are synchronous. Only one type B touchscreen
with portrait pixel ranges is accepted. The reader acquires exclusive input
after UI shutdown. Closing the device on exit releases it. The host test
uses regular files, synthetic gestures, fake Upstart and a simulated
1248-byte stride. It exercises both scriptlets, an interrupted stop, failed
power and refresh helpers, launch, turn, standby, wake, exit and fresh-process
resume. The framework-free host depends on `lipc-wait-event` and `lipc-set-prop`.
It follows the [Kindle powerd interface used by KOReader](https://github.com/koreader/koreader/blob/master/frontend/device/kindle/powerd.lua)
and [powerd event notifications](https://github.com/aleung27/kindle-eink-photo-frame).
Only outOfScreenSaver resumes reading. A system background wake leaves the
screen asleep. The 32-message queue includes touch, power and worker completion.
Standby retains the live page and reuses the shelf thumbnail, with 509,232
bytes for the half-resolution image and a 1,236-byte output row, excluding
font rasterization, helper processes, runtime overhead and device buffers.

## Alternative PW5 or PW6 foreground launcher

The rest of this guide covers the separate KUAL package with an externally
managed session, a full FBInk build and a configured input node.

Proceed only in an existing user-enabled environment that already provides
all of the following.

* A verified model, firmware and ABI supporting the static ARMv7 Linux
  hard-float executable below. Choose the **pw5** profile for a 1236 × 1648
  portrait screen and **pw6** for 1264 × 1680. Keep that orientation fixed.
* A trusted [FBInk CLI](https://github.com/NiLuJe/FBInk/blob/master/CLI.md)
  for that device with PNM support, a full-screen viewport, and permission
  to display images. Check its `-e` report for matching `screenWidth`,
  `screenHeight`, `viewWidth` and `viewHeight`. Sinopia invokes this
  separately installed tool. [FBInk](https://github.com/NiLuJe/FBInk)
  is GPLv3+ and is excluded from the package.
* A known, readable [type B touchscreen](https://docs.kernel.org/input/multi-touch-protocol.html)
  event node. The reader expects [32-bit little-endian evdev records](https://github.com/torvalds/linux/blob/master/include/uapi/linux/input.h)
  with realtime timestamps, a primary contact in slot zero, pixel coordinates
  in the same orientation as the display and a tracking ID of -1 at release.
  Confirm the event path on your device. There is no input discovery or
  rotation correction.
* A foreground launcher that gives the reader exclusive use of the display
  and touch input, prevents sleep during the trial and restores the normal
  UI when the child exits, including after errors. **KUAL menus alone do not
  establish exclusivity.** Do not launch over the native reader or KOReader.
  Sinopia does not grab input, manage power, stop services or change firmware.
  Have a known way to return to the normal UI before a trial.

## Build and stage locally

From the repository root, with the locked Cargo dependencies available:

```sh
rustup target add armv7-unknown-linux-musleabihf
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=rust-lld \
  cargo build --locked --offline --release -p sinopia-kindle \
  --features filesystem --example kindle_device --target armv7-unknown-linux-musleabihf
```

For an existing [KUAL-compatible launcher](https://wiki.mobileread.com/wiki/KUAL_What%27s_New),
set `FBINK`, `TOUCH` and `RUNNER` to the verified absolute paths on the reader.
The runner is your existing foreground wrapper. It receives the executable
and its arguments, waits for it to exit and returns its status. Use
`--isolated` in place of `--runner "$RUNNER"` **only** when the launcher
itself already provides all the foreground guarantees above.

```sh
binary=target/armv7-unknown-linux-musleabihf/release/examples/kindle_device
python3 platforms/kindle/device/stage.py "$binary" target/paperwhite pw5 \
  --fbink "$FBINK" --input "$TOUCH" --runner "$RUNNER"
```

Choose `pw6` for the other profile. The staging script checks the ELF header,
requires a new local output directory and packages the reader, launch files,
licenses, and empty `books` and `state` folders. It performs no installation.
The reader can also run directly inside a compatible foreground session
with arguments `kindle_device PROFILE BOOKS STATE FBINK INPUT`.

For a separate trial, back up existing data, inspect the generated
`launch.sh` and put one DRM-free EPUB in `target/paperwhite/extensions/sinopia/books`.
Use a fresh `extensions/sinopia` directory on the reader. Keep KOReader and
its settings separate. Launch **Read with Sinopia**. Use one instance per
state directory. If an abrupt stop leaves an empty `.running` directory,
confirm that the reader has stopped before removing that lock.

## Read and return

* Tap a cover or shelf row to open a book. Hold it for actions. **Exit**
  closes Sinopia. See the [touch guide](PW5.md#read-and-exit) for Home,
  Settings, the reading toolbar and activity calendar.
* Tap **Contents** to jump and **Highlight** to mark a range by tapping its
  first and last words on this page. Choose **Save** or **Cancel**.
* Tap the right or left third to turn. Tap the center for Aa and the top
  center for Tools. Swipe up on a page for saved passages. From there you
  can toggle a bookmark or visit a bookmark or highlight.
  Hold a saved passage and confirm **Remove highlight** or **Remove
  bookmark** to delete it on this reader. In the button simulator,
  highlight the row and press Right to open the same confirmation.
* Tap a footnote or internal link to preview it. For a small marker, tap
  the top center for **Reading tools → Notes & links**. Swipe to page
  through a long note. **Go to** follows an available reading destination.
  Use **Reading tools → Return to passage** to return to your saved place.
* **Swipe down from the top edge** to go back. Start in the top tenth and
  travel at least a quarter of the screen. Repeat to dismiss panels, retrace
  explicit jumps, return to the shelf and exit. The reader also exits after three minutes without
  a recognized gesture.
* Close the reader before copying state for Desktop. Use the
  `extensions/sinopia/state` directory. Preserve the original EPUB bytes
  so both readers use the same book ID.

Check portrait orientation, full-frame edges, grayscale polarity and
refresh completion on the shelf first. Turn a page, return, then reopen
and confirm the saved passage. Check normal UI recovery and subsequent
KOReader startup. Measure memory and refresh latency on the actual device.
Avoid suspend and USB storage access during reading.

## What the host check covers

Run `python3 -B platforms/kindle/verify_device.py` from the repository root.
On both profiles the test substitutes a host binary in a disposable package
and replays synthetic touch records through the generated launcher. It
checks wrong geometry, truncated input, lost events, stale and simultaneous
contacts, failed display, acknowledged turns, a footnote tap and dismissal in a page-turn zone,
desktop pixel equality, exit
and fresh-process resume. The ARM binary and actual KUAL and FBInk programs
are outside this test.

The host streams one Gray8 PGM from the reader's retained frame to FBInk
over stdin. It asks for a flashing refresh and waits for the CLI to exit
successfully before acknowledging presentation. This cannot independently
detect a panel failure the CLI does not report. A helper timeout is 15 seconds.
The probe accepts at most 4095 bytes. Input queues up to 32 records of 16
bytes each, tracks up to 32 slots in a bit mask and cancels multi-touch and
contacts started before a completed refresh. Lost evdev events end the run.
The [frame sizes and library limits](../README.md#storage-and-limits)
exclude worker stacks, kernel pipes, the external decoder and framebuffer.
