# Build and run Sinopia with Bazel

Use [Bazelisk](https://github.com/bazelbuild/bazelisk) as `bazel` or install
Bazel 8.5.1. Keep the host C/C++ toolchain available (Xcode Command Line
Tools on macOS). The first build downloads rules, Rust and registry crates.
The test suite uses Python 3 and the lockfile check needs Python 3.11 or
later. Run these commands from the repository root.

## Web reader

On macOS or Linux (arm64 or x86-64), build and serve the site with

```sh
bazel build //platforms/web
bazel run //platforms/web:serve
```

Open the [text sample](http://127.0.0.1:8044/) or the
[EPUB sample](http://127.0.0.1:8044/?sample=epub). The Python server
binds to loopback. Append `-- --port 9000` to change the port. Stop it
with Ctrl-C. Serve the entire `bazel-bin/platforms/web/web/` directory
to use the result with another HTTP server.

The [Web rule](../platforms/web/site.bzl) builds the Rust bridge and its
dependencies for `wasm32-unknown-unknown` in optimized mode. It runs a
checksum-pinned wasm-bindgen CLI and packages the generated bindings,
public assets, sample books and font license together. Storage uses its
Web feature and statistics uses the portable implementation. Desktop
binaries and filesystem features stay out of the site.

### Web tests

```sh
bazel test //platforms/web:node_tests --test_output=errors
bazel run //platforms/web:install_chromium
bazel test //platforms/web:tests --test_output=errors
```

The first command needs no browser. It runs the Node suite, including
pixel comparisons with the Bazel headless desktop reader. The second
command installs Playwright's Chromium headless shell in the local browser
cache. Run it once and after Playwright upgrades. On Ubuntu, append
`-- --with-deps` to also install required system libraries.

The final command runs all four suites below. Bazel supplies Node and
Playwright from pinned downloads. No checkout-local npm install or Cargo
build is needed. Leave port 8045 free for Playwright.

| Target | Coverage |
| --- | --- |
| `//platforms/web:node_tests` | JS modules, WASM and desktop frame parity |
| `//platforms/web:browser_tests` | Chromium at wide and narrow viewports |
| `//tools/tailnet:shelf_tests` | Web assets, privacy, catalog and loopback server |
| `//tools/tailnet:offline_resume` | Download from a temporary shelf, reopen offline in Chromium, render with desktop and restart simulated Waveshare and Paperwhite readers |

Both Chromium tests use the host browser cache. They run explicitly in CI
and through `//platforms/web:tests`. The wildcard `bazel test //...` runs the
Node and Python shelf suites without installing Chromium. All network
fixtures run locally. These checks use no live tailnet or physical device.

## Desktop reader

```sh
bazel build //platforms/desktop:sinopia
bazel run //platforms/desktop:sinopia -- examples
bazel run //platforms/desktop:sinopia -- examples/the-tide-clock.epub
```

The first run opens the library. Use the arrow keys and Enter to open
a book, A for type settings and Escape to go back or exit. See
[desktop controls](../README.md#desktop-controls). The reader uses
the same local settings, progress and history as the Cargo build.
Relative input and output paths use the directory where you invoked
`bazel run`. You can also run `bazel-bin/platforms/desktop/sinopia` directly.
Use `bazel build -c opt //platforms/desktop:sinopia` for an optimized build.

### Select a variant

| Target under `//platforms/desktop:` | Cargo features or purpose |
| --- | --- |
| `sinopia` | Default windowed application |
| `sinopia_headless` | No default features, for exports without a window system |
| `sinopia_networking` | Window and networking, including OPDS import |
| `sinopia_headless_networking` | Networking without a window |
| `opds` | [Catalog example](networking.md) |
| `sync` | [Manual sync review example](sync.md) |
| `memory` | Host heap regression benchmark |

```sh
bazel run //platforms/desktop:sinopia_headless -- examples/the-tide-clock.epub --output page.pgm
bazel run -c opt //platforms/desktop:memory
```

### Desktop tests

```sh
bazel test //platforms/desktop:all --test_output=errors
tools/bazel/verify.sh
```

The first command runs the actual desktop tests. The window suite drives
the reader without a display. The export tests launch the windowed and
headless executables. The networking suite exercises both networking
variants. OPDS and sync tests use loopback servers and disposable data.
The dictionary, statistics and device parity suites exercise real storage
and the filesystem-backed Kindle and ESP32 host adapters.

The verification script runs the non-manual Bazel tests, checks registry pins and
cross-compiles the portable reader library for Thumb and WebAssembly.
Finally it verifies the diagnostic for an intentionally forbidden Kindle
dependency. Set `BAZEL=bazelisk` if that is your executable name.

### Native desktop restart on Linux

The [Bazel workflow](../.github/workflows/bazel.yml) also
runs this separate test on Ubuntu 24.04. Install ImageMagick, xdotool,
Xvfb, xauth and the X11 libraries listed in that workflow, then run

```sh
bazel test //platforms/desktop:native_resume --test_output=errors
```

The test launches the actual window under Xvfb, navigates the library,
changes font size, turns a page, checks statistics, quits, renames the
book and reopens it. It compares window pixels against CLI exports and
checks for exactly two sessions and one turn on two screen profiles.
The target is manual so the ordinary test command works without X11.

## Inspect the boundaries

The [desktop targets](../platforms/desktop/BUILD.bazel) compile Rust
directly. Cargo remains the primary workspace and publishing tool.
Bazel visibility limits who can use each shared target. Filesystem
adapters used by parity tests and the KOSync example dependency are
marked `testonly`. Default reader builds omit both OPDS and sync policy.

```sh
bazel query 'somepath(//platforms/desktop:sinopia, //vendor/tinyzip:tinyzip)'
bazel build --nobuild //platforms/kindle:forbidden_tinyzip
```

Only core and storage can depend directly on tinyzip. The second command
must fail during analysis. The manual probe keeps wildcard builds usable.
Behavioral tests still matter because target visibility cannot detect
duplicate reader policy.

## Dependency maintenance

The [module](../MODULE.bazel) uses [rules_rust](https://bazelbuild.github.io/rules_rust/crate_universe_bzlmod.html)
with the compiler from `rust-toolchain.toml`. Keep the registry specs and
first-party BUILD dependencies aligned with their Cargo manifests. There
are three separate dependency resolutions.

- `Cargo.Bazel.lock` covers the portable engine. The ZIP adapter enables
  its standard-library file helpers only on hosted targets.
- `Cargo.desktop.lock` covers the desktop and its test dependencies.
  Combining these resolutions enabled the standard library in
  `percent-encoding` through `url` and broke the bare-metal build.
- `Cargo.web.lock` covers the wasm-bindgen dependencies. When changing
  `WASM_BINDGEN_VERSION`, update the [host checksums](../platforms/web/repositories.bzl)
  from the corresponding release. The same file reads the Playwright
  package URLs and integrity values from the [npm lock](../platforms/web/e2e/package-lock.json).
  Review the three-package list there if Playwright adds dependencies.

After changing a spec, refresh and review the affected locks.

```sh
bazel test --repo_env=CARGO_BAZEL_REPIN=1 //...
git diff -- Cargo.Bazel.lock Cargo.desktop.lock Cargo.web.lock MODULE.bazel.lock
tools/bazel/verify.sh
```

The [pin check](../tools/bazel/check_pins.py) requires each registry package
version, source and checksum to appear in Cargo.lock. Feature selection
and target coverage still require review. Cargo retains the ESP-IDF firmware,
standalone tool suites and remaining workspace tests. The separate Thumb
and WebAssembly portability checks only build the shared reader library.

## Initial cache experiment

The smaller pilot at `dc65cda` ran on Apple Silicon with pre-fetched
dependencies. A fresh output base reused 42 of 42 cacheable actions in
the same checkout. A different checkout reused 28 of 42 and reran all
four tests. These figures predate the desktop build and do not compare
Bazel with Cargo. To measure a current pair of builds, point both at a
shared disk cache with `--disk_cache=/absolute/path/to/cache`.
