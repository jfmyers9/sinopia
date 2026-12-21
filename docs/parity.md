# Feature parity by platform

Baseline: round twelve, `4e0edfd`. Update this table when a workflow or
its test coverage changes. Keep previous milestones in the [roadmap](roadmap.md).

**How to read the table** — Yes means the software supports the workflow
on the host named in that column. No means the feature is absent there.
A dash means we lack a target-specific implementation or test to assess it.
The Kindle and Waveshare columns describe simulations. The X4 Pro column
describes a screen profile. None establishes physical device support.

| Workflow | Web | Desktop | Kindle PW5/PW6 simulator | Waveshare SD simulator | X4 Pro profile |
| --- | --- | --- | --- | --- | --- |
| Render an EPUB page | Yes | Yes | Yes | Yes | 480 × 800 reference |
| Reopen at the saved passage | Yes | Yes | Yes | Yes | Desktop profile only |
| [Library](roadmap.md#parity-after-round-eight) · favourites and finished marks | Yes | Yes | Yes | Yes | — |
| Find books | Text search and filters | Text search and filters | Next matching mark | Next matching mark | — |
| [Statistics](roadmap.md#parity-after-round-nine) · book, session and all books | Yes | Yes | Yes | Yes | — |
| Seven-day history | Yes | Yes | No | No | — |
| [KOReader and BookOrbit](sync.md) · reviewed position transfer | File exchange | Experimental CLI | Host edits offline save | Host edits mounted card | — |
| Automatic progress sync | No | No | No | No | — |
| [Tailscale](tailscale.md) · private shelf | Hosted shelf | OPDS client | Host copies EPUB | Host copies EPUB | — |
| [Typography](roadmap.md#parity-after-round-seven) · face, size, margin and spacing | Yes | Yes | Yes | Yes | Rendering only |
| User-installed fonts | No | Yes | No | No | — |
| [Dictionaries](dictionaries.md) · switch sources and repeat lookup | 4 per tab | 8 configured | 4 slots | 4 slots | — |

**Live services.** Sync tests use simulated passage maps and local servers.
Writes require a verified mapping. The shelf tests use local fixtures.
Live KOReader, BookOrbit and tailnet interoperability remain unverified.

## What the checks establish

| Evidence | What it covers |
| --- | --- |
| [Expected page turns](../tests/conformance/page-turns.txt) | Desktop and Web check fixed byte offsets and whether each command should count as a turn. |
| [Device comparison](../platforms/desktop/tests/device_parity.rs) | Kindle and Waveshare compare frames at matching geometry, saved anchors, statistics and controls. Both use the shared renderer, so agreement can miss a shared bug. |
| [Kindle verifier](../platforms/kindle/verify.py) and [Waveshare restart test](../platforms/esp32/tests/waveshare/resume.rs) | Restart, reopen and compare saved state using disposable storage. |
| [X4 Pro profile](../platforms/desktop/tests/native_resume.py) and [ESP32 verifier](../platforms/esp32/verify.py) | A desktop window can restart at portrait geometry. The headless firmware check compares one sample page against desktop. Neither exercises an X4 Pro board adapter. |

## Round thirteen verification plan

In progress from `32d280f`. Keep the baseline ratings above until the
checks pass. Separate a software workflow from its physical validation.

| Check | Evidence required |
| --- | --- |
| Interactive controls | Native keyboard and pointer input reach the filesystem adapters. |
| Correctness | A fixed passage, turn count and persisted settings survive restart. A deliberately incorrect result fails. |
| Consistency | Scripted and interactive runs use the same device code. Compare frames only at identical settings. |
| Recovery | A failed refresh, interrupted write or bad import leaves the last valid state usable. |

Replay one EPUB session at 480 × 800 with the shared device code. Turn
once, change type size, look up two words, restart and reopen. Verify a
hand-checked passage, one turn and the saved type size. Repeat with a
failed display update and confirm that the unseen page was never saved.
Deliberately introduce an incorrect anchor once to prove the test catches it.

Keep [physical qualification](architecture.md#next-hardware-tests) separate.
Record the exact model, build and observation before claiming a physical pass.
