"""Run the existing CLI tests against the selected Bazel executable."""

load("@rules_rust//rust:defs.bzl", "rust_test")

def cli_test(name, app, src, fixtures, deps, features = [], tags = []):
    rust_test(
        name = name,
        size = "small",
        srcs = [src] + native.glob([src.removesuffix(".rs") + "/**/*.rs"], allow_empty = True),
        crate_root = src,
        compile_data = fixtures,
        crate_features = features,
        data = [app] + fixtures,
        rustc_env = {
            "CARGO_BIN_EXE_sinopia": "$(rootpath %s)" % app,
            "CARGO_MANIFEST_DIR": native.package_name(),
        },
        rustc_flags = ["-Funsafe-code"],
        tags = tags,
        deps = deps,
    )
