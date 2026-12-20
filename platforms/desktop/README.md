# Sinopia

Sinopia is a portable e-reader for small e-paper displays. The desktop app
opens reflowable EPUB and UTF-8 text, previews pages at the target display's
resolution, and can export pages as grayscale PGM images.

```sh
cargo install sinopia --locked
sinopia book.epub
sinopia book.epub --page 2 --output page.pgm
```

See the [Sinopia repository](https://github.com/jfmyers9/sinopia) for browser
setup, display profiles, and the sample books.
