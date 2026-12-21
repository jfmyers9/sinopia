"""Emit Cargo compatibility manifests and crate_universe inputs from packages.bzl."""

load(":packages.bzl", "INHERITED", "PACKAGES", "REGISTRY", "WORKSPACE")

_HEADER = "# Generated from packages.bzl by bazel run //:sync. Do not edit.\n"

def _value(v):
    # Strings, arrays of strings, booleans and integers in this schema
    # have identical JSON and TOML syntax.
    return repr(v) if type(v) == "list" else json.encode(v)

def _table(name, values):
    return ["[" + name + "]"] + [k + " = " + _value(v) for k, v in values.items()] + [""]

def _dependency(name, values):
    if values.keys() == ["workspace"]:
        return name + ".workspace = true"
    if values.keys() == ["version"]:
        return name + " = " + _value(values["version"])
    return name + " = { " + ", ".join([k + " = " + _value(v) for k, v in values.items()]) + " }"

def _root():
    members = [p["path"] for p in PACKAGES.values() if not p.get("standalone")]
    lines = ["[workspace]", "members = ["] + ['    "%s",' % path for path in members]
    lines += ["]", 'exclude = ["tools/koreader/kosync"]', 'resolver = "3"', ""]
    lines += _table("workspace.package", WORKSPACE)
    lines.append("[workspace.dependencies]")
    for name in INHERITED:
        attrs = {"version": WORKSPACE["version"], "path": PACKAGES[name]["path"]}
        if name == "tinyzip":
            attrs = dict({"package": "sinopia-tinyzip"}, **attrs)
            attrs["default-features"] = False
        lines.append(_dependency(name, attrs))
    return lines + [""] + _table("workspace.lints.rust", {"unsafe_code": "forbid"})

def _relative(src, dest):
    parent = src.split("/")
    child = dest.split("/")
    common = 0
    for a, b in zip(parent, child):
        if a != b:
            break
        common += 1
    return "/".join([".."] * (len(parent) - common) + child[common:])

def _edge(pkg, name, edge):
    if name in REGISTRY:
        attrs = {k: v for k, v in REGISTRY[name].items() if k != "repo"}
    elif name in INHERITED and not pkg.get("standalone"):
        attrs = {"workspace": True}
    else:
        attrs = {"version": WORKSPACE["version"]} if edge.get("version") else {}
        attrs["path"] = _relative(pkg["path"], PACKAGES[name]["path"])
    attrs.update({k: v for k, v in edge.items() if k not in ["version", "host_features"]})
    return _dependency(name, attrs)

def _manifest(name, pkg):
    standalone = pkg.get("standalone")
    lines = ["[workspace]", ""] if standalone else []
    attrs = {"name": "sinopia-tinyzip" if name == "tinyzip" else name}
    for k in ["description", "version", "edition", "publish", "license"]:
        if k in pkg:
            attrs[k] = pkg[k]
        elif k in WORKSPACE and not standalone:
            attrs[k + ".workspace"] = True
    if pkg.get("repository"):
        attrs["repository.workspace"] = True
    lines += _table("package", attrs)
    if "lib" in pkg:
        lines += _table("lib", pkg["lib"])
    if not standalone:
        lines += _table("lints", {"workspace": True})
    if "features" in pkg:
        lines += _table("features", pkg["features"])
    for key, title in [("deps", "dependencies"), ("dev", "dev-dependencies"), ("build", "build-dependencies")]:
        if key in pkg:
            lines.append("[" + title + "]")
            lines += [_edge(pkg, dep, edge) for dep, edge in pkg[key].items()] + [""]
    for key, title in [("esp_idf", "package.metadata.esp-idf-sys"), ("release", "profile.release"), ("rust_lints", "lints.rust")]:
        if key in pkg:
            lines += _table(title, pkg[key])
    for key in ["example", "bench"]:
        for entry in pkg.get(key, []):
            lines += _table("[" + key + "]", entry)
    return lines

def _module():
    lines = ['crate = use_extension("@rules_rust//crate_universe:extensions.bzl", "crate")', ""]
    for repo, lock in [("crates", "Bazel"), ("desktop", "desktop"), ("web", "web")]:
        for name, spec in REGISTRY.items():
            if spec["repo"] != repo:
                continue
            args = ['repositories = ["%s"]' % repo, 'package = "%s"' % name]
            args += [k.replace("-", "_") + " = " + repr(v) for k, v in spec.items() if k != "repo"]
            lines.append("crate.spec(" + ", ".join(args) + ")")
        lines += [
            "crate.from_specs(",
            '    name = "%s",' % repo,
            '    cargo_lockfile = "//:Cargo.%s.lock",' % lock,
            ")",
            'use_repo(crate, "%s")' % repo,
            "",
        ]
    version = REGISTRY["wasm-bindgen"]["version"]
    if not version.startswith("="):
        fail("wasm-bindgen and its host CLI require the same exact version")
    return lines + [
        'bindgen_cli = use_repo_rule("//platforms/web:repositories.bzl", "bindgen_cli")',
        'bindgen_cli(name = "bindgen_cli", version = "%s")' % version[1:],
        "",
    ]

def _generate(ctx):
    files = {"Cargo.toml": _root(), "crates.MODULE.bazel": _module()}
    for name, pkg in PACKAGES.items():
        files[pkg["path"] + "/Cargo.toml"] = _manifest(name, pkg)
    outputs = []
    for path, lines in files.items():
        out = ctx.actions.declare_file("generated/" + path)
        ctx.actions.write(out, _HEADER + "\n".join(lines))
        outputs.append(out)
    return [DefaultInfo(files = depset(outputs))]

cargo_metadata = rule(implementation = _generate)
