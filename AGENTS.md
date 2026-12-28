# Working on Sinopia

## Physical device access

Only the main orchestrator session may flash the user's X4 Pro. Keep
serial access, resets, recovery and backups in that session, one operation
at a time. All specialists, including Hardware, use builds, host fixtures
and virtual devices. Keep private images and logs outside Git. A request
to build or test firmware does not authorize a device write.

For authorized app-only updates on the owner's known X4 Pro, reuse the
verified CrossPoint backups and skip the full recovery rehearsal. Follow
the [routine update checks](platforms/esp32/README.md#routine-x4-pro-updates).
Stop on a mismatch. Revisit recovery before changing devices, flash layout
or restore procedure, or if the backup baseline is in doubt.

Use the [roadmap](docs/roadmap.md) for milestones and the
[architecture guide](docs/architecture.md) for platform constraints.
The assignments below apply to parallel development rounds.

## Starting a round

- The orchestrator records the integrated local `main` commit, assigns each
  session a scope and acceptance check, and identifies dependencies.
- Each specialist, including Hardware, works in its own linked worktree on
  the branch below. Reserve the primary `main` checkout for integration.
  Check `git worktree list` and `git status -sb` before editing.
- Start from the assigned commit. On a clean, previously merged branch,
  run `git merge --ff-only <commit>` and verify `git rev-parse HEAD` matches.
  If the checkout is dirty, detached, on the wrong branch or has unmerged
  work, preserve it and coordinate with the orchestrator before proceeding.

## Ownership

One session edits each shared entry point per round. The orchestrator
records any reassignment before edits begin. Bare desktop filenames and
module directories below are relative to `platforms/desktop/src/`.

| Session and branch | Owns |
| --- | --- |
| Reader Experience · `codex/reader-experience` | `typography.rs`, `typography/`, reader layout and `crates/sinopia-core/src/controls.rs` including portable controls and shared list drawing. |
| Library · `codex/library` | `library/` including the book-opening adapter, `crates/sinopia-storage/src/library/` and `window.rs` including the event loop, `WindowView`, shortcuts and navigation. |
| KOReader Compatibility · `codex/koreader-compatibility` | `tools/koreader/`, `crates/sinopia-reader/src/sync.rs`, file matching, position mapping, KOSync protocol and conflict decisions. |
| Reading Statistics · `codex/reading-statistics` | `crates/sinopia-statistics/`, `progress/` and `progress.rs` including `ReadingView`, progress saves, overlay routing and visibility events. |
| Dictionaries · `codex/dictionaries` | `crates/sinopia-core/src/dictionary.rs`, its submodules, lookup, definition rendering and `platforms/desktop/tests/dictionary.rs`. |
| Networking · `codex/networking` | `networking/`, HTTP transport, `crates/sinopia-reader/src/opds.rs`, import, `platforms/desktop/examples/opds.rs` and `platforms/desktop/tests/networking.rs`. |
| Hardware · `codex/hardware` | `platforms/esp32/` including board input, display, SD, firmware, device builds and verification. |
| Web · `codex/web` | `platforms/web/`, WASM bridge, accessible browser controls, Canvas, storage integration and browser tests. |
| Kindle · `codex/kindle` | `platforms/kindle/`, adapter, simulated display, host verification and device bring-up notes. |
| Orchestrator · integration worktree | `main.rs` (CLI, startup, directory dispatch and exports), desktop `lib.rs`, shared crate exports and identity contracts, workspace manifests and root lockfile, CI, roadmap and cross-feature tests. |

For a change spanning owners, give the orchestrator the proposed API,
caller, expected behavior and a test case. The assigned owner makes the
hook in a separate commit. Land prerequisite interfaces first so consumers
can test against them. The orchestrator owns all Cargo manifests in the
root workspace, including those inside feature directories. Hardware and
KOReader own their standalone manifests and locks. Commit dependency
changes together with the matching lockfile.

## Shared reader and platform parity

- Follow the [dependency rules](docs/architecture.md#dependency-rules).
  Put new reading decisions in shared Rust first. Explain platform-specific
  behavior in the PR and extend the shared scenario for affected hosts.
- Run `python3 tools/check_architecture.py` before handoff. For a new
  package, dependency exception or default feature, explain which host
  needs it and why it belongs in that layer. Review policy changes with
  integration and include a regression test.
- Integration owns the public `sinopia-reader` interface and cross-platform
  fixtures. Use its session effects to decide when to save or redraw.
  Keep document layout and anchors in `sinopia-core`. Hosts map input,
  supply time and I/O, schedule work and acknowledge presentation.
- Exercise the same user action on at least two hosts when changing shared
  behavior. Check anchor, event order and writes. Compare pixels only at
  matching geometry, type settings and pixel format. Keep browser accessibility
  and button-only paths usable.
- State the working set, worst work per step and cancellation point for
  new scans. Use caller limits and fallible allocation for variable input.
  Keep portable modules free of OS and network runtimes, and optional
  features out of the base firmware build. Check the portable target in CI.
- Include a constrained test for memory-sensitive work and report what
  the measurement excludes. Separate host, simulated and on-device evidence.
  Keep physical deployment and live sync outside local parity testing.

Run `cargo test --locked -p sinopia-reader --all-features` for shared
policy and both `python3 platforms/esp32/verify.py` and
`python3 platforms/kindle/verify.py` for host frame comparisons. The Web
checks in [CI](.github/workflows/ci.yml) build WASM before running Node.

## Shared integration points

- For a new overlay, the feature owner supplies the view and focused tests,
  Library maps the shortcut in `window.rs`, and Statistics routes it through
  `ReadingView`. Opening and closing it must preserve the passage, exclude
  overlay time and avoid recording a turn. Desktop reserves S for statistics
  and D for lookup.
- KOReader supplies protocol requests to Networking's bounded transport.
  Networking hands Library a validated local path after import. Keep sync
  and catalog credentials separate. Use local fixtures for integration.
- Keep portable code compatible with `no_std` plus `alloc`. Hosts provide
  clocks, files, networking and device input. Preserve existing saves and
  use the same reader controls across desktop and hardware.

## Finishing a change

1. Commit logical increments locally on the assigned branch. Add regression
   coverage and run the relevant [CI commands](.github/workflows/ci.yml)
   plus the assigned acceptance check. Distinguish host tests, firmware
   builds and physical or live-service validation.
2. Verify `git diff --check <base>...HEAD` and `git status --porcelain`.
   A completed handoff requires committed changes and a clean worktree.
   Report blockers or unrelated edits without discarding anyone's work.
3. Report branch, base, commit hashes, behavior, exact test commands and
   results, remaining limitations and dependencies. Leave merges into
   `main` and pushes to the orchestrator.
4. The orchestrator verifies each handoff, reviews its diff and tests it
   with the integrated tree as it arrives. Return incomplete work to its
   owner. Resolve conflicts with the affected owners, check shared flows
   and fast-forward local `main` to the tested integration commit. Notify
   dependent sessions of the new base. Push only when the user requests it.
