# Private shelf integration contract

For setup see the [Tailscale guide](../../docs/tailscale.md).

Use Python 3.10+ with standard library imports from this directory.
Run tests via `python3 -B -m unittest discover -s tools/tailnet`. Each
builder writes to a fresh private temporary directory controlled by
`share.py`. Return a dictionary mapping URL paths with a leading slash
to regular absolute `pathlib.Path` objects inside that directory.
Reject invalid input with `ValueError` or `OSError`. Startup fails before
listening on any error and the caller removes the temporary directory.

- `assets.stage(web: Path, dest: Path) -> dict[str, Path]` stages the trusted
  Web build at the root, including both samples, fonts license, JS and WASM.
  Return both `/` and `/index.html` for the index. Reserve `shelf.mjs` and
  optional `shelf.css` for the Web owner. No generic directory copy.
- `catalog.stage(books: list[Path], dest: Path) -> dict[str, Path]` stages
  1–64 explicitly named EPUB files, up to 64 MiB each and 512 MiB total.
  Include `/opds.xml`, `/shelf.json` and `/books/0001.epub` through
  `/books/0064.epub` in input order. OPDS 1 Atom uses relative acquisition
  links. Web uses UTF-8 JSON up to 64 KiB with the following shape.
  Each title is a filename stem of at most 200 UTF-8 bytes.
- `server.make_server(files: dict[str, Path], host: str, port: int)`
  returns a bound standard HTTP server with serve_forever, shutdown and
  server_close. Bind IPv4 loopback only, allow port zero for tests.
  Accept Host matching `host` (canonical machine.tailnet.ts.net on HTTPS
  443, optionally with :443) or `127.0.0.1:<bound-port>` for local checks.
  GET and HEAD only. Recognize the built-in Web sample query
  `/?sample=epub`. Disallow arbitrary query strings and redirects.
- `share.snapshot(web: Path, books: list[Path])` is a context manager
  yielding the combined dictionary. `python3 tools/tailnet/share.py
  --host books.example.ts.net [--port 8787] [--web target/web] BOOK.epub ...`
  starts only the loopback service. Configuring Serve is separate.

```json
{"version":1,"books":[{"title":"The Tide Clock","path":"/books/0001.epub","bytes":3417}]}
```

The browser explicitly fetches `/shelf.json` and one selected book from
the current HTTPS Serve site or a literal loopback development server.
The desktop flags are `--tailscale-opds URL DIRECTORY` and
`--tailscale-device URL DIRECTORY`. Both use the existing interactive
OPDS interface. Use a local staging folder before device transfer.
The sync example accepts `--tailscale` before `kosync` or `bookorbit`.


## Offline verification

Build Web, the networking CLI and the device simulators first. Use the
[Web test setup](../../platforms/web/README.md) for Chromium. From the
repository root, with dependencies and toolchains available, run

```sh
./platforms/web/build.sh
cargo build --locked -p sinopia --no-default-features --features networking
cargo build --locked -p sinopia-esp32 --features sdcard --test waveshare
cargo build --locked -p sinopia-kindle --features filesystem --example kindle_library
cargo test --locked -p sinopia --no-default-features --features networking --lib
python3 -B -m unittest discover -s tools/tailnet -v
python3 -B tools/tailnet/verify.py --browser --devices
```

The suite uses the bundled sample and an ephemeral loopback server.
It exercises both standard OPDS modes, then closes the server before
the device simulators open the download. Chromium opens the real shelf
and reopens a saved book while offline. Separate Rust tests inject
DNS and connector results for the HTTPS-only client. No tailnet login,
real service or device is used.
