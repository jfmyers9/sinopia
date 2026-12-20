# Rustle

A portable Rust e-reader for small e-paper devices. The first milestone is a
desktop simulator that renders the same two calibration images we plan to
use on hardware. EPUB loading, typography and reading progress come later.

## Run

Use stable Rust with edition 2024 support. From the repository root run

```sh
cargo run --locked
```

Use **←** and **→**, or click the left or right half of the window, to switch
between the cover and resolution cards. **Esc** quits. Resizing scales the
preview while keeping the simulated panel fixed. Inspect single-pixel patterns
at the original size or export the image.

```sh
cargo run --locked -- --profile pw6 --card resolution
cargo run --locked --no-default-features -- --profile x4-pro --frame-budget 384000 --output target/cover.pgm
cargo run --locked --no-default-features -- --profile waveshare --card resolution --output target/lines.pgm
```

The headless build has no third-party dependencies. Output is binary PGM
(P5, maximum value 255). Pass `--output -` to stream it to stdout.

| Profile | Simulated geometry | Gray8 bytes |
| --- | --- | ---: |
| `x4-pro` (default) | 480 × 800 | 384,000 |
| `waveshare` | 800 × 480 | 384,000 |
| `pw5` (Paperwhite 11th gen) | 1236 × 1648 | 2,036,928 |
| `pw6` (Paperwhite 12th gen) | 1264 × 1680 | 2,123,520 |

Profiles set geometry only. The simulator does not model panel waveforms,
ghosting, touch controllers or timing. The optional frame budget caps the
pixel payload before allocation. It excludes allocator overhead, OS window
buffers and the rest of the program.

## Develop

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --workspace --no-default-features
```

- [reader-core](crates/reader-core/src/lib.rs) holds the platform contracts,
  grayscale frame and calibration views. It uses `no_std` with `alloc`.
- [rustle-desktop](platforms/desktop/src/main.rs) runs the native window
  or exports a frame without opening a window.
- [Architecture and validation](docs/architecture.md) records the choices,
  deferred dependencies and next hardware tests.

The first reading milestone is to open and navigate the same reflowable
EPUB on macOS, X4 Pro and Kindle using the shared engine.
