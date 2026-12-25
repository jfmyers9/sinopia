# Read from a private Tailscale shelf

Use a computer running Tailscale to share selected EPUBs. A second
computer can import them with Sinopia, and a browser on the tailnet
can open the same books. An offline Kindle simulator or ESP32 reader
can use a checked copy. For an existing private OPDS or sync service,
skip straight to [desktop access](#desktop-access).
The X4 Pro's experimental `x4-tailnet` firmware supports [manual sync
and private BookOrbit downloads](../platforms/esp32/x4-networking.md).
Catalog access uses a separate login and a round 32 or later build.

## Share selected books

Use a trusted, enrolled computer with [MagicDNS](https://tailscale.com/docs/features/magicdns)
and [HTTPS](https://tailscale.com/docs/how-to/set-up-https-certificates)
enabled. Choose a dedicated machine name. HTTPS certificates can disclose
the machine's full name in public certificate transparency logs. Check
your tailnet policy and existing Serve configuration first. Every user
who can reach this shelf can download every selected book. Local processes
on the publishing machine can access the loopback server too.

From the repository root, build the [Web reader](../platforms/web/README.md)
and point the publisher at one or more EPUBs you intend to share. Replace
`books.example.ts.net` with this computer's full MagicDNS name. Supply
the hostname without a scheme, port or path.

```sh
./platforms/web/build.sh
python3 -B tools/tailnet/share.py --host books.example.ts.net examples/the-tide-clock.epub
```

This starts a read-only HTTP service on `127.0.0.1:8787`. You can check
the reader locally there. The process does not sign in to Tailscale or
modify its settings. In another terminal, use the
[Tailscale Serve CLI](https://tailscale.com/docs/reference/tailscale-cli/serve)
to proxy the local port over HTTPS. Choose a free Serve root on port 443.
Keep the shelf private and leave public Funnel access disabled.

```sh
tailscale serve status
tailscale serve --https=443 http://127.0.0.1:8787
```

Open the HTTPS URL Serve reports. Stop the foreground proxy and the
publisher with Ctrl-C when finished. Check `tailscale serve status` again.
If you change the local port with `--port`, change the proxy target too.
Restart the publisher to change the selection.

The publisher copies a trusted Web build, including the two bundled
samples, and 1–64 selected EPUBs to a private temporary directory.
Allow 64 MiB per book and 512 MiB total, plus Web assets. Choose regular
files without symbolic or hard links. Catalog titles come from the
filenames. The EPUB bytes include any metadata and annotations embedded
in the book. Other files, account settings, statistics and position saves
are excluded. Only use a Web build you trust. The host serves its code
to everyone who opens the reader.

## Read in a browser

Open `https://books.example.ts.net/` on a device that can reach the
publisher. Choose **Library → Shared shelf**, then **Open** beside a
book. Choose **Library → Add current book** to keep a local browser
copy. The book can reopen without the shelf once the reader is loaded.
A fresh page load still needs the Web app. Local storage belongs to the
site and browser profile.

The browser requests the catalog and book on the same origin without
sending credentials or following redirects. Browser DNS, HTTPS and
tailnet routing are supplied by the device. The Web app cannot verify
the network route or detect public sharing. Only open a trusted site.

## Desktop access

Build the networking feature. From the receiving computer, choose an
existing local destination and the HTTPS address of the OPDS feed.

```sh
cargo build --locked -p sinopia --no-default-features --features networking
mkdir -p ./downloads
target/debug/sinopia --tailscale-opds https://books.example.ts.net/opds.xml ./downloads
```

Choose the number of a book, enter an unused filename such as
`Clock.epub`, then enter `q` to quit. The import checks that the EPUB is
readable before publishing it. Use a windowed reader to open the result.
The bundled shelf has no application account. Leave `SINOPIA_OPDS_USER`
and `SINOPIA_OPDS_PASSWORD` unset for it. For a separate private
[BookOrbit catalog](networking.md#bookorbit-catalog-search-and-import),
use its OPDS path and credentials instead.

For a [Kindle simulator](../platforms/kindle/README.md) or
[ESP32-S3 reader](../platforms/esp32/README.md), stage into an existing
local folder with the embedded reader checks enabled.

```sh
target/debug/sinopia --tailscale-device https://books.example.ts.net/opds.xml ./downloads
```

With the reader stopped, transfer only the completed EPUB to its books
directory. Copy under a temporary `.part` name and compare the bytes
before renaming to an unused `.epub` name. The device keeps its own
progress and history. It has no Tailscale keys or VPN client.

## Sync a position

The shelf is read-only. For progress, use a separate KOSync or BookOrbit
service on your tailnet. Follow the [sync guide](sync.md) for account
variables, optional passage maps and single-writer instructions.
Insert `--tailscale` before the service name. Choose **keep** to
compare without writing.

```sh
target/debug/examples/sync --tailscale bookorbit https://sync.example.ts.net ./downloads/Clock.epub ./state
```

## Connection checks

The restricted desktop commands pin the HTTPS hostname and effective
port across catalog pages, search, downloads and sync requests. They
accept full machine names under a single `.ts.net` tailnet label.
The HTTP client checks the socket addresses returned by the system
resolver against the [Tailscale address ranges](https://tailscale.com/docs/concepts/ip-and-dns-addresses)
`100.64.0.0/10` and `fd7a:115c:a1e0::/48`. It rejects mixed answers.
It keeps the hostname for TLS verification. Address ranges alone cannot
establish tailnet membership or authorization.

- If the host is unavailable, check the full name, host Tailscale
  connection, access policy and the publisher's local port.
- For a TLS failure, check the HTTPS name and certificate on the host.
- If a download leaves the catalog origin, serve the EPUB from the
  same HTTPS origin. The restricted client has no public fallback.
- For access denied errors on an existing service, check the service
  account separately from the tailnet route.

The [local verification suite](../tools/tailnet/README.md) uses disposable
loopback services and injected resolver results. Live tailnet routing,
certificate provisioning and physical devices need separate validation.
