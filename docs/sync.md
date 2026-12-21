# Review a KOReader or BookOrbit position

Sinopia can compare one saved EPUB position with a KOSync server or
BookOrbit. Use the desktop command below for either service. The
[simulator Connect menu](bookorbit.md) also supports BookOrbit and uses
the same guarded review. The terminal displays the raw pointer, while
the simulator shows percentages and available mapped coordinates.
Without a passage map you can compare progress without changing either
copy. A write requires an explicit decision and a mapping you have
independently checked in KOReader.

**Experimental.** Automated tests simulate verified captures and run
against disposable local servers. We have no verified client captures
to ship. An XPointer is opaque to Sinopia. Never relabel the synthetic
test table or trust a map supplied by a server. Try a disposable book,
account and copy of the save first.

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

The command requires a regular EPUB up to 64 MiB and its existing
canonical version 2 save. It does not migrate old keys or repair files.
If the SD reader recovered from a backup, save another turn on the reader
first to create a valid primary. Sync info displays stored coordinates.
The desktop command verifies that they point into the actual book.

## Compare positions

Build from the repository root before supplying credentials.

```sh
cargo build --locked -p sinopia --no-default-features --features networking --example sync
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
with the full MagicDNS name of your sync host. These commands omit the
passage map so you can inspect the remote position first.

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

The same map, review and undo rules apply in either mode. Keep the optional
TSV after the state directory and `--fat` last. Only the computer needs
tailnet access when reviewing a transferred Web or device save.

## Apply a verified passage

Follow the [client checks](../tools/koreader/VALIDATION.md#real-client-validation-still-required)
and [passage map format](../tools/koreader/kosync/HANDOFF.md#import-a-manually-verified-passage-map).
Add the trusted TSV path after the state directory. On SD, put `--fat`
last. This example uses a mounted card.

```sh
target/debug/examples/sync bookorbit https://books.example.org \
  /Volumes/CARD/Books/book.epub /Volumes/CARD/Sinopia verified.tsv --fat
```

To send progress, also set `SINOPIA_SYNC_DEVICE_ID` to a stable identifier
for the originating reader. BookOrbit requires `SINOPIA_SYNC_MODIFIED`
in Unix seconds for a push. Supply the time of the reading event. A copied
file's modification time or the current retry time may be misleading.
If the event time is unknown, leave it unset and skip the BookOrbit push.

- **keep** or Enter leaves both sides alone.
- **use** saves the verified remote anchor locally. Type **undo** at the
  next prompt to restore the previous save, or Enter to finish. The undo
  token expires on exit. This action never sends your position.
- **push** sends one verified local position. A mapped remote position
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
