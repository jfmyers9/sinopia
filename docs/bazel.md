# Build and run Sinopia with Bazel

Use [Bazelisk](https://github.com/bazelbuild/bazelisk) as `bazel` or install
Bazel 8.5.1. Keep the host C/C++ toolchain available (Xcode Command Line
Tools on macOS). The first build downloads rules, Rust and registry crates.
Use Python 3.11 or later for verification. Install Cargo for the workspace
metadata check and Git for the full formatting pass. Run these commands from the repository root.

## Development

```sh
bazel run //:fmt -- --check
bazel build --config=clippy //...
bazel run //:ide
bazel test //... --test_output=errors
bazel run -c opt //platforms/desktop:memory
```

Drop `-- --check` to format tracked and new, non-ignored Rust sources,
including the standalone firmware. For a cacheable subset, use
`bazel build --config=fmt //crates/...`. Clippy treats warnings as errors.
The [verification script](../tools/bazel/verify.sh) also lints the actual
WASM target and checks the portable libraries on Thumb and WASM. Xtensa
remains a separate build. The optimized benchmark measures peak live
allocations on the calling thread, excluding static fonts, fixture
generation, filesystem caches and stack space.

Generate `rust-project.json` after cloning and whenever dependencies,
targets or toolchains change. Use `BAZEL=bazelisk bazelisk run //:ide`
if the executable is named bazelisk. Open [the optional VS Code
workspace](../sinopia-bazel.code-workspace) with rust-analyzer. It uses
the generated graph and explicit Bazel tasks instead of Cargo checks on
save. CodeLLDB enables the desktop debug launch. Other editors can link
the same JSON file. It contains machine-local paths, and includes the
ESP32 host adapter. For the Xtensa-specific crate, open its standalone
manifest with the ESP toolchain.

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
| `dictionary_tool` | Dictionary installation and validation |
| `simulator` | Desktop device simulator with scripted and interactive modes |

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

The verification script checks generated files, architecture, formatting,
Clippy, editor discovery and registry pins. It runs non-manual tests,
including doctests, dictionary conformance, simulator replay, storage,
statistics and KOReader compatibility. It cross-compiles the portable
reader with and without services, storage, statistics and both device
adapters for Thumb and WebAssembly.
Finally it verifies the diagnostic for an intentionally forbidden Kindle
dependency. Set `BAZEL=bazelisk` if that is your executable name.

### Native desktop restart on Linux

The [Bazel workflow](../.github/workflows/bazel.yml) also
runs both native tests on Ubuntu 24.04. Install ImageMagick, xdotool,
Xvfb, xauth and the X11 libraries listed in that workflow, then run

```sh
bazel test //platforms/desktop:native_resume //platforms/desktop:native_simulator --test_output=errors
```

The test launches the actual window under Xvfb, navigates the library,
changes font size, turns a page, checks statistics, quits, renames the
book and reopens it. It compares window pixels against CLI exports and
checks for exactly two sessions and one turn on two screen profiles.
The target is manual so the ordinary test command works without X11.

## ESP32 and Kindle host builds

These targets use the Bazel Rust toolchain. The host tests need Python 3
and run without an ESP SDK, browser or attached device.

```sh
bazel build //platforms/esp32:all //platforms/kindle:all
bazel test //platforms/esp32:all //platforms/kindle:all \
  //crates/sinopia-device:device_tests //platforms/desktop:device_parity --test_output=errors
```

The portable libraries are `//platforms/esp32:sinopia_esp32` and
`//platforms/kindle:sinopia_kindle`. Separate host targets enable SD
storage and filesystem access. The [ESP32 verifier](../platforms/esp32/verify.py)
compares four Mono1 frames against independent desktop exports. The
[Kindle verifier](../platforms/kindle/verify.py) checks PW5 and PW6 in
Gray8 and Mono1, then exercises offline restarts, settings, dictionaries,
marks and position transfer. Both launch Bazel-built programs.

```sh
bazel run //platforms/esp32:packed -- waveshare > waveshare.mono
bazel run //platforms/kindle:paperwhite -- pw5 mono1 > pw5.mono
state=$(mktemp -d)
printf 'select\nright\n' | bazel run //platforms/kindle:kindle_library -- pw6 examples "$state"
```

The first two commands emit three and six raw frames respectively. The
[Kindle simulator](../platforms/kindle/README.md) writes `screen.pgm`
and progress into the supplied state directory. It accepts paths relative
to where you ran Bazel. This repository has no deployable Kindle binary.

## ESP32-S3 firmware and QEMU

Install [espup, Xtensa Rust and ldproxy](../platforms/esp32/README.md#build-the-firmware)
first. Load the generated environment in the shell running Bazel. Use
[Espressif QEMU](../platforms/esp32/README.md#verify-xtensa-output-in-qemu)
with ESP32-S3 and octal PSRAM support for the test. Run from the root.

```sh
. "$HOME/export-esp.sh"
bazel build --config=esp //platforms/esp32/firmware
bazel test --config=esp //platforms/esp32:qemu --test_output=all
```

The test builds the images itself, so you can skip the separate build.
The [firmware rule](../platforms/esp32/firmware/BUILD.bazel) stages declared
sources and the standalone lockfile in a temporary directory. It invokes
`cargo +esp build --release --locked` for Xtensa build-std and ESP-IDF,
sharing the IDF build across the four variants within one action. This
action runs locally with caching disabled because the external SDK and
toolchain are host inputs. Wildcard builds and tests skip it. The first
run installs SDK tools under `~/.cache/sinopia/esp-idf`. To reuse an
existing IDF 5.5.5 installation, set `SINOPIA_ESP_TOOLS` to the absolute
path to the firmware workspace's `.embuild/espressif` directory.

Under `bazel-bin/platforms/esp32/firmware/` each variant contains its
`sinopia-s3` ELF, `bootloader.bin`, `partition-table.bin` and `app.bin`.
Keep the files for each variant together.

| Directory | Purpose |
| --- | --- |
| `headless` | Checksum-only firmware |
| `dump-frame` | Full frame over UART and a virtual flash image for QEMU |
| `waveshare` | Interactive reader with microSD |
| `waveshare-dump` | Waveshare display diagnostic with three UART frames |

Both Waveshare builds check image size against the factory partition.
QEMU boots a writable copy of the headless diagnostic image. The test
checks the UART records, PSRAM use, CRC and every pixel against desktop.
The log is in `bazel-testlogs/platforms/esp32/qemu/test.outputs/`.
No board is flashed. Panel, power, buttons and SD hardware still require
[physical verification](../platforms/esp32/README.md#waveshare-full-refresh).

## Inspect the boundaries

The [desktop targets](../platforms/desktop/BUILD.bazel) compile Rust
directly. The same package declarations generate Cargo compatibility files.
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

Edit [packages.bzl](../packages.bzl) for Rust package metadata, registry
requirements, features and direct dependencies. [rust_deps.bzl](../rust_deps.bzl)
uses the declarations to choose the dependency targets for each variant.
BUILD files still choose which variants to build, their sources, fixtures,
visibility and test-only status. For a new feature that needs its own crate
variant, add that target and cover the new combination in CI.

```sh
bazel run //:sync
bazel run //:sync -- --check
bazel run //:architecture
```

The first command writes the root manifest, package manifests (including
standalone workspaces), and `crates.MODULE.bazel`. Commit those outputs.
The second prints a diff and fails without writing. Restore the checked-in
module fragment from Git if it is missing or syntactically invalid because
Bazel needs it to load the workspace. The third runs the policy tests,
checks Cargo metadata for all four workspaces and compares resolved pins.
Cargo users can still build directly from a checkout without running Bazel.

[The generator](../cargo.bzl) supports the current package schema.
Feature lists can activate optional dependencies with `dep:name` or
forward a feature with `package/feature`. The device crate's
`host_features` entry explicitly unifies statistics types for desktop
parity tests. Tinyzip selects std on hosted platforms. Neither choice
enables filesystem support in the portable reader.

[The module](../MODULE.bazel) loads the generated registry specifications
and uses the compiler from `rust-toolchain.toml`. There are three separate
dependency resolutions.

- `Cargo.Bazel.lock` covers the portable engine. The ZIP adapter enables
  its standard-library file helpers only on hosted targets.
- `Cargo.desktop.lock` covers the desktop and its test dependencies.
  Combining these resolutions enabled the standard library in
  `percent-encoding` through `url` and broke the bare-metal build.
- `Cargo.web.lock` covers the wasm-bindgen dependencies. When changing
  the exact `wasm-bindgen` requirement, update the [host checksums](../platforms/web/repositories.bzl)
  from the corresponding release. The same file reads the Playwright
  package URLs and integrity values from the [npm lock](../platforms/web/e2e/package-lock.json).
  Review the three-package list there if Playwright adds dependencies.

After changing a spec, run `bazel run //:sync` first. Refresh affected
Cargo locks with a targeted `cargo update -p NAME --precise VERSION`
in each affected workspace. Then refresh and review the Bazel locks.

```sh
bazel test --repo_env=CARGO_BAZEL_REPIN=1 //...
git diff -- Cargo.lock Cargo.Bazel.lock Cargo.desktop.lock Cargo.web.lock MODULE.bazel.lock
tools/bazel/verify.sh
```

The [pin check](../tools/bazel/check_pins.py) requires each registry package
version, source and checksum to appear in Cargo.lock. Feature selection
and target coverage still require review. Cargo still handles registry resolution
inside crate_universe, metadata for the architecture check, Xtensa
compilation and publishing. Release packaging and the Cargo CI workflows
are unchanged.

## Initial cache experiment

The smaller pilot at `dc65cda` ran on Apple Silicon with pre-fetched
dependencies. A fresh output base reused 42 of 42 cacheable actions in
the same checkout. A different checkout reused 28 of 42 and reran all
four tests. These figures predate the desktop build and do not compare
Bazel with Cargo. To measure a current pair of builds, point both at a
shared disk cache with `--disk_cache=/absolute/path/to/cache`.
