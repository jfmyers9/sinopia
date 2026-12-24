# X4 Pro on-demand transport prerequisites

The daily reader stays offline. A future manual connection needs its own
ESP-IDF adapter and a measured memory budget. The desktop HTTP client and
the simulator's host network cannot establish that budget.

* Measure internal free heap, largest internal allocation, PSRAM and task
  stack headroom with the book, 48,000-byte frame, SD, touch, SPI and key
  poller active. The poller requests a 6 KiB stack. Include task overhead,
  a second frame when showing an overlay, Wi-Fi buffers, TLS handshake and
  certificate verification. The configured 32 KiB internal reserve is not
  a measured network allowance. Check the application slot size too.
* Start only on an explicit request. Require trusted time, verified TLS
  hostname and certificate chain, separate catalog and sync credentials,
  bounded DNS, connect and read times, and cancellation on sleep. Keep
  one request in flight. Stream into a fixed scratch buffer using the
  [response policy](../../crates/sinopia-reader/src/opds/response.rs).
* Recheck both memory pools at association, handshake, transfer and
  teardown. Test interruption, low memory and cancellation with synthetic
  data. Discard partial imports, preserve the acknowledged save, stop the
  radio and confirm prompt offline input after each failure. Measure
  repeated cycles before choosing limits or enabling the feature.

See the [transport trial plan](../../docs/networking.md#native-esp32-s3-feasibility).
