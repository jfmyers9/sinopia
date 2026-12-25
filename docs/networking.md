# Desktop OPDS and HTTP

The desktop package includes `networking` by default. To compile without
window libraries, add `--no-default-features --features networking`
before the argument separator. For an interactive catalog, see
[BookOrbit in the simulator](bookorbit.md) or [Web library import](../platforms/web/README.md#import-from-bookorbit).
Both of those surfaces limit downloads to their catalog origin.

## BookOrbit catalog, search and import

Run `sinopia --opds URL DIRECTORY` with an existing library directory.
This terminal command works without a window or display server.
For the synthetic loopback fixture, use its assigned port and test
credentials. For an authorized BookOrbit instance, use the HTTPS URL shown
under Settings → OPDS, typically `/api/v1/opds`. Set
`SINOPIA_OPDS_USER` and `SINOPIA_OPDS_PASSWORD` in the process
environment if authentication is required. BookOrbit issues separate OPDS
credentials. [BookOrbit OPDS settings and accounts](https://github.com/bookorbit/bookorbit-site/blob/main/src/content/docs/opds.md)

```sh
cargo run --locked -p sinopia \
  -- --opds https://books.example.invalid/api/v1/opds /path/to/library
```

Select a catalog entry, **Next page** or **Previous page**, then a listed
EPUB. Give the download a local basename such as `The Tide Clock.epub`.
Enter `f` to filter the loaded page locally. When the catalog advertises
search, enter `s` to send a separate query to the catalog. Browse and
import from the results using the same numbered choices. A blank catalog
search or filename returns to the menu. Enter `r` to return to the catalog
root or `q` to quit. EOF exits at any prompt. Input lines are limited to
4,096 bytes including the line ending.

After import, open the printed path offline. For example, export a page
without the networking or window features.

```sh
cargo run --locked -p sinopia --no-default-features \
  -- "/path/to/library/The Tide Clock.epub" --output page.pgm
```

Desktop hosts can call `sinopia::networking::run_opds(endpoint, library)`
with a URL string and directory path. To cancel active transfers, pass
a shared `&Cancellation` as the third argument to `run_opds_with_cancel`.
The [opds example](../platforms/desktop/examples/opds.rs) runs the same
menu and installs a Ctrl-C handler that signals this token. The library
leaves signal handling to the caller. Cancellation takes effect at the next
transfer check. A pending terminal read still needs input or EOF.

```sh
cargo run --locked -p sinopia \
  --example opds -- https://books.example.invalid/api/v1/opds /path/to/library
```

The client follows Atom subsection links, along with feed-level next,
previous and up links when present. It resolves relative links against
the final response URL and supports `xml:base`. It lists each advertised
EPUB file separately. Compatibility is based on BookOrbit's published
service and synthetic local fixtures.
[BookOrbit feed generation](https://github.com/bookorbit/bookorbit/blob/main/server/src/modules/opds/opds.service.ts)

Search uses a feed-level Atom `rel="search"` link with an inline template,
or fetches an advertised OpenSearch 1.1 description when the page offers
one. It supports GET templates for Atom results with one `{searchTerms}`
placeholder in a query parameter value. Terms are form-encoded and capped
at 512 UTF-8 bytes after trimming. A page without a supported advertisement
remains browsable. Description fetches, results and redirects stay on the
catalog origin. Descriptions use the same byte and XML node caps as feeds
and share a deadline with the first result page.

Catalog navigation stays on the origin configured in `Catalog::new`.
Acquisition may use another origin, and drops Basic credentials on an
origin change, including a port change. Credentials stay absent if the
redirect chain returns to the catalog origin. Each GET follows at most
five redirects and HTTPS cannot downgrade. The connector accepts plain
HTTP on literal loopback IPs for local fixtures. HTTPS checks the
certificate chain and hostname against public roots by default.
`Client::with_ca_pem` can explicitly trust a private CA instead. The
connector uses host routing and DNS with environment proxies disabled.

### Filter the current page

In either import mode or the example, enter `f` and type words from the
title or authors. Enter `f` again with a blank line to clear. This works
on any loaded page, including search results, without sending a request.
The [shared library matcher](../crates/sinopia-storage/src/library/search.rs)
checks every whitespace-separated word, ignoring case. Words can match
different authors or the title in any order. For example, `été åsa` matches
*Été* by Åsa. OPDS entries have no local filename. The matcher skips
link URLs and edition labels.

Visible choices keep their original numbers, including separate numbers
for each EPUB edition. Hidden choices cannot be selected. Up, Previous
page and Next page remain available when advertised, even with no matches.
A successful page change clears the filter. It stays active after an
import, a failed request or a blank line at the save or search prompt.

The filter accepts up to 512 UTF-8 bytes after trimming. Control characters
and longer queries leave the previous filter in place. The menu scans up
to 256 entries per redraw and checks cancellation between entries. Each
entry has at most 16 authors and 16 links of each supported kind. Filtering
uses the existing page and one numbered list of borrowed links or hidden
slots. Ctrl-C signals cancellation in the command and example. A pending
terminal read still needs input or EOF.

### Portable search policy

The desktop `networking` feature enables
[`sinopia-reader/opds`](../crates/sinopia-reader/src/opds.rs).
`SearchTerms::new` trims and validates the input before a description
request. The host bounds the raw input, resolves the advertised URL and
passes both the original template and the parsed query component to
`QueryTemplate::parse`. Checking both catches extra placeholders that URL
normalization could remove. The host sets the expanded query through its
URL library and applies the usual origin and credential rules.

The portable code borrows the inputs and uses constant working storage
plus the caller's output buffer. `QueryTemplate::expand` measures the
encoded length before writing. A short buffer stays untouched. The two
passes over the terms each cover at most 512 bytes and produce at most
1,536 encoded bytes plus the fixed query parameters. Desktop supplies
a 4,096-byte stack buffer and deducts the rest of the resolved URL from
the available capacity. This bound excludes the host URL, XML and HTTP
allocations. The host checks cancellation between synchronous operations.

### Handoff to the library (B)

Call `Catalog::import(&link.url, library_dir, basename, &cancel)` on a
worker and pass the returned `PathBuf` to the local reader or rescan the
existing `Folder`. The caller supplies a basename made from ASCII
letters, digits, spaces, hyphens and underscores plus `.epub`. The code
ignores filenames supplied by the server. Point it at a directory the
user controls. The existing `Publication` loader validates package
metadata and reads each spine item to check that the reader can decode the
book, using bounded per-item memory and a total archive-read budget.
Validation covers package data and the reading spine.

The transfer writes to a unique same-directory `.part` file that the
library scanner skips. After successful validation and file sync, it
publishes the original bytes without replacing an existing destination.
Transfer errors, cancellation and validation errors remove the temporary
file. A process killed abruptly can leave an ignored `.part` file.
The filesystem must support the no-clobber operation used by
`tempfile`. Test the actual mount before promising direct import to a FAT
microSD card. A validated file can also be imported into a desktop
directory and copied to the card through the existing offline workflow.

<a name="stage-an-epub-for-kindle-or-waveshare"></a>

### Stage an EPUB for Kindle or the ESP32-S3 reader

Use `--opds-device` with an existing local staging directory. It offers
the same catalog menu, credentials and download safeguards as `--opds`.
Ordinary imports keep the desktop limits and chapter checks.

```sh
cargo run --locked -p sinopia \
  -- --opds-device https://books.example.invalid/api/v1/opds /path/to/staging
```

The terminal entry point is `run_device_opds_with_cancel(endpoint, library, &cancel)`.
For a single download use
`Catalog::import_for(ImportTarget::Device, &link.url, library, basename, &cancel)`.
Before publishing, the importer reads the open temporary file under
[`Limits::embedded()` package limits](architecture.md#memory-limits).
It skips empty spine items and renders the first readable page at 24 pixels
with each bundled face. Both Liberation Sans and Liberation Serif must
produce nonblank text and visible ink. The importer drops the Sans reader
before opening the default Serif reader, reusing one 480 × 800 Mono1
frame (48,000 bytes). It then releases the frame and advances through
the remaining pages once in Serif to check layout, decoding and chapter
CRCs. The reader streams chapters up to 8 MiB each, including chapters
over the 64 KiB whole-chapter collection limit.

Validation checks cancellation and the shared deadline between faces,
between pages and on archive reads. Both layouts share the same 256 MiB
archive-read budget, including repeated reads of the opening page.
Large books may exhaust the import deadline during layout.
On failure, the menu reports the error and the temporary file is removed.
An existing destination, including a symlink, is never replaced.

Only the first page is rendered. Later Sans pages, other screen sizes,
custom typography, glyph coverage, optional navigation, non-spine assets,
hardware memory and card filesystems remain unverified.
Staging uses no saved paths, progress, settings or caches.
It leaves copying the file to the device as a separate step.

### KOReader and BookOrbit

Use the [desktop sync example](sync.md) for a manual review. Its
[transport](../platforms/desktop/examples/sync/transport.rs) pins the
three protocol routes to one user-selected origin, rejects redirects and
uses a separate account from OPDS. It checks the parsed headers before
copying the body and limits each exchange to ten seconds, 16 KiB per
body, 64 headers and 8 KiB of combined header names and values.

The [networking integration suite](../platforms/desktop/tests/networking.rs)
uses a test-only adapter to run a BookOrbit pull, recheck and explicit
push against a disposable loopback server. It uses synthetic credentials
and positions. The simulator starts a review only when you choose a saved book in
**Connect**. Ordinary page turns never start this exchange.

Use a separate `Client` for the sync account and pass the method,
absolute URI, caller-owned headers and bytes as an
`http::Request<Vec<u8>>`. `Client::send(request, Limits::SYNC, &cancel)`
returns `http::Response<Vec<u8>>`, including status, headers and body
for 3xx and error statuses. `networking::http` re-exports the HTTP types.
A fake sender can use the same request and response types. Example shape
for an already constructed request:

```rust
use sinopia::networking::{Cancellation, Client, Error, Limits, http};

fn exchange(
    client: &Client,
    request: http::Request<Vec<u8>>,
    cancellation: &Cancellation,
) -> Result<http::Response<Vec<u8>>, Error> {
    client.send(request, Limits::SYNC, cancellation)
}
```

The transport does one exchange without following redirects. Build
requests from the configured sync endpoint and use `Limits::SYNC` or
a stricter limit. The parser, sync credentials, document matching,
retry/conflict behavior, and any authorization to write progress belong
to the sync caller. Treat URLs containing opaque tokens, headers and
bodies as private. Keep dependency wire logging disabled in the consuming
application.

### Bounds and verification

Sync defaults to 64 KiB in either direction and 10 seconds. Catalog pages
default to 1 MiB and 15 seconds with independent XML node and record caps.
EPUB transfers default to 64 MiB and 120 seconds, with one deadline across
redirects, streaming and validation. The client caps HTTP headers and URL
length and has separate DNS, connect and response header timeouts.
Cancellation is cooperative between synchronous calls, body reads and
validation reads. If a peer stalls mid-body, cancellation may wait for the
current read to return or the deadline to expire.

```sh
cargo test --locked --offline -p sinopia-reader --no-default-features --features opds
cargo check --locked --offline -p sinopia-reader --no-default-features --features opds --target thumbv7em-none-eabi
cargo test --locked -p sinopia --no-default-features --features networking --test networking
cargo clippy --locked -p sinopia --all-targets --all-features -- -D warnings
```

The integration tests bind ephemeral loopback ports and use only
synthetic credentials and the committed EPUB fixture. They check the
catalog path from navigation to pagination to byte-for-byte import,
library rescan and headless export after the server shuts down.
Scripted terminal tests check Unicode filtering, hidden and restored
numbers, empty matches, pagination and cancelled prompts in local fixtures.
They verify the request sequence for both ordinary and device imports.
Search fixtures cover inline and description links, encoded
UTF-8 queries, paginated results, import, unsupported advertisements and
origin restrictions. Other coverage includes bounded response bodies,
cancellation in flight, stalled reads, invalid paths and failed
acquisitions. A separate local HTTPS smoke test used a generated test CA
to verify successful trust, rejection of an unknown CA and a wrong
hostname, and downgrade rejection.

Device tests use Python 3's standard `zipfile` module to repack the fixture.
They cover excessive package metadata, an oversized grapheme, a malformed
later chapter, an empty leading item and a destination created during
download. Two more fixtures fit a single letter on the first page in only
one face each. Device staging rejects both and ordinary import accepts both.
The long-chapter test allows 384 KiB of peak live Rust heap on
the importing thread for 540,000 bytes of expanded text. This fixture
measurement includes the frame and excludes fixture generation, client
construction, the server thread, TLS, static font bytes and stack space.

## Tailscale over the desktop host

See the [private shelf guide](tailscale.md) for the publisher, Web access,
restricted desktop downloads, device staging and sync commands. The
[Tailscale client](../platforms/desktop/src/networking/tailscale.rs) checks
the resolved addresses used for connection and pins one HTTPS origin.
This additional policy is opt-in. Use `--tailscale-opds`,
`--tailscale-device` or `--tailscale` in the sync example. The ordinary
commands retain their existing redirect and download policies.

A host joined to the tailnet can use the same HTTPS client with an
authorized BookOrbit or sync endpoint. With MagicDNS and Tailscale Serve,
use the full HTTPS hostname covered by the certificate, such as
`https://books.example-tailnet.ts.net/api/v1/opds`. Host access rules and
BookOrbit application permissions apply independently. The reader has the
host's tailnet reachability. [MagicDNS](https://tailscale.com/docs/features/magicdns)
[Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve)

For a future authorized trial, use a disposable host and a synthetic
BookOrbit-shaped service in an isolated tailnet.

1. First replay navigation, import and mock sync on loopback. Serve the
   same routes through an existing private HTTPS endpoint on the trial
   host, with access granted to the trial desktop.
2. Verify the full name with the system resolver. On macOS use
   `dscacheutil -q host -a name <hostname>`. Check reachability with
   `tailscale ping <hostname>` and record direct or relayed status.
   Ping diagnoses the path. The example's HTTPS request checks the port,
   certificate, HTTP service and OPDS credentials.
   [Tailscale DNS checks](https://tailscale.com/docs/reference/dns-in-tailscale)
   [Tailscale ping types](https://tailscale.com/docs/reference/ping-types)
3. Run the same two-page and byte-for-byte import trace through HTTPS.
   Test an authorized route with a wrong application password, a route
   denied by the trial tailnet policy, and a valid route using a wrong TLS
   hostname. Record their distinct outcomes. Test mock sync with its own
   account and synthetic progress. Repeat after reconnecting the host.
4. Record IP reachability, first-request latency and read and import
   results for direct and relayed paths. Record status and error
   categories with credentials, request bodies and link tokens omitted.

Validation in this round used loopback fixtures. Host Tailscale reachability
and native board behavior remain to be measured in the trial.

## Native ESP32-S3 feasibility

The [standalone probe](../platforms/esp32/tailnet/README.md) exercises
client lifecycle, route selection and a verified TLS exchange inside QEMU.
The experimental [reader transport](../platforms/esp32/x4-networking.md)
uses the same TLS setup for a manual BookOrbit or standard KOSync progress GET. Real
enrollment and radio measurements require an authorized device trial.

Test ordinary Wi-Fi and HTTPS first. ESP-IDF's HTTP client supports
streaming and certificate verification with a supplied root or the
ESP x509 bundle. The existing board workspace uses ESP-IDF 5.5.5 and
assumes 16 MiB flash and 8 MiB PSRAM. Measure internal heap and contiguous
allocations as well as PSRAM. Wi-Fi, TLS, and the existing 48,000-byte
Mono1 frame compete for different memory pools.
[ESP HTTP Client](https://docs.espressif.com/projects/esp-idf/en/latest/esp32s3/api-reference/protocols/esp_http_client.html)
[Board configuration](../platforms/esp32/README.md)

MicroLink is an unofficial beta ESP-IDF component. Its maintainer reports
ESP32-S3 testing with 8 MiB PSRAM and ESP-IDF 5.3, including direct
connections. It has outbound tunnel TCP and DERP relay support. Its peer
table is bounded, resolver performs local peer-name lookup, and it lacks
MagicDNS service, HTTPS certificate provisioning, and acceptance of
other nodes' subnet routes. The reader must still verify the application
server's HTTPS hostname and certificate over the tunnel. An HTTPS client
therefore needs a way to select the tunnel socket while retaining the
certificate hostname and SNI. Confirm that integration before budgeting
a native OPDS or sync feature. [MicroLink status and supported APIs](https://github.com/CamM2325/microlink)

1. Record the board revision, flash/PSRAM/partition layout, baseline
   binary size, minimum internal free heap, largest internal free block,
   PSRAM use, button-to-frame latency and sleep current. Repeat during
   book open, page turn and SD I/O with the offline firmware.
2. In a separate authorized board trial, use local Wi-Fi and verified
   HTTPS with the same fixtures. Run the two-page browse, successful and
   interrupted SD imports, rejected credentials and reconnection.
   Measure cold connection latency, transfer time, energy per import or
   sync, and minimum heap and largest block during these operations.
3. Pin a MicroLink revision and repeat over an isolated trial tailnet
   with one service peer. Test direct then relay paths with controlled
   transport conditions and exercise a peer list at the configured
   capacity. Record flash deltas, both heap pools, stack high-water
   marks and latency. Use a synthetic sync route and a verified TLS
   hostname in both cases.
4. Open a book, suspend mid-request, wake and verify the same passage
   and responsive buttons. Repeat across a board reboot, Wi-Fi loss,
   network changes, credential expiry and revocation. Verify that
   enrollment and credential storage can be recovered or cleared
   without exposing the test keys or interfering with offline reading.

Compare results with the offline baseline and board memory and power
budgets before considering rollout. Host access remains available if
the native trial is unsuitable. An authenticated LAN gateway could
serve the same HTTPS interface to the reader while holding the tailnet
identity at the gateway. That model needs a reachable trusted gateway
and testing of its own certificate, access policy and offline failure
behavior.
