"""Run the isolated route and BookOrbit TLS probe in NIC-less QEMU."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent


def fixture(build):
    """Issue a throwaway server identity. Neither private key leaves this run."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec

    name = "reader.example.ts.net"
    ca = ec.generate_private_key(ec.SECP256R1())
    server = ec.generate_private_key(ec.SECP256R1())
    issuer = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "Sinopia QEMU CA")])

    def issue(subject, key, root):
        cert = (x509.CertificateBuilder().issuer_name(issuer).subject_name(subject)
                .serial_number(x509.random_serial_number()).public_key(key.public_key())
                .not_valid_before(datetime(2025, 1, 1, tzinfo=timezone.utc))
                .not_valid_after(datetime(2025, 1, 3, tzinfo=timezone.utc))
                .add_extension(x509.BasicConstraints(ca=root, path_length=None), critical=True))
        if not root:
            cert = cert.add_extension(x509.SubjectAlternativeName([x509.DNSName(name)]), False)
        return cert.sign(ca, hashes.SHA256()).public_bytes(serialization.Encoding.PEM)

    leaf = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "QEMU fixture")])
    pem = {
        "test_ca": issue(issuer, ca, True),
        "test_cert": issue(leaf, server, False),
        "test_key": server.private_bytes(serialization.Encoding.PEM,
                                         serialization.PrivateFormat.TraditionalOpenSSL,
                                         serialization.NoEncryption()),
    }
    config = build / "config"
    config.mkdir(exist_ok=True)
    (config / "sinopia_fixture.h").write_text("".join(
        f"static const unsigned char {key}[] = {json.dumps(data.decode('ascii'))};\n"
        for key, data in pem.items()
    ))
    (build / "sdkconfig").write_text("CONFIG_ESP_TLS_SERVER_CERT_SELECT_HOOK=y\nCONFIG_LOG_DEFAULT_LEVEL_NONE=y\nCONFIG_ML_OTA_ROLLBACK=n\n")


def main():
    env = dict(os.environ, IDF_TARGET="esp32s3", IDF_COMPONENT_MANAGER="0")
    source = Path(env["ML_SOURCE"]).resolve()
    env["ML_SOURCE"] = str(source)
    git = ["git", "-C", source]
    revision = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
    if revision != (HERE / "revision").read_text().strip() or subprocess.check_output(
        git + ["status", "--porcelain", "--ignored", "--", "components/microlink"]
    ):
        raise SystemExit("Expected a clean, pinned MicroLink checkout")
    idf = Path(env["IDF_PATH"]) / "tools/idf.py"
    with tempfile.TemporaryDirectory(prefix="sinopia-link-") as tmp:
        build = Path(tmp)
        from build import stage
        stage(source, build)
        env["ML_COMPONENT"] = str(build / "microlink")
        fixture(build)
        subprocess.run([sys.executable, idf, "-C", HERE, "-B", build, "-D",
                        f"SDKCONFIG={build}/sdkconfig", "build"], env=env, check=True)
        verify(build)


def memory(data):
    samples = re.findall(rb"PROBE (\w+) internal=(\d+) largest=(\d+) psram=(\d+)", data)
    if [s[0] for s in samples] != [b"before", b"allocated", b"waiting", b"released"] * 10:
        raise SystemExit("Missing or unexpected lifecycle sample")
    for index, pool in enumerate(("internal", "largest block", "PSRAM"), start=1):
        values = [int(s[index]) for s in samples]
        warm = values[3]
        if min(values[7::4]) + 1024 < warm:
            raise SystemExit(f"{pool} fell over 1 KiB below the first released sample")
        print(f"{pool} bytes: before={values[0]} minimum={min(values)} "
              f"first released={warm} last released={values[-1]}")


