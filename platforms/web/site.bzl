"""Compile only the reader bridge for Wasm. Tests and tools run on the host."""

def _wasm_impl(_settings, _attr):
    return {
        "//command_line_option:platforms": ["//:wasm32-unknown-unknown"],
        "//command_line_option:compilation_mode": "opt",
    }

_wasm = transition(
    implementation = _wasm_impl,
    inputs = [],
    outputs = [
        "//command_line_option:platforms",
        "//command_line_option:compilation_mode",
    ],
)

def _site_impl(ctx):
    site = ctx.actions.declare_directory(ctx.label.name)
    ctx.actions.run_shell(
        inputs = ctx.files.wasm + ctx.files.assets + [ctx.file.font_license],
        tools = [ctx.executable._bindgen],
        outputs = [site],
        arguments = [site.path, ctx.executable._bindgen.path, ctx.file.wasm.path, ctx.file.font_license.path] + [f.path for f in ctx.files.assets],
        command = """
set -eu
out=$1
"$2" --target web --no-typescript --out-dir "$out" "$3"
cp "$4" "$out/font-license.txt"
shift 4
cp "$@" "$out/"
""",
        mnemonic = "SinopiaWeb",
    )
    return [DefaultInfo(files = depset([site]), runfiles = ctx.runfiles(files = [site]))]

web_site = rule(
    implementation = _site_impl,
    attrs = {
        "assets": attr.label_list(allow_files = True),
        "font_license": attr.label(allow_single_file = True),
        "wasm": attr.label(cfg = _wasm, allow_single_file = [".wasm"]),
        "_bindgen": attr.label(default = "@bindgen_cli//:wasm-bindgen", executable = True, allow_files = True, cfg = "exec"),
        "_allowlist_function_transition": attr.label(default = "@bazel_tools//tools/allowlists/function_transition_allowlist"),
    },
)
