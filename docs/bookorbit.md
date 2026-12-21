# Connected reading with BookOrbit

## Try it without an account

From the repository root, build the simulator with networking and launch
a disposable catalog on this computer. Python 3.10 or newer is required.

```sh
cargo build --locked -p sinopia --features networking --example simulator
python3 -B tests/conformance/bookorbit.py --play x4-pro
```

1. Press **C** or click **Connect**. Choose **Browse OPDS**.
2. Select *The Tide Clock*. Move down from **Cancel** to **Download and
   open** and press **Enter**. The new book opens immediately.
3. Turn a page with **Right**. Press **C**, choose **Review KOReader sync**
   and select the saved book.
4. Compare the local and remote positions. The demo offers **Keep**.
   Choose it and continue to the book. Quit with **Q**.

The demo ignores your Sinopia credentials, uses a loopback HTTP server
and discards its card on exit. It has one catalog item and one simulated
remote position. Substitute `waveshare`, `pw5` or `pw6` for a different
profile. To verify writes on disposable data, run
`python3 -B tests/conformance/bookorbit.py -v`. Only the automated tests
simulate verified client captures.

## Connect a simulator to your own server

Use a trusted BookOrbit HTTPS origin with no path, query or credentials.
The simulator appends `/api/v1/opds` and `/api/v1/koreader` itself.
To use both services, BookOrbit must serve both routes on that origin.
Use the same EPUB bytes as KOReader. Start with a test account and a
private virtual card.
The [simulator guide](simulator.md) explains how to keep cards separate.

The example below uses macOS zsh prompts in a subshell. The two passwords
are hidden during entry. Use **dedicated OPDS credentials** for the catalog
and the **KOReader sync account** for progress. Omit the sync variables for
catalog-only use. The simulator reads them only when you choose a service.

```zsh
(
  read "SINOPIA_OPDS_USER?OPDS username: "
  read -s "SINOPIA_OPDS_PASSWORD?OPDS password: "
  echo
  read "SINOPIA_SYNC_USER?KOReader username: "
  read -s "SINOPIA_SYNC_PASSWORD?KOReader password: "
  echo
  export SINOPIA_OPDS_USER SINOPIA_OPDS_PASSWORD
  export SINOPIA_SYNC_USER SINOPIA_SYNC_PASSWORD
  target/debug/examples/simulator --device x4-pro \
    --root "$HOME/Sinopia-BookOrbit" --bookorbit https://books.example.org
)
```

Replace the example origin before running. The simulator always starts
offline. **Connect** ends the current reading session before the menu
can access the card. A new reading session starts when a book reopens.
Only one process should use the card. Closing the window requests
cancellation. An in-flight request may take time to finish.

**Catalog.** Select sections and paging links with the arrows. On feeds
that advertise search, choose **Search catalog** and use the letter groups
to enter up to 32 lowercase letters, digits and spaces. Choose **Search**
to submit. **Esc** goes back. The simulator pins requests to the configured
origin, including downloads. It uses the [device import checks](networking.md#stage-an-epub-for-kindle-or-the-esp32-s3-reader)
and gives each EPUB a new filename under `Books/`. The book stays on the
card for offline reading. Avoid downloading duplicate editions that share
a saved position.

**Review.** Turn a page to create a primary save. The chooser reads up to
256 directory entries and 64 EPUBs of up to 64 MiB each. It stops on
ambiguous saves. It never guesses a KOReader pointer from a percentage.
With no verified map, compare positions and choose **Keep**. No background
sync runs. The reader transfers progress only.

**Optional writes.** Back up the card first. Follow the [passage verification
and review guide](sync.md#apply-a-verified-passage) for an independently
verified mapping for this exact EPUB. Add `--passages /path/to/verified.tsv`
to the simulator command. The same checks and event-time requirements
apply as in the terminal. Supply `SINOPIA_SYNC_DEVICE_ID` and
`SINOPIA_SYNC_MODIFIED` only for a push with a known reading event time.
Choose **Use remote** to replace the local save or **Push local** to send
one position. Review and confirm the named action. You can undo a local
restore immediately. After a timeout, compare again before deciding
whether to retry. A confirmed remote push has no local undo.

## Web library

If the Web reader and catalog share a trusted HTTPS origin, choose
**Library → BookOrbit → Browse catalog**. Select a section, then **Import**
on a book to keep it locally. The browser uses dedicated OPDS credentials
when requested. See [Web constraints](../platforms/web/README.md#import-from-bookorbit).
Progress exchange on Web still uses files.

## Limits

The simulator runs on the computer's network. This does not establish
Wi-Fi, Tailscale or sync support on a physical X4 Pro or Kindle.
The [desktop commands](networking.md) remain available for staging and
[manual review](sync.md) with standalone KOSync or BookOrbit.