def reconnect_memory(data):
    samples = re.findall(rb"PROBE reconnect=(\d+) internal=(\d+) largest=(\d+) psram=(\d+)", data)
    if [s[0] for s in samples] != [b"1", b"2", b"3"]:
        raise SystemExit("Expected three independently released TLS sessions")
    # lwIP may retain short-lived TCP state after the sockets close. Bound
    # pool loss separately from changes to the largest contiguous block.
    for index, (pool, allowance) in enumerate(
        (("internal", 4096), ("largest block", 32768), ("PSRAM", 4096)), start=1
    ):
        values = [int(s[index]) for s in samples]
        if not min(values) or values[0] - min(values) > allowance:
            raise SystemExit(f"TLS reconnect {pool} fell outside its release budget")
        print(f"TLS released {pool} bytes: {values}")


def check_tls(data):
    expected = [
        b"PROBE TLS original SNI verified, BookOrbit GET 200",
        b"PROBE TLS wrong name rejected: CN mismatch",
    ]
    lines = data.split(b"SINOPIA ROUTE PASS", 1)[0].splitlines()
    if [line for line in lines if line.startswith(b"PROBE TLS ")] != expected:
        raise SystemExit("Missing or unexpected local TLS result")
    for line in expected:
        print(line.decode("ascii"))


def verify(build):
    symbols = subprocess.check_output(
        ["xtensa-esp32s3-elf-nm", "--defined-only", "sinopia_tailnet_link.elf"],
        cwd=build, text=True,
    )
    defined = {line.split()[-1] for line in symbols.splitlines() if line.strip()}
    for symbol in ("microlink_init", "microlink_start", "microlink_stop",
                   "microlink_destroy", "ml_wg_mgr_post_request", "sinopia_ml_connect", "sinopia_ml_open", "sinopia_ml_close",
                   "sinopia_ml_disconnect", "ml_wg_mgr_peer_is_up", "esp_tls_conn_new_async",
                   "esp_tls_server_session_init", "mbedtls_ssl_get_hs_sni"):
        if symbol not in defined:
            raise SystemExit(f"Missing native symbol {symbol}")
    app = "sinopia_tailnet_link.bin"
    subprocess.run([sys.executable, "-m", "esptool", "--chip", "esp32s3", "merge_bin",
                    "--fill-flash-size", "16MB", "--flash_mode", "dio", "--flash_freq",
                    "80m", "--flash_size", "16MB", "-o", "probe.bin",
                    "0x0", "bootloader/bootloader.bin", "0x8000",
                    "partition_table/partition-table.bin", "0x10000", app],
                   cwd=build, check=True)
    log = build / "uart.log"
    log.write_bytes(b"")
    with subprocess.Popen([
        "qemu-system-xtensa", "-M", "esp32s3", "-m", "8M", "-nic", "none",
        "-global", "driver=ssi_psram,property=is_octal,value=true",
        "-drive", "file=probe.bin,if=mtd,format=raw", "-nographic", "-monitor", "none",
        "-serial", "file:uart.log",
    ], cwd=build) as qemu:
        try:
            end = time.monotonic() + 90
            while qemu.poll() is None and time.monotonic() < end:
                data = log.read_bytes()
                if b"SINOPIA ROUTE FAIL" in data or b"Guru Meditation" in data:
                    break
                if b"SINOPIA ROUTE PASS" in data:
                    if b"PROBE refused enrollment with full storage" not in data:
                        raise SystemExit("Missing NVS capacity check")
                    print("QEMU refused enrollment with full storage")
                    if b"PROBE identity reboot, isolation, corruption and forget passed" not in data:
                        raise SystemExit("Missing NVS reboot check")
                    print("QEMU identity reboot, isolation, corruption and forget passed")
                    memory(data)
                    reconnect_memory(data)
                    check_tls(data)
                    print(f"QEMU route guards passed, standalone image {(build / app).stat().st_size} bytes")
                    return
                time.sleep(0.1)
            raise SystemExit("Route check failed\n" + log.read_text(errors="replace")[-900:])
        finally:
            qemu.terminate()


if __name__ == "__main__":
    main()
