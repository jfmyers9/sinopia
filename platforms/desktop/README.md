# Sinopia

Sinopia is a cross-platform e-reader with a shared Rust reading engine. The
desktop app opens reflowable EPUB and UTF-8 plain text in a native window and
can export pages as grayscale PGM images. Display profiles let you preview
pages at e-paper panel resolutions.

```sh
cargo install sinopia --locked
sinopia book.epub
sinopia book.epub --page 2 --output page.pgm
```

See the [Sinopia repository](https://github.com/jfmyers9/sinopia) for browser
setup, display profiles, and the sample books.

## Native restart test

On Ubuntu, install `imagemagick`, `libxcursor1`, `libxi6`,
`libxkbcommon-x11-0`, `xauth`, `xdotool`, and `xvfb` to run the same test as
the desktop end-to-end CI job. Run from the repository root with Python 3
and the pinned Rust toolchain.

```sh
cargo build --locked -p sinopia --bin sinopia
artifacts=$(mktemp -d)
xvfb-run -a -s '-screen 0 1024x1000x24' \
  python3 platforms/desktop/tests/native_resume.py target/debug/sinopia "$artifacts"
```

The test drives the library and Aa menu through native key events, quits,
renames the EPUB, then relaunches and checks Continue Reading, the resumed
frame, and reading statistics in both 1-bit orientations. The artifact
directory contains the isolated library, saved state, frames, and process logs.
