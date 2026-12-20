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
