# Sync KOReader progress

Use the same EPUB file on both sides. A renamed copy is fine. A repacked
edition can have a different KOReader fingerprint even when the text
matches. X4 Pro firmware automatically includes [pending reading
time](../platforms/esp32/x4-networking.md#send-reading-time-to-bookorbit)
for the current book when you manually sync with BookOrbit. Standard
KOSync only exchanges progress. Bookmarks stay local.

| Where you read | How to start | How to finish |
| --- | --- | --- |
| X4 Pro and other simulators, manual | [BookOrbit → Review KOReader sync](bookorbit.md#manual-sync) to compare or restore | Review again and confirm the upload when you want to send progress |
| Any simulator, optional synced session | [BookOrbit → Read with sync](bookorbit.md#read-with-sync) | Return to the library or BookOrbit to see the result |
| Desktop, manual | Press **K** while reading an EPUB or in the library and sign in to KOSync or BookOrbit | Review again and confirm a push to send your new position |
| Desktop, automatic | [Enable automatic sync](#sync-in-the-desktop-app) and open an EPUB | Return to the library, open another book or quit normally |
| Desktop, command line | [Launch one BookOrbit session](#read-on-desktop) | Close the window normally |
| [X4 Pro experimental firmware](../platforms/esp32/x4-networking.md) | Hold Home or tap page center → Sync | [Choose the server or reader position](../platforms/esp32/x4-networking.md#choose-which-passage-to-keep) and confirm. Cancel leaves both saves intact. |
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
readers. After an interrupted send, compare again before relying on a
position on another device.

## Sync in the desktop app

1. Open a library or EPUB and press **K** (**⌘K** on macOS). Opening
   settings works offline. Standard KOSync is the default. For BookOrbit,
   choose **Use BookOrbit** first. Choose **Set sync server** and enter
   the server origin without an API path. **Remember sync server** saves
   the origin and protocol in `koreader-sync.conf`. Use **Server settings**
   to change an existing configuration.
2. Sign in with the KOReader account used on the other reader. Use
   **Review** to compare the passages. If they differ, choose which save
   to keep. An upload requires confirmation. For a local restore, you
   can undo before leaving the review.
3. For future Mac launches, choose **Save login in Keychain**. This
   stores the KOReader login in the local macOS Keychain. The settings
   folder gets a random reference in `koreader-login-v1`. The item is
   bound to this profile, protocol and origin. OPDS credentials stay
   separate and in memory. Other desktop platforms use session logins.
4. Choose **Automatic sync → Turn on** to opt in for EPUBs opened from
   then on. With a Keychain login, the choice survives a restart.
   Otherwise it lasts until you quit. Saving a session login resets
   this choice, so turn it on again after saving.

The Mac window subtitle shows progress. You can also press **K** to
check the current state. Automatic sync uses the desktop networking
feature. Text files, exports and explicit `--page` or `--chapter` starts
stay local. The command-line wrapper below manages its own sync session.

| Status | What to expect |
| --- | --- |
| Checking progress | Read immediately. An early turn stays on screen. If the opening comparison agrees, the saved turn remains eligible to send on close. |
| Retrying sync | A temporary connection failure gets one more attempt after 250 ms. A send checks the remote passage again first. |
| Resumed from KOReader / Sync ready | A supported remote passage was restored or the check finished without a move. |
| Will sync on close | Your progress is local. Closing the book triggers another comparison before upload. |
| Progress queued | Another book is still sending. You can keep reading while saved books are checked in order. |
| Pending progress | From the library choose **K → Pending sync**. Select a book to retry, review or open it, or choose **Retry all pending positions** for several books. |
| Sending progress / Progress synced | Wait for verification before opening the same book elsewhere. Normal quit allows up to five seconds. A second quit skips the wait. |
| Sync offline | Keep reading. When online, retry from the library or reopen the original EPUB and close it to check your saved edit. |
| Progress differs / Reading locally | Press **K → Review**. Compare the excerpts before choosing a save. A manual check takes over for this opening. |
| Sync paused / Sync unavailable | Check the server, login and local storage. If macOS denies Keychain access, you can sign in for this session. |

An [unsaved local passage](../README.md#recover-a-desktop-position)
pauses uploads. Retry the local save first. If a server accepted a send
but its reply was lost, the retry checks for that exact position from
the same device before considering another upload. A changed revision
requires review.

### Recover an interrupted upload

Use the same EPUB and KOReader account on each reader. BookOrbit sync
does not require mounting a reader. If a library title groups several
EPUBs, choose the file used on the other reader. Repacked EPUBs can
share a local save but have different KOReader fingerprints.

If you quit before verification, sign back in to the same server and
enable automatic sync. From the library choose **K → Pending sync**
or **⌘E → Pending sync**. The list appears when there are outstanding
uploads. Browsing it stays local.

- **Retry saved position** checks the original EPUB, local save and last
  agreed server revision without opening the reader. An interrupted first
  upload can resume if the server still has no position. A retry never
  restores over a local save.
- **Retry all pending positions** checks one book at a time. **Stop
  retrying** leaves unfinished uploads pending. A request already sent
  may complete. Check its result before reading elsewhere.
- For books outside the library, choose **Locate original EPUB and retry**.
  If the file stamp changed, even after a move, or both readers advanced,
  open the intended book and use **K → Review** to compare passages.
- **Forget pending upload** asks for confirmation. It keeps the local
  passage and leaves the server alone. Automatic sync pauses at that
  position until a new save or a successful manual agreement.

An open book does not poll another device for changes.

On the shelf, select an EPUB and press **⌘E → Local and KOReader
positions** to compare the Desktop passage with the last confirmed
agreement for the current account, server, protocol and EPUB fingerprint.
This reads a local record. It does not poll the server. Choose **Open
KOReader review** for a current comparison. A later local edit, including
a position copied from a mounted reader, does not replace that agreement.
The [offline exchange](../README.md#reader-exchange) also works without
a KOReader account.

Turn **Automatic sync** off to end automatic checks. **Forget Keychain
login** keeps the current session signed in for manual use. Signing out
disconnects the saved login. If removal fails, check **Sinopia KOReader
Sync** in Keychain Access. Changing the server or protocol signs you out.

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
