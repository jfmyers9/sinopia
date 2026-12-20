# Rustle

A portable Rust e-reader for small e-paper devices. The same `no_std` Rust
core lays out and renders reflowable EPUBs and UTF-8 plain text in a browser via WebAssembly,
in a desktop window and in headless exports.

## Read in the browser

Run these setup commands once from the repository root using the pinned Rust toolchain.
The CLI version must match the binding crate in `platforms/web/Cargo.toml`.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked --root target/web-tools
```

Build the static site and serve it over HTTP.

```sh
./platforms/web/build.sh
python3 -m http.server 8044 --bind 127.0.0.1 --directory target/web
```

Open the [EPUB sample](http://127.0.0.1:8044/?sample=epub) or the
[plain text sample](http://127.0.0.1:8044/). Choose **Open file** or drop
a local EPUB or UTF-8 text file onto the page. Files stay in the browser.
Use the arrow keys, page buttons, taps on either side of the text or swipes
to turn pages. The progress slider and EPUB chapter menu become available
once indexing finishes.
Use **Aa** to change text size, line spacing or page color. Reflow keeps the
current passage in view. Reloading returns to the sample.

Rebuild after editing Rust or web assets. The files in `target/web` can be
served together from any static directory with the `application/wasm` MIME
type. To compare the compiled module with the desktop renderer, run
`node --test platforms/web/reader.test.mjs` after building (Node 22.7+).

## Read on desktop

Install Rust with rustup. From the repository root, try the included short
story or pass a path to your own EPUB or plain text file.

```sh
cargo run --locked -- examples/the-tide-clock.epub
cargo run --locked -- --epub examples/the-tide-clock.epub --chapter 2
cargo run --locked -- examples/the-tide-clock.txt
cargo run --locked -- --text examples/the-tide-clock.txt --font-size 28 --page 2
cargo run --locked --no-default-features -- examples/the-tide-clock.txt --page 2 --output target/page.pgm
```

Use **←** and **→**, or click the left or right half of the window, to turn
pages. **Esc** quits. Resizing scales the preview while keeping the simulated
panel fixed. The window title shows the page and current EPUB chapter.
Use either `--chapter N` for a chapter opening or `--page N` for a page
across the whole book. Both start at 1. Pagination depends on the font,
size and profile.

The default typeface is [Liberation Serif Regular 2.1.5](assets/fonts/LICENSE).
Pass `--font path/to/font.ttf` to use another outline font. The default em
size is 24 panel pixels on X4 Pro and Waveshare, 42 on PW5 and 44 on PW6.

## Reading support

The reader wraps left-to-right text with one font. Plain text preserves line
breaks and blank lines and treats a tab as four spaces. Use one logical line
per paragraph for reflow.

Rustle reads the text of reflowable EPUB 2 and 3 books with UTF-8 XHTML.
Each nonempty document in the linear reading order starts a new page and
counts as a chapter. The first heading or document title supplies its label.
The reader enlarges headings, separates paragraphs, shows list bullets and
uses image descriptions when available. Run `python3 examples/build-epub.py`
to rebuild the included three-chapter book.

This version skips graphics, publisher styles, embedded fonts and interactive
links. It does not support DRM, fixed layouts, complex script shaping, font
fallback or saved reading progress. The archive and decoded text must fit
in memory. The loader allows up to 8 MiB per expanded document and 32 MiB
across the entries it reads.

## Calibrate the display

With no file, the arrow keys and clicks switch between the cover and
resolution cards. Inspect single-pixel patterns at the original size or
export the image.

```sh
cargo run --locked
cargo run --locked -- --profile pw6 --card resolution
cargo run --locked --no-default-features -- --profile x4-pro --frame-budget 384000 --output target/cover.pgm
cargo run --locked --no-default-features -- --profile waveshare --card resolution --output target/lines.pgm
```

The headless build omits the window dependencies. Output is binary PGM
(P5, maximum value 255). Pass `--output -` to stream it to stdout.

| Profile | Simulated geometry | Gray8 bytes |
| --- | --- | ---: |
| `x4-pro` (default) | 480 × 800 | 384,000 |
| `waveshare` | 800 × 480 | 384,000 |
| `pw5` (Paperwhite 11th gen) | 1236 × 1648 | 2,036,928 |
| `pw6` (Paperwhite 12th gen) | 1264 × 1680 | 2,123,520 |

Profiles set geometry and default text size. The simulator does not model
panel waveforms, ghosting, touch controllers or timing. The optional frame budget caps the
pixel payload before allocation. It excludes allocator overhead, OS window
buffers and the rest of the program.

## Develop

Rustup selects the same [pinned toolchain](rust-toolchain.toml) for local
development and CI. Run the CI checks from the repository root before
merging changes.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --workspace --no-default-features
rustup target add thumbv7em-none-eabi
cargo check --locked -p reader-core --target thumbv7em-none-eabi
```

- [reader-core](crates/reader-core/src/lib.rs) holds the platform contracts,
  grayscale frame, EPUB loader, text reader and calibration views. It uses `no_std` with `alloc`.
- [rustle-web](platforms/web/src/lib.rs) exposes the shared engine through
  WASM. The [browser host](platforms/web/public/reader.js) handles input and Canvas.
- [rustle-desktop](platforms/desktop/src/main.rs) runs the native window
  or exports a frame without opening a window.
- [Architecture and validation](docs/architecture.md) records the choices,
  deferred dependencies and next hardware tests.

The longer-term goal is to open and navigate the same reflowable EPUB on
web, desktop, X4 Pro and Kindle using the shared engine.

## License

Rustle is available under the [MIT License](LICENSE). The bundled Liberation
Serif font is available under the [SIL Open Font License 1.1](assets/fonts/LICENSE).
