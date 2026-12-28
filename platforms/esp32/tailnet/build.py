"""Build only the opt-in reader. No device or network access required."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
FIRMWARE = HERE.parent / "firmware"


def isolate_identity(dest):
    """Only the temporary copy may use the reader's identity adapter."""
    client = dest / "src/microlink.c"
    source = client.read_text()
    start = source.index("static esp_err_t load_or_generate_keys(")
    end = source.index("static void *cjson_psram_malloc", start)
    reset = source.index("esp_err_t microlink_factory_reset(void)", end)
    tasks = source.index("/* ===", reset)
    cache = "    /* Initialize peer NVS cache */\n    ml_peer_nvs_init();"
    if source.count(cache) != 1:
        raise SystemExit("Review upstream peer storage")
    source = (source[:start] + '#include "sinopia_identity.h"\n\n' + source[end:reset]
              + "esp_err_t microlink_factory_reset(void) { return ESP_ERR_NOT_SUPPORTED; }\n\n"
              + source[tasks:]).replace(cache, "    /* Always obtain a fresh authorized map. */")
    if "nvs_open(" in source or "ml_peer_nvs_init();" in source:
        raise SystemExit("Unexpected upstream NVS access")
    shutil.copyfile(HERE / "native/identity.h", client.with_name("sinopia_identity.h"))
    client.write_text(source)
    clock = dest / "components/wireguard_lwip/src/wireguard-platform-esp32.c"
    text = clock.read_text()
    ns = '#define WG_TS_NVS_NAMESPACE     "ml_wg"'
    if text.count(ns) != 1:
        raise SystemExit("Review upstream handshake clock storage")
    clock.write_text(text.replace(ns, '#define WG_TS_NVS_NAMESPACE     "sinopia_ts"'))


def stage_drive(tmp):
    source = Path(os.environ.get("TINYUSB_SOURCE", HERE.parents[2] / "target/x4-tinyusb")).resolve()
    git = ["git", "-C", source]
    if (not source.is_dir() or
            subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
            != "331c263400dd5ccf77264cab1fa6bbd9f374b44e"
            or subprocess.check_output(git + ["status", "--porcelain", "--ignored", "--", "src"])):
        raise SystemExit("Set TINYUSB_SOURCE to a clean TinyUSB 0.19.0 checkout")
    dest = tmp / "sinopia_drive"
    shutil.copytree(HERE.parent / "drive", dest)
    shutil.copytree(source / "src", dest / "src")
    return dest


def stage(source, tmp, *, drive=False):
    git = ["git", "-C", source]
    component = "components/microlink"
    if (subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
            != (HERE / "revision").read_text().strip()
            or subprocess.check_output(git + ["status", "--porcelain", "--ignored", "--", component])):
        raise SystemExit("Expected a clean pinned MicroLink checkout")
    dest = tmp / "microlink"
    shutil.copytree(source / component, dest)
    isolate_identity(dest)
    # Upstream inserts the netif manually. Reserve a distinct lwIP index
    # on its TCP/IP thread before publication. Recheck at each TLS step.
    manager = dest / "src/ml_wg_mgr.c"
    original = manager.read_text()
    marker = "    ctx->netif->next = netif_list;"
    if original.count(marker) != 1:
        raise SystemExit("Review upstream interface registration")
    manager.write_text(original.replace(marker, """
    for (int candidate = 1; candidate < 255; ++candidate) {
        if (!netif_get_by_index(candidate + 1)) {
            ctx->netif->num = candidate;
            break;
        }
    }
""" + marker))
    # Select from the authenticated, untruncated map on its owner task.
    coord = dest / "src/ml_coord.c"
    original = coord.read_text()
    entry = "static void parse_peers_from_map_response(microlink_t *ml, cJSON *root) {"
    enqueue = "        /* Allocate peer update (freed by wg_mgr after processing) */"
    if original.count(entry) != 1 or original.count(enqueue) != 1:
        raise SystemExit("Review upstream peer selection")
    coord.write_text(original.replace(entry, entry + """
    extern const void *sinopia_ml_map(const void *);
    const void *chosen = sinopia_ml_map(root);
""").replace(enqueue, "        if (peer != chosen) continue;\n" + enqueue))
    metadata = tmp / "components.toml"
    dirs = [str(dest), str(HERE / "native")]
    if drive:
        dirs.append(str(stage_drive(tmp)))
    metadata.write_text("[[extra_components]]\ncomponent_dirs = " + json.dumps(dirs) + "\n")
    defaults = tmp / "sdkconfig.defaults"
    config = (FIRMWARE / "sdkconfig.defaults").read_text() + "\n" + (HERE / "sdkconfig.defaults").read_text()
    defaults.write_text(config.replace("CONFIG_ML_LOG_LEVEL_WARN=y", "CONFIG_ML_LOG_LEVEL_DEFAULT=y")
                        + "\nCONFIG_LOG_DEFAULT_LEVEL_NONE=y\nCONFIG_ML_OTA_ROLLBACK=n\n")
    return dict(os.environ, ESP_IDF_SYS_EXTRA_COMPONENTS_FILE=str(metadata),
                ESP_IDF_SDKCONFIG_DEFAULTS=str(defaults), ESP_IDF_COMPONENT_MANAGER="false",
                CARGO_TARGET_DIR=str(FIRMWARE / "target/tailnet"))


