# ESP32-S3 sample

The [adapter](src/lib.rs) renders page one of *The Tide Clock* using
Liberation Serif Regular at 24 px and the core's embedded EPUB limits.
The [firmware](firmware/src/main.rs) runs once, checks that the packed pixels
are in PSRAM and prints memory readings and a checksum to UART0 at 115200 baud.
The EPUB and font live in read-only flash. Progress is temporary and the
sample needs no SD card, display driver or network.

## Compare on a development machine

From the repository root, run the host check with Python 3 and stable Rust.

```sh
python3 platforms/esp32/verify.py
```

This runs the headless desktop simulator with the X4 Pro profile and cache
disabled. It repacks the black and white PGM samples independently, then
compares every byte with the native adapter output. The expected frame
has 800 rows of 60 bytes, most significant bit first, white set to 1.
The pinned CRC-32 is `221c2c74`. Review the image and rerun the comparison
before changing `DESKTOP_CRC32` after an intentional rendering change.

## Build the firmware

The firmware has its own Cargo workspace and lockfile. Run Cargo **from
the firmware directory** so it loads the Xtensa linker and build-std
configuration. Keep the root toolchain on stable Rust.

Install [Espressif's Rust toolchain](https://docs.espressif.com/projects/rust/book/getting-started/toolchain.html)
and ldproxy once. These commands assume a Unix shell, rustup, Git and
Python 3 with venv support. The tested Python version is 3.12.

```sh
cargo install espup --version 0.19.0 --locked
cargo install ldproxy --version 0.3.5 --locked
espup install --targets esp32s3 --std --toolchain-version 1.100.0.0 --export-file "$HOME/export-esp.sh"
```

Source the generated environment file in each new terminal. Starting at
the repository root, build the normal checksum-only firmware.

```sh
. "$HOME/export-esp.sh"
cd platforms/esp32/firmware
cargo +esp build --release --locked
```

The first build downloads ESP-IDF 5.5.5 and its build tools into
`.embuild/`. The ELF is `target/xtensa-esp32s3-espidf/release/sinopia-s3`.
Use the committed lockfile for compatible ESP-IDF bindings and libc.

## Verify Xtensa output in QEMU

Use [Espressif's QEMU](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-guides/tools/qemu.html)
with [ESP32-S3 and octal PSRAM support](https://github.com/espressif/esp-toolchain-docs/blob/main/qemu/esp32s3/README.md).
If it is not already on PATH, install the IDF version from the firmware
directory after the first build. Install the runtime libraries listed in
the QEMU guide for your OS.

```sh
export IDF_TOOLS_PATH="$PWD/.embuild/espressif"
python3 "$IDF_TOOLS_PATH/esp-idf/v5.5.5/tools/idf_tools.py" install qemu-xtensa
export PATH="$IDF_TOOLS_PATH/tools/qemu-xtensa/esp_develop_9.2.2_20260417/qemu/bin:$PATH"
```

Still in the firmware directory, enable the full UART dump for comparison.

```sh
cargo +esp build --release --locked --features dump-frame
python3 qemu.py
cd ../../..
python3 platforms/esp32/verify.py --log platforms/esp32/firmware/target/xtensa-esp32s3-espidf/release/qemu-uart.log
```

[The runner](firmware/qemu.py) packages the current release ELF, bootloader
and partition table into a fresh virtual flash image using the build's
local esptool. It boots with 8 MiB octal PSRAM and stops QEMU after the
firmware reports success or failure. It never opens a hardware port.
The verifier requires a PSRAM-backed frame, 800 ordered hex rows, a
successful checksum and exact equality with desktop. A single boot's
raw serial capture from a board can be used with the same `--log` option.

**Hardware assumptions** are 16 MiB flash, 80 MHz octal PSRAM and a
single factory app partition. This is a development layout. Before using
a physical board, verify its flash, PSRAM, partition map and recovery
procedure against the [hardware plan](../../docs/architecture.md#next-hardware-tests).
The sample does not exercise panel polarity, orientation or refresh.

## Read the memory measurements

[ESP-IDF's allocator](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-guides/external-ram.html)
prefers PSRAM for allocations above 4 KiB, with 32 KiB reserved for
internal allocations. The firmware checks the actual frame address and
fails if placement falls back to internal RAM.

Each `MEM` line reports bytes for one 8-bit-capable heap. `free` is the
current free space, `largest` is the largest available block and `min_free`
tracks the [local low-water mark](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/esp32s3/api-reference/system/heap_debug.html)
since the monitor started. Subtract the final `min_free` from baseline
`free` separately for each pool. These minima can occur at different times
and include system activity. `stack_min_free` is the main task's lifetime
minimum unused stack, repeated for both pools.

| Release sample in QEMU with frame dump | Baseline free | Minimum free | After release |
| --- | ---: | ---: | ---: |
| Internal heap | 356,399 B | 348,363 B | 356,399 B |
| PSRAM heap | 8,386,128 B | 8,293,960 B | 8,386,128 B |

The 48,000-byte frame reduced free PSRAM by 48,132 bytes including
allocator overhead. The 32 KiB main task stack had 18,592 bytes remaining
at its low point. These measurements cover one sample page in emulation.
Repeat on hardware with real books, chapter changes, SD I/O and display
transfers before setting production limits.
