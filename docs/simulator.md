# Try a device on your desktop

From the repository root, start the portrait reader with *The Tide Clock*.

```sh
cargo run --locked -p sinopia --example simulator -- --device x4-pro
```

Press **Down** to reach *The Green Buoy*. Press **Enter**, **Down**,
**Enter** to increase type size. Quit with **Q** and run the same command
again. The passage and size should be unchanged. For a slower display,
add `--delay-ms 350` (0–5000 ms). Resizing the window scales the panel.

**BookOrbit** on the toolbar (or **C**) opens [in-app setup](bookorbit.md).
Type a server address or use **Tools** (**Menu** on Kindle) for on-screen
keys. **Enter** accepts a field and **Esc** cancels. While typing, C, M
and Q enter letters. Choose **Done** to browse OPDS or review KOReader
progress. Try the [disposable catalog](bookorbit.md#try-it-without-an-account)
if you have no server.

The standard build includes networking and starts offline. The script key
is `connect`. For a build without the host HTTP client, run
`cargo run --locked -p sinopia --no-default-features --features window --example simulator`.

## Choose a profile

| `--device` | Panel | Start | Turn | Typography | Reading tools |
| --- | --- | --- | --- | --- | --- |
| `x4-pro` (default) | 480 × 800 Mono1 | Page | ↑ / ↓ | Enter | M |
| `waveshare` | 800 × 480 Mono1 | Page | ↑ / ↓ | Enter | M |
| `pw5` | 1236 × 1648 Gray8 | Shelf, Enter opens | ← / → | M | ↑ |
| `pw6` | 1264 × 1680 Gray8 | Shelf, Enter opens | ← / → | M | ↑ |

Use the toolbar or keyboard. **Enter** selects, **Esc** goes back or
opens the shelf from a page, **M** opens shelf actions and **Q** quits.
On SD, **Enter**, **Esc** and **M** stand for Middle, holding Middle
and holding Up + Down. In Aa, **M** cycles fields. On Kindle, use ↑ / ↓
to choose a field and ← / → to adjust it. From the Kindle shelf, **Esc**
exits. The X4 Pro profile borrows the Waveshare button scheme. Its panel
dimensions are a design target. There is no X4 Pro board driver here.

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
# With a window server, also exercise native presentation and restart.
SINOPIA_TEST_WINDOW=1 python3 -B tests/conformance/simulator.py -v Simulator.test_window
```

See the [parity tracker](parity.md) for the independent expectations and
[Linux CI](../.github/workflows/desktop-e2e.yml) for pointer and keyboard
tests. The simulator exercises reader decisions, files and host presentation.
A delay only changes when the window accepts a frame. Hardware refresh,
ghosting, wake, power loss, memory pressure and physical input still need
[separate validation](architecture.md#next-hardware-tests).
