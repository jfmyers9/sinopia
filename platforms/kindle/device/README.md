# Try Sinopia on a Paperwhite

This experimental foreground reader uses the same EPUB shelf, progress,
typography, statistics and tools as the [host simulator](../README.md).
The build and launch tests run on a computer. No physical Kindle, firmware
version or launcher combination has been qualified yet.

## Check compatibility first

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

* Tap a shelf row to open a book. Hold a row for actions.
* Tap the right or left third to turn. Tap the center for Aa and the top
  center for Tools. Swipe up on a page for saved passages. From there you
  can toggle a bookmark or visit a bookmark or imported highlight.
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
