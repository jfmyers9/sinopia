"""Sinopia Rust packages, registry requirements and feature edges.

Edit here, then run bazel run //:sync. Paths are relative to the root.
Each optional edge is activated by its feature. Standalone packages own
separate Cargo locks. The firmware repository is resolved by ESP-IDF.
"""

WORKSPACE = {"version": "0.1.0", "edition": "2024", "publish": False, "license": "MIT", "repository": "https://github.com/jfmyers9/sinopia"}

# Keep std-enabled desktop transitives out of portable and WASM builds.
INHERITED = ["sinopia-core", "sinopia-device", "sinopia-fonts", "sinopia-reader", "sinopia-storage", "tinyzip"]

REGISTRY = {
    "ab_glyph": {"repo": "crates", "version": "0.2.33", "default-features": False, "features": ["libm"]},
    "unicode-segmentation": {"repo": "crates", "version": "1.12"},
    "crc32fast": {"repo": "crates", "version": "1.5", "default-features": False},
    "miniz_oxide": {"repo": "crates", "version": "0.9", "default-features": False, "features": ["with-alloc"]},
    "percent-encoding": {"repo": "crates", "version": "2.3", "default-features": False, "features": ["alloc"]},
    "xmlparser": {"repo": "crates", "version": "0.13.6", "default-features": False},
    "time": {"repo": "desktop", "version": "0.3.55", "features": ["local-offset"]},
    "base64": {"repo": "desktop", "version": "0.23"},
    "ctrlc": {"repo": "desktop", "version": "3.5"},
    "roxmltree": {"repo": "desktop", "version": "0.21"},
    "tempfile": {"repo": "desktop", "version": "3"},
    "ureq": {"repo": "desktop", "version": "3.4", "default-features": False, "features": ["rustls"]},
    "url": {"repo": "desktop", "version": "2.5"},
    "softbuffer": {"repo": "desktop", "version": "0.4.6", "default-features": False, "features": ["x11", "x11-dlopen", "wayland", "wayland-dlopen"]},
    "winit": {"repo": "desktop", "version": "0.30.12"},
    "allocation-counter": {"repo": "desktop", "version": "0.8"},
    "md5": {"repo": "desktop", "version": "0.8"},
    "serde": {"repo": "desktop", "version": "1", "features": ["derive"]},
    "serde_json": {"repo": "desktop", "version": "1"},
    "wasm-bindgen": {"repo": "web", "version": "=0.2.129"},
    "esp-idf-sys": {"repo": "firmware", "version": "0.39"},
    "embuild": {"repo": "firmware", "version": "0.33", "features": ["espidf"]},
}

