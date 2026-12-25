"""Build only the opt-in reader. No device or network access required."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
FIRMWARE = HERE.parent / "firmware"


def stage(source, tmp):
    git = ["git", "-C", source]
    component = "components/microlink"
    if (subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
            != (HERE / "revision").read_text().strip()
            or subprocess.check_output(git + ["status", "--porcelain", "--ignored", "--", component])):
        raise SystemExit("Expected a clean pinned MicroLink checkout")
    dest = tmp / "microlink"
    shutil.copytree(source / component, dest)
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
    metadata.write_text("[[extra_components]]\ncomponent_dirs = " + json.dumps(dirs) + "\n")
    defaults = tmp / "sdkconfig.defaults"
    config = (FIRMWARE / "sdkconfig.defaults").read_text() + "\n" + (HERE / "sdkconfig.defaults").read_text()
    defaults.write_text(config.replace("CONFIG_ML_LOG_LEVEL_WARN=y", "CONFIG_ML_LOG_LEVEL_DEFAULT=y")
                        + "\nCONFIG_LOG_DEFAULT_LEVEL_NONE=y\nCONFIG_ML_OTA_ROLLBACK=n\n")
    return dict(os.environ, ESP_IDF_SYS_EXTRA_COMPONENTS_FILE=str(metadata),
                ESP_IDF_SDKCONFIG_DEFAULTS=str(defaults), ESP_IDF_COMPONENT_MANAGER="false",
                CARGO_TARGET_DIR=str(FIRMWARE / "target/tailnet"))


def main():
    with tempfile.TemporaryDirectory(prefix="sinopia-idf-") as directory:
        env = stage(Path(os.environ["ML_SOURCE"]).resolve(), Path(directory))
        subprocess.run(["cargo", "+esp", "build", "--release", "--locked", "--offline",
                        "--features", "x4-tailnet"], cwd=FIRMWARE, env=env, check=True)


if __name__ == "__main__":
    main()
