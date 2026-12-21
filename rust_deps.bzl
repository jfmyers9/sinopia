"""Resolve first-party Bazel targets using the package's declared feature edges."""

load(":packages.bzl", "PACKAGES", "REGISTRY")

_BY_PATH = {p["path"]: p for p in PACKAGES.values()}

def default_features():
    return _BY_PATH[native.package_name()].get("features", {}).get("default", [])

def _label(name, features):
    if name in REGISTRY:
        return "@%s//%s" % (REGISTRY[name]["repo"], name)
    pkg = PACKAGES[name]
    target = name.replace("-", "_")
    if name in ["sinopia-statistics", "sinopia-storage"]:
        if not features:
            target = "portable"
        elif features == ["web"]:
            target = "web"
        elif features != ["filesystem"]:
            fail("No %s variant for %s" % (name, features))
    elif name == "tinyzip":
        # Hosted consumers share the same Reader trait. Its std setting
        # is selected by the target platform in vendor/tinyzip.
        if features not in [[], ["std"]]:
            fail("Unknown tinyzip features: %s" % features)
    elif features:
        if len(features) != 1 or features[0] not in pkg.get("features", {}):
            fail("No %s variant for %s" % (name, features))
        target = features[0]
    return "//%s:%s" % (pkg["path"], target)

def rust_deps(features = [], dev = False, only = None, exclude = []):
    """Return active edges. Tests and split binaries may request a named subset."""
    pkg = _BY_PATH[native.package_name()]
    deps = dict(pkg.get("deps", {}))
    if dev:
        deps.update(pkg.get("dev", {}))
    enabled = {}
    forwarded = {}
    for feature in features:
        for edge in pkg["features"][feature]:
            if edge.startswith("dep:"):
                enabled[edge[4:]] = True
            elif "/" in edge:
                name, flag = edge.split("/")
                forwarded.setdefault(name, []).append(flag)
            else:
                fail("Unsupported feature edge: %s" % edge)
    for name in enabled.keys() + forwarded.keys():
        if name not in deps:
            fail("Unknown dependency: %s" % name)
    active = {
        name: _label(name, edge.get("features", []) + edge.get("host_features", []) + forwarded.get(name, []))
        for name, edge in deps.items()
        if not edge.get("optional") or name in enabled
    }
    for name in exclude:
        active.pop(name)
    return [active[name] for name in only] if only != None else active.values()
