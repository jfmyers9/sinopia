# Headless Paperwhite adapter

Run from the repository root with the locked dependencies available locally.

```sh
cargo test --locked -p sinopia-kindle
cargo test --locked -p sinopia-kindle --features filesystem
python3 platforms/kindle/verify.py
```

The verifier runs the [paperwhite example](examples/paperwhite.rs) offline
with *The Tide Clock* and desktop's Liberation Serif. It compares open,
next page and Aa +1 px against desktop PGM exports at matching settings,
checks that the Aa draft changed the display, then checks that reopening
with the same in-memory saves reproduces the applied frame exactly. For
Mono1 it unpacks rows independently and checks white padding. Desktop
caching is disabled. The example writes six raw frames to stdout.

The same verifier runs the library simulator over stdin on both Paperwhite
profiles. It opens a book, turns to a passage inside a chapter, enlarges the
type, returns to the shelf and quits. It renames the EPUB, puts a different
book at the old name, and launches a fresh process with the same state.
Reopening the renamed EPUB must preserve the exact passage anchor and match
the reflowed desktop reference pixel for pixel. Desktop CI runs the verifier
on Linux and macOS.

| Desktop preset | Pixels | Initial size | Gray8 bytes | Mono1 bytes |
| --- | --- | --- | --- | --- |
| pw5 | 1236 × 1648 | 42 px | 2,036,928 | 255,440 |
| pw6 | 1264 × 1680 | 44 px | 2,123,520 | 265,440 |

## Try the directory library

Use a dedicated, writable state directory. The example overwrites
`screen.pgm` there on every refresh. From the repository root, open the
bundled book, turn, increase size, apply and return to the shelf.

```sh
state=$(mktemp -d)
printf '%s\n' select right menu right select back back |
  cargo run --locked -p sinopia-kindle --features filesystem --example kindle_library -- pw5 examples "$state"
printf '%s\n' select |
  cargo run --locked -p sinopia-kindle --features filesystem --example kindle_library -- pw5 examples "$state"
```

The second run leaves the resumed page in `$state/screen.pgm`. Replace
`pw5` with `pw6` or `examples` with a local EPUB directory. For interactive
use, omit the pipe and enter one lowercase command per line. On the shelf,
`up`/`down` or `left`/`right` move focus, `select` opens and `back` exits.
In a book, `back` dismisses Aa first, then returns to the shelf. EOF stops
on the current frame. Restart to rescan after renames.

The optional `filesystem` feature uses the shared five-file EPUB shelf in
native directory order. It skips hidden files and subdirectories, groups
copies within a window and checks identity again on open. A window change
reads metadata for up to five EPUBs under embedded limits. A backward step
can revisit names from the start, and filtering can walk the whole directory.
Opening tries up to five copies under the caller's EPUB limits. Cancellation
is between commands. The reader and shelf share one frame.

`FileHost` keys both records by publication ID. The shelf marks existing
positions as Saved. Positions use `FileProgressStore`, and size records in
`sizes/` use the shared single-writer backup scheme. Use one process per
state directory. A display or save error ends the run. The filesystem tests
use Python 3's standard library to repack a second local fixture.

## Host contract

`Profile::run` takes a random-access EPUB, font, reader limits, synchronous
`Display`, `Host` implementing `ProgressStore`, and an iterator of shared
`Command` values. Left/right navigate or change size. Menu or Select opens
Aa. Up/down move focus and Select applies or cancels. Back dismisses Aa,
then exits from reading. End of input also exits. The caller retains the
display and store and can timestamp events.

A successful presentation precedes events and saves. Only a turn saves the
anchor and only a changed Apply saves size. Both use the current publication
ID. Legacy migration and durable storage belong to the host. Errors stop
input. Once opened, the session reports Close at the last displayed anchor
even on failure. A failed write may leave that page unsaved.

The adapter reuses one fallibly allocated frame. The table covers pixel
payload only. Budget EPUB windows, layout and glyph scratch space, fonts,
allocator overhead, transfer buffers and the verifier's captured frames
separately. EPUB limits apply independently. There is no background index.
The caller can stop between commands. Restore, reflow and backward turns
can paginate through a chapter synchronously, and turns can skip empty
spine items. I/O and rendering have no time bound.

## Before real hardware

These are simulator presets. This crate includes no device drivers, launcher,
firmware or installation steps. Before any separate device trial, identify
the model, firmware, ABI, available permissions and supported launch and
recovery paths. Confirm actual dimensions, orientation, stride, polarity,
refresh completion and input mapping. Review display backend licensing and
packaging. Plan an isolated launch alongside KOReader, verify clean return
and normal KOReader startup, and measure memory and refresh latency on the
device. See the [hardware plan](../../docs/architecture.md#next-hardware-tests).
