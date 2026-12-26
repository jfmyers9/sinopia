# Sync KOReader progress through BookOrbit

Use the same EPUB file on both sides. A renamed copy is fine. A repacked
edition can have a different KOReader fingerprint even when the text
matches. Statistics, credentials and bookmarks stay local.

| Where you read | How to start | How to finish |
| --- | --- | --- |
| X4 Pro and other simulators, manual | [BookOrbit → Review KOReader sync](bookorbit.md#manual-sync) to compare or restore | Review again and confirm the upload when you want to send progress |
| Any simulator, optional synced session | [BookOrbit → Read with sync](bookorbit.md#read-with-sync) | Return to the library or BookOrbit to see the result |
| Desktop, manual | Press **K** while reading an EPUB or in the library and sign in to KOSync or BookOrbit | Review again and confirm a push to send your new position |
| Desktop, optional synced session | [Launch the reader with sync](#read-on-desktop) | Close the window normally |
| [X4 Pro experimental firmware](../platforms/esp32/x4-networking.md) | Page center → KOReader Sync → Check progress | [Choose the server or reader position](../platforms/esp32/x4-networking.md#choose-which-passage-to-keep) and confirm. Cancel leaves both saves intact. |
| Web on the BookOrbit HTTPS origin | Reading settings → KOReader Sync → Sign in and compare | With automatic sync enabled, choose Finish reading and sync |

**Supported locations need no map.** Sinopia translates KOReader text
XPointers to chapter and byte offsets using the EPUB itself. This works
across font sizes. The receiving reader can show the start of the page
containing the passage. See the [crengine checks](../tools/koreader/VALIDATION.md#independent-crengine-check)
for the sample EPUB. Other DOM structures, whitespace normalization,
generated text and non-linear content may not map. When offered a
percentage estimate, check the excerpt before jumping. It can only
replace the local save after an explicit choice.

**Automatic sync is opt-in.** On a fresh book, a supported position can
be restored before reading. A local save still at the agreed position
can follow remote changes. If two saves disagree without that baseline,
compare them first. The host checks for a changed record before sending
a new turn. Neither the percentage nor the newest timestamp decides a
conflict. Keep one writer per book. There is no atomic transaction across
readers, and no retry queue. If a send is interrupted, compare again.

## Read on Desktop

Build the default reader and its companion command. Set `SINOPIA_SYNC_USER`
and `SINOPIA_SYNC_PASSWORD` for the KOReader account in the process
environment. Use a trusted server. Choose the same progress directory on
every launch. Set `SINOPIA_SYNC_DEVICE_ID` to distinguish multiple desktops.

```sh
cargo build --locked -p sinopia --bin sinopia --example sync
target/debug/examples/sync --read bookorbit https://books.example.org book.epub ./state
```

The command checks progress before opening the native window. If sync
is unavailable it reports the problem and starts the reader locally.
A changed position is eligible for upload only after a successful
synced opening and clean exit. Use the review commands below to resolve
conflicts. Use a disposable book and account for a first trial.

## Choose the save

Turn a page to create a save. Close the reader and stop other writers.
Use the **same EPUB bytes** on both sides. A repack can retain the local
BookId while changing KOReader's binary fingerprint. Back up the state
directory before starting.

| Host | EPUB and state directory | After review |
| --- | --- | --- |
| [Desktop](../README.md#local-reading-progress) | Use the book and its progress directory, for example `$SINOPIA_PROGRESS_DIR` if configured. | Reopen the book normally, without a page or chapter override. |
| [Web](../platforms/web/README.md) | Download progress into a dedicated folder. Use the original EPUB and the folder containing `<BookId>.position`. Keep the exact filename. | Import the reviewed position into the same open book, compare the passage and confirm. Avoid navigating between export and import. |
| [Kindle simulator](../platforms/kindle/README.md) | Exit the simulator. Use its EPUB and state directory. | Restart the simulator. Compare **Sync info** in book actions and open the selected book. |
| [ESP32-S3](../platforms/esp32/README.md) | Shut down before removing the card. Mount it on the computer. Use the card's EPUB, its `Sinopia` directory and `--fat`. | Eject safely, insert with power off and restart. Check **Sync info** and the text at the saved anchor. |

Manual review requires a regular EPUB up to 64 MiB and its existing
canonical version 2 save. It does not migrate old keys or repair files.
If the SD reader recovered from a backup, save another turn on the reader
first to create a valid primary. Sync info displays stored coordinates.
The desktop command verifies that they point into the actual book.

## Compare positions

Build from the repository root before supplying credentials.

```sh
cargo build --locked -p sinopia --example sync
target/debug/examples/sync --help
```

Set `SINOPIA_SYNC_USER` and `SINOPIA_SYNC_PASSWORD` for the sync account
in the process environment, for example through a secret manager. Use
a trusted service. The protocol sends a reusable password digest. Keep
it out of URLs, arguments and logs. No OPDS credentials are read.
Clear the variables after use.

Choose one of these commands, replacing the example origin and paths.
Use a bare HTTPS origin. The command adds the BookOrbit route itself.
Plain HTTP is limited to a literal loopback address with an explicit port
for testing. Redirects are refused.

```sh
target/debug/examples/sync kosync https://sync.example.org book.epub ./state
target/debug/examples/sync bookorbit https://books.example.org book.epub ./state
```

The command authenticates, pulls a record and shows the BookId, binary
fingerprint, zero-based chapter, normalized UTF-8 byte offset and available
remote details. The local fraction counts normalized Unicode characters
across the whole book. Percentages and timestamps never pick a winner.

## Review over Tailscale

Use a computer already connected to the tailnet and a trusted KOSync
or BookOrbit service reachable over HTTPS there. The [private shelf](../tools/tailnet/README.md)
serves books and the Web reader. It does not provide a sync endpoint.
Keep sync credentials and progress files outside the shared shelf.

Put `--tailscale` **before** the service name. Replace the example names
with the full MagicDNS name of your sync host. Choose **keep** after the comparison to leave both saves unchanged.

```sh
target/debug/examples/sync --tailscale kosync https://sync.example.ts.net book.epub ./state
target/debug/examples/sync --tailscale bookorbit https://books.example.ts.net:8443 book.epub ./state
```

Use exactly `https://machine.tailnet.ts.net` with an optional decimal port
from 1 to 65535, without leading zeros. Each of the first two labels has
1–63 lowercase ASCII letters, digits or internal hyphens. Omit the trailing
slash, service path, user information, query and fragment. Short names,
IP addresses, encoded characters and whitespace are rejected.

The command checks the original spelling and constructs the restricted
client before reading sync credentials. The same client handles authentication,
pull, confirmation and any explicit push. It must accept the destination
and verify HTTPS. A failure stops the review without falling back to the
ordinary client. Check host connectivity and the service origin before
starting a fresh review. Omitting `--tailscale` uses ordinary sync even
for a `.ts.net` name.

The same review and undo rules apply in either mode. Only the computer
needs tailnet access when reviewing a transferred Web or device save.

## Apply a verified passage

Normally omit the TSV. Review the local and remote excerpts and the
document ID. An optional, [manually checked map](../tools/koreader/kosync/HANDOFF.md#import-a-manually-verified-passage-map)
can override automatic conversion for this review. Use only captures
you have verified for these exact EPUB bytes. A supplied map is
authoritative. If it lacks a location, the command will not guess.
Keep the optional TSV after the state directory and `--fat` last.

```sh
target/debug/examples/sync bookorbit https://books.example.org \
  /Volumes/CARD/Books/book.epub /Volumes/CARD/Sinopia --fat
```

To send progress, also set `SINOPIA_SYNC_DEVICE_ID` to a stable identifier
for the originating reader. BookOrbit requires `SINOPIA_SYNC_MODIFIED`
in Unix seconds for a push. Supply the time of the reading event. A copied
file's modification time or the current retry time may be misleading.
If the event time is unknown, leave it unset and skip the BookOrbit push.

- **keep** or Enter leaves both sides alone.
- **use** saves the exact remote anchor locally. **near** is a separate
  choice offered only for a percentage estimate. Type **undo** at the
  next prompt to restore the previous save, or Enter to finish. The undo
  token expires on exit. Neither action sends your position.
- **push** sends one mapped local position. A mapped remote position
  or an explicitly empty server record is required. Check a fresh pull
  for agreement, especially after a timeout or an older BookOrbit event.
  No book is uploaded or registered.

A changed file, missing passage, ambiguous map or changed server record
blocks the affected action. Start a new review after a failure. There is
no automatic retry or atomic transaction across hosts. A concurrent
writer could still change progress between the final check and the write.
This workflow transfers only progress. Statistics, bookmarks, credentials,
fonts and reading events are never copied between readers.

## Reproduce the offline tests

After building the example above, run the following from the repository
root. Ordinary sync tests start temporary HTTP servers on loopback.
The [Tailscale tests](../platforms/desktop/examples/sync/tailscale_tests.rs)
use in-memory HTTP responses for both service profiles and test rejection
before client creation. They do not contact a tailnet or exercise live DNS
and TLS.

```sh
cargo test --locked -p sinopia --no-default-features --features networking --example sync
python3 platforms/desktop/tests/sync_review.py -v
cargo test --locked --manifest-path tools/koreader/kosync/Cargo.toml
```