PACKAGES = {
    "sinopia-core": {
        "path": "crates/sinopia-core",
        "repository": True,
        "description": "Portable no_std EPUB and plain-text layout and rendering for Sinopia",
        "publish": ["crates-io"],
        "deps": {
            "ab_glyph": {},
            "unicode-segmentation": {},
            "crc32fast": {},
            "miniz_oxide": {},
            "percent-encoding": {},
            "tinyzip": {},
            "xmlparser": {},
        },
    },
    "sinopia-device": {
        "path": "crates/sinopia-device",
        "description": "Shared button-driven reading tools for filesystem hosts",
        "deps": {
            "sinopia-core": {},
            "sinopia-fonts": {},
            "sinopia-storage": {"features": ["filesystem"]},
            # Desktop compares device and filesystem Overview values. Match
            # Cargo feature unification for this shared host test dependency.
            "sinopia-statistics": {"version": True, "host_features": ["filesystem"]},
        },
    },
    "sinopia-fonts": {
        "path": "crates/sinopia-fonts",
        "repository": True,
        "description": "Bundled Liberation fonts for Sinopia hosts",
        "publish": ["crates-io"],
        "license": "MIT AND OFL-1.1",
    },
    "sinopia-reader": {
        "path": "crates/sinopia-reader",
        "description": "Portable reading session policy and cooperative work budgets",
        "features": {
            "default": [],
            "opds": [],
            "sync": [],
        },
        "deps": {
            "sinopia-core": {},
        },
    },
    "sinopia-statistics": {
        "path": "crates/sinopia-statistics",
        "repository": True,
        "description": "Portable local reading session accounting for Sinopia",
        "features": {
            "filesystem": [],
        },
        "deps": {
            "sinopia-core": {},
            "crc32fast": {},
        },
    },
    "sinopia-storage": {
        "path": "crates/sinopia-storage",
        "repository": True,
        "description": "Filesystem, browser, and memory storage adapters for Sinopia",
        "publish": ["crates-io"],
        "features": {
            "filesystem": ["dep:tinyzip"],
            "web": ["dep:wasm-bindgen"],
        },
        "deps": {
            "sinopia-core": {},
            "tinyzip": {"optional": True, "features": ["std"]},
            "wasm-bindgen": {"optional": True},
        },
    },
    "sinopia": {
        "path": "platforms/desktop",
        "repository": True,
        "description": "A desktop EPUB and plain-text reader with headless page export",
        "publish": ["crates-io"],
        "features": {
            "default": ["window"],
            "window": ["dep:softbuffer", "dep:winit", "dep:sinopia-statistics", "dep:time"],
            "networking": ["sinopia-reader/opds", "dep:base64", "dep:ctrlc", "dep:roxmltree", "dep:tempfile", "dep:ureq", "dep:url"],
        },
        "deps": {
            "sinopia-storage": {"features": ["filesystem"]},
            "sinopia-core": {},
            "sinopia-fonts": {},
            "sinopia-reader": {},
            "sinopia-statistics": {"features": ["filesystem"], "optional": True, "version": True},
            "time": {"optional": True},
            "base64": {"optional": True},
            "ctrlc": {"optional": True},
            "roxmltree": {"optional": True},
            "tempfile": {"optional": True},
            "ureq": {"optional": True},
            "url": {"optional": True},
            "softbuffer": {"optional": True},
            "winit": {"optional": True},
        },
        "dev": {
            "sinopia-device": {},
            "sinopia-esp32": {"features": ["sdcard"]},
            "sinopia-kindle": {"features": ["filesystem"]},
            "tempfile": {},
            "sinopia-kosync": {},
            "allocation-counter": {},
        },
        "example": [{"name": "simulator", "required-features": ["window"]}, {"name": "sync", "required-features": ["networking"]}, {"name": "opds", "required-features": ["networking"]}],
        "bench": [{"name": "memory", "harness": False}],
    },
    "sinopia-esp32": {
        "path": "platforms/esp32",
        "features": {
            "sdcard": ["sinopia-storage/filesystem", "dep:sinopia-device"],
        },
        "deps": {
            "sinopia-core": {},
            "sinopia-fonts": {},
            "sinopia-device": {"optional": True},
            "sinopia-reader": {},
            "sinopia-storage": {},
            "crc32fast": {},
        },
    },
    "sinopia-s3": {
        "path": "platforms/esp32/firmware",
        "standalone": True,
        "version": "0.1.0",
        "edition": "2024",
        "publish": False,
        "license": "MIT",
        "features": {
            "dump-frame": [],
            "waveshare": ["sinopia-esp32/sdcard"],
        },
        "deps": {
            "sinopia-core": {},
            "sinopia-esp32": {},
            "esp-idf-sys": {},
        },
        "build": {
            "embuild": {},
        },
        "esp_idf": {
            "esp_idf_version": "v5.5.5",
            "esp_idf_install_clang": False,
        },
        "release": {
            "opt-level": "s",
            "debug": 1,
        },
    },
    "sinopia-kindle": {
        "path": "platforms/kindle",
        "description": "Headless Paperwhite adapter for Sinopia",
        "features": {
            "filesystem": ["dep:sinopia-storage", "dep:sinopia-device"],
        },
        "deps": {
            "sinopia-core": {},
            "sinopia-device": {"optional": True},
            "sinopia-reader": {},
            "sinopia-storage": {"features": ["filesystem"], "optional": True},
        },
        "dev": {
            "sinopia-fonts": {},
        },
    },
    "sinopia-web": {
        "path": "platforms/web",
        "lib": {
            "crate-type": ["cdylib", "rlib"],
        },
        "deps": {
            "sinopia-storage": {"features": ["web"]},
            "sinopia-core": {},
            "sinopia-fonts": {},
            "sinopia-reader": {},
            "sinopia-statistics": {},
            "wasm-bindgen": {},
        },
    },
    "sinopia-probe": {
        "path": "tools/koreader",
        "standalone": True,
        "version": "0.0.0",
        "edition": "2024",
        "publish": False,
        "deps": {
            "sinopia-core": {},
        },
    },
    "sinopia-kosync": {
        "path": "tools/koreader/kosync",
        "standalone": True,
        "version": "0.1.0",
        "edition": "2024",
        "publish": False,
        "deps": {
            "md5": {},
            "serde": {},
            "serde_json": {},
            "sinopia-core": {},
            "sinopia-reader": {"features": ["sync"]},
        },
        "dev": {
            "sinopia-fonts": {},
            "sinopia-device": {},
            "sinopia-esp32": {"features": ["sdcard"]},
            "sinopia-kindle": {"features": ["filesystem"]},
            "sinopia-storage": {"features": ["filesystem"]},
        },
        "rust_lints": {
            "unsafe_code": "forbid",
        },
    },
    "tinyzip": {
        "path": "vendor/tinyzip",
        "repository": True,
        "description": "Sinopia's tinyzip fork with a bounded-memory ZIP footer scan",
        "publish": ["crates-io"],
        "lib": {
            "name": "tinyzip",
        },
        "features": {
            "default": ["std"],
            "std": [],
        },
    },
}
