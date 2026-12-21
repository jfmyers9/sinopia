# Bazel pilot for the portable reader

Cargo remains the supported build and CI entry point. This opt-in experiment
asks whether Bazel can enforce dependency boundaries for a real reader
adapter while keeping the engine portable.

## Try it

Use [Bazelisk](https://github.com/bazelbuild/bazelisk) as `bazel` or install
Bazel 8.5.1 from the [official releases](https://releases.bazel.build/8.5.1/release/index.html).
Use the host C/C++ toolchain (Xcode Command Line Tools on macOS). The first
build needs network access to fetch rules, compiler components and crates.
Run from the repository root.

```sh
tools/bazel/verify.sh
```

The script runs the following positive checks and then checks the diagnostic
from an intentionally denied dependency.

```sh
bazel test //... --test_output=errors
bazel build --platforms=//:thumbv7em-none-eabi //crates/sinopia-reader:sinopia_reader
bazel build --platforms=//:wasm32-unknown-unknown //crates/sinopia-reader:sinopia_reader
```

The host suite runs the core tests, reader OPDS and sync policy unit tests,
reader session tests and the portable Kindle simulator tests. The last two
suites use the same font bytes the core tests use. The two cross builds
produce Rust libraries with the default portable reader feature set.

## Inspect the boundary

Bazel runs Rust compilation at crate granularity. First-party dependencies
are explicit in each `BUILD.bazel`. Each producer names its allowed consumers
using [target visibility](https://bazel.build/concepts/visibility).

| Target | Permitted consumers outside its package in this pilot |
| --- | --- |
| [tinyzip](../vendor/tinyzip/BUILD.bazel) | Core |
| [Core](../crates/sinopia-core/BUILD.bazel) | Reader, Kindle |
| [Reader](../crates/sinopia-reader/BUILD.bazel) | Kindle |
| [Kindle](../platforms/kindle/BUILD.bazel) | None |

Inspect the allowed path and then try to bypass the core from Kindle.

```sh
bazel query 'somepath(//platforms/kindle:sinopia_kindle, //vendor/tinyzip:tinyzip)'
bazel build --nobuild //platforms/kindle:forbidden_tinyzip
```

The second command must fail during analysis with `'//vendor/tinyzip:tinyzip'
is not visible from`. This manual filegroup probes the same visibility rules
without modifying the real simulator or breaking wildcard builds. A
successful probe would mean the boundary had been relaxed.

Visibility only covers the declared targets. It cannot prevent an adapter
from reimplementing policy. Keep the behavior tests, including failed display
and save handling in [the Kindle suite](../platforms/kindle/tests/reader.rs).

## Dependency maintenance

[Rules Rust](https://bazelbuild.github.io/rules_rust/crate_universe_bzlmod.html)
reads the compiler version from `rust-toolchain.toml`. Importing the full
workspace in this experiment enabled unrelated desktop features on some
targets and included a machine-specific path to the standalone KOSync
workspace. Instead, [MODULE.bazel](../MODULE.bazel) mirrors the six direct
registry dependencies from the core and selects the portable features.
The vendored tinyzip builds without its default `std` feature.

This costs a second set of dependency declarations. When the core manifest
changes, update the specs and BUILD labels together. Check both
`Cargo.Bazel.lock` and `MODULE.bazel.lock` into the pilot. To deliberately
refresh them and compare with Cargo, run

```sh
bazel test --repo_env=CARGO_BAZEL_REPIN=1 //...
cargo tree --locked -p sinopia-reader --all-features
git diff -- Cargo.Bazel.lock MODULE.bazel.lock
```

Before expanding this beyond a pilot, automate version and feature parity
or generate the declarations. Cargo still owns publication, development
tooling, all remaining crates and the full CI feature matrix.

## Results and costs

On Apple Silicon macOS with Rust 1.100.0, all four Bazel test binaries passed
(52 core, 10 reader policy, 2 session and 5 Kindle tests). Cargo passed the
same 69 cases. All 13 registry versions and checksums in the pilot lockfile
matched the root Cargo lockfile. Both cross builds succeeded and the manual
visibility probe failed as expected. Apple toolchain helpers emitted minimum
deployment target warnings. Linux remains untested in this pilot.

To isolate local disk cache reuse, use two fresh output bases with a single
shared disk cache.

```sh
tmp=$(mktemp -d)
for run in first second; do
    bazel --batch --output_base="$tmp/$run" test //... \
        --disk_cache="$tmp/disk-cache" --lockfile_mode=error --macos_minimum_os=11.0
done
```

| Run | Bazel elapsed time | Actions outside Bazel internals |
| --- | ---: | --- |
| First | 18.04 s | 42 sandboxed |
| Second | 7.04 s | 42 disk cache hits, including all four tests |

This single pair used the same checkout, pre-fetched tools and dependencies,
and no Rust edits. It measures reuse between output bases. It does not
establish a speedup over Cargo or predict hit rates between parallel
worktrees. Bazel also discarded its analysis cache on target switches.

## What a migration would still require

- Model desktop window, networking and headless variants, the filesystem
  simulator, and runtime files for the frame and restart tests.
- Integrate `wasm-bindgen`, static files and browser tests. The WebAssembly
  check here only compiles the portable Rust libraries.
- Validate the Xtensa toolchain, `build-std`, `ldproxy` and ESP-IDF build
  scripts separately. The ARM build proves portability on a bare-metal
  target. It provides no firmware or on-device validation.

Keep Cargo in place while assessing whether the visibility and caching
benefits justify those integrations and the second dependency graph.