def check_cover_stack(elf):
    """Catch decoder temporaries in the reader's cover lookup on Xtensa."""
    # The 48 KiB reader also needs its callers and the nested JPEG parser.
    # This checks individual compiler frames, not total stack usage.
    # Xtensa binutils may print LLVM functions as data when .xt.prop
    # covers only parts of the linked image. Disassemble a temporary
    # code-only copy with the original symbols and instruction bytes.
    with tempfile.TemporaryDirectory() as directory:
        text = Path(directory) / "flash-text.elf"
        subprocess.run(["xtensa-esp32s3-elf-objcopy", "-j", ".flash.text",
                        str(elf), str(text)], check=True, stderr=subprocess.PIPE)
        check_cover_frames(text)


def check_cover_frames(elf):
    limits = {"cover::Cache>::get": 4096, "cover::new_decoder": 30720,
              "cover::decode": 4096, "cover::render": 4096, "cover::jpeg_pixels": 4096,
              "Reader>::into_sleep_screen": 4096, "sleep::read": 4096,
              "cover::from_path": 4096, "cover::raster::png": 4096,
              "library::grid::Grid>::load": 4096}
    sizes = {}
    symbol = None
    with subprocess.Popen(["xtensa-esp32s3-elf-objdump", "-d", "-C", str(elf)],
                          stdout=subprocess.PIPE, text=True) as process:
        for line in process.stdout:
            if line.endswith(">:\n"):
                name = re.sub(r"^[0-9a-f]+ <+sinopia_esp32::(?:x4::daily|sdcard)::", "", line)
                symbol = next((key for key in limits if name.startswith(key)), None)
            elif symbol and (entry := re.search(r"\bentry\s+a1,\s*(0x[\da-f]+|\d+)", line)):
                sizes[symbol] = max(sizes.get(symbol, 0), int(entry[1], 0))
                symbol = None
            elif symbol:
                raise SystemExit(f"Expected Xtensa entry instruction for {symbol}")
        if process.wait():
            raise SystemExit("Could not inspect Xtensa cover stack frames")
    for symbol, limit in limits.items():
        if not 0 < sizes.get(symbol, 0) <= limit:
            raise SystemExit(f"Review {symbol} stack frame: {sizes.get(symbol)} bytes, limit {limit}")
    print("Cover stack frames in bytes:", sizes)


def main():
    with tempfile.TemporaryDirectory(prefix="sinopia-idf-") as directory:
        env = stage(Path(os.environ["ML_SOURCE"]).resolve(), Path(directory), drive=True)
        subprocess.run(["cargo", "+esp", "build", "--release", "--locked", "--offline",
                        "--features", "x4-tailnet"], cwd=FIRMWARE, env=env, check=True)
        check_cover_stack(Path(env["CARGO_TARGET_DIR"]) / "xtensa-esp32s3-espidf/release/sinopia-s3")


if __name__ == "__main__":
    main()
