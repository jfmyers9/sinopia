"""Host tools for the Web build."""

# Upstream wasm-bindgen release archives, keyed by host OS and CPU.
_ARCHIVES = {
    ("mac os x", "aarch64"): ("aarch64-apple-darwin", "81d4a23d56b3c3eb8187658329116d50e0b228a93b343825fb71f70179051cd1"),
    ("mac os x", "x86_64"): ("x86_64-apple-darwin", "7e028879a68ec53dae14048b55cc5215f6df75b17a9c1426fac8fa086d3202fd"),
    ("linux", "aarch64"): ("aarch64-unknown-linux-musl", "2ed4351c35dd9440308bbb02767d47ea278efe851a52465300f3c94f5b6c2a87"),
    ("linux", "x86_64"): ("x86_64-unknown-linux-musl", "82d12bb940e2d4e72e0d5605387fc1b8ca179044e012b620f0ce4e7440e8320e"),
}

def _bindgen_cli(ctx):
    arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(ctx.os.arch, ctx.os.arch)
    if (ctx.os.name, arch) not in _ARCHIVES:
        fail("No pinned wasm-bindgen CLI for {} {}".format(ctx.os.name, arch))
    triple, sha256 = _ARCHIVES[(ctx.os.name, arch)]
    version = ctx.attr.version
    prefix = "wasm-bindgen-{}-{}".format(version, triple)
    ctx.download_and_extract(
        url = "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/{}/{}.tar.gz".format(version, prefix),
        sha256 = sha256,
        stripPrefix = prefix,
    )
    ctx.file("BUILD.bazel", 'exports_files(["wasm-bindgen"])\n')

bindgen_cli = repository_rule(
    implementation = _bindgen_cli,
    attrs = {"version": attr.string(mandatory = True)},
)

def _playwright(ctx):
    # The e2e lock contains three pure JS packages. No npm lifecycle scripts
    # or workspace node_modules are needed to run the pinned CLI.
    packages = json.decode(ctx.read(ctx.attr.lock))["packages"]
    for path in ["node_modules/@playwright/test", "node_modules/playwright", "node_modules/playwright-core"]:
        package = packages[path]
        ctx.download_and_extract(
            url = package["resolved"],
            integrity = package["integrity"],
            output = path,
            stripPrefix = "package",
        )
    ctx.file("BUILD.bazel", """
exports_files(["node_modules/playwright/cli.js"])
filegroup(
    name = "modules",
    srcs = glob(["node_modules/**"]),
    visibility = ["//visibility:public"],
)
""")

playwright = repository_rule(
    implementation = _playwright,
    attrs = {"lock": attr.label(mandatory = True, allow_single_file = True)},
)
