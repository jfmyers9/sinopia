"""Regression tests for the architecture policy. No manifests are modified."""

from pathlib import Path
import unittest

from check_architecture import ROOT, check_includes, check_package, packages


class ArchitectureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.paths = {
            p["name"]: Path(p["manifest_path"]).parent for p in packages()
        }

    def check(self, name, dependency, kind=None, **kwargs):
        dep = dict(name=dependency, path=self.paths.get(dependency), kind=kind, **kwargs)
        return list(check_package(dict(name=name, dependencies=[dep], features={}), self.paths))

    def test_dev_exception_does_not_leak_to_production_or_build(self):
        self.assertFalse(self.check("sinopia", "sinopia-kindle", "dev"))
        for kind in (None, "build"):
            self.assertTrue(self.check("sinopia", "sinopia-kindle", kind))

    def test_kindle_bookorbit_dependencies_are_opt_in(self):
        for name in ("sinopia-kosync", "ureq", "base64"):
            self.assertFalse(self.check("sinopia-kindle", name, optional=True, uses_default_features=False))
            self.assertTrue(self.check("sinopia-kindle", name, optional=False, uses_default_features=False))
        self.assertTrue(self.check("sinopia-kindle", "ureq", optional=True, uses_default_features=True))

    def test_kindle_input_is_arm_linux_example_only(self):
        arm = 'cfg(all(target_os = "linux", target_arch = "arm"))'
        for kind, target, defaults in [("dev", arm, False), ("dev", None, False),
                                       ("dev", arm, True), (None, arm, False), ("build", arm, False)]:
            errors = self.check("sinopia-kindle", "evdev", kind, target=target,
                                uses_default_features=defaults)
            self.assertEqual(bool(errors), kind != "dev" or target != arm or defaults)

    def test_x4_heap_probe_is_host_test_only(self):
        host = 'cfg(not(target_os = "espidf"))'
        self.assertFalse(self.check("sinopia-esp32", "allocation-counter", "dev", target=host))
        self.assertTrue(self.check("sinopia-esp32", "allocation-counter", "dev"))
        for kind in (None, "build"):
            self.assertTrue(self.check("sinopia-esp32", "allocation-counter", kind, target=host))

    def test_inactive_and_renamed_dependencies_are_checked(self):
        self.assertTrue(self.check("sinopia-reader", "sinopia-web", rename="ui",
                                   optional=True, target='cfg(target_arch = "wasm32")'))
        self.assertTrue(self.check("sinopia-core", "reqwest", optional=True))
        self.assertTrue(self.check("sinopia-storage", "wasm-bindgen", optional=False))

    def test_normalization_is_only_for_optional_no_std_find(self):
        for optional, defaults in [(True, True), (False, False), (True, False)]:
            result = self.check("sinopia-core", "unicode-normalization",
                                optional=optional, uses_default_features=defaults)
            self.assertEqual(bool(result), defaults or not optional)

    def test_qr_is_only_for_optional_sd_readers(self):
        for optional, defaults in [(True, True), (False, False), (True, False)]:
            result = self.check("sinopia-esp32", "qrcodegen-no-heap", optional=optional, uses_default_features=defaults)
            self.assertEqual(bool(result), defaults or not optional)

    def test_png_is_only_for_optional_sd_readers(self):
        self.assertFalse(self.check("sinopia-esp32", "png", optional=True, uses_default_features=False))
        self.assertTrue(self.check("sinopia-esp32", "png", optional=False, uses_default_features=False))
        self.assertTrue(self.check("sinopia-esp32", "png", optional=True, uses_default_features=True))

    def test_svg_decoder_stays_local_to_desktop(self):
        for optional, defaults in [(True, True), (False, False), (True, False)]:
            result = self.check("sinopia", "resvg", optional=optional, uses_default_features=defaults)
            self.assertEqual(bool(result), defaults or not optional)
        self.assertTrue(self.check("sinopia-core", "resvg", optional=True))

    def test_shared_cover_codecs(self):
        for codec in ("png", "zune-jpeg"):
            self.assertFalse(self.check("sinopia-device", codec, optional=True, uses_default_features=False))
            self.assertTrue(self.check("sinopia-device", codec, optional=False, uses_default_features=False))
            self.assertTrue(self.check("sinopia-device", codec, optional=True, uses_default_features=True))

    def test_device_service_features_stay_opt_in(self):
        self.assertFalse(self.check("sinopia-esp32", "zune-jpeg", optional=True, uses_default_features=False))
        self.assertTrue(self.check("sinopia-esp32", "zune-jpeg", optional=False, uses_default_features=False))
        self.assertTrue(self.check("sinopia-esp32", "zune-jpeg", optional=True, uses_default_features=True))
        self.assertFalse(self.check("sinopia-reader", "xmlparser", optional=True, uses_default_features=False))
        self.assertTrue(self.check("sinopia-reader", "xmlparser", optional=False, uses_default_features=False))
        self.assertTrue(self.check("sinopia-reader", "xmlparser", optional=True, uses_default_features=True))
        reader = dict(name="sinopia-reader", features={"default": ["sync"]}, dependencies=[])
        self.assertTrue(list(check_package(reader, self.paths)))
        self.assertTrue(self.check("sinopia-esp32", "sinopia-reader", features=["opds"]))

    def test_firmware_keeps_the_network_adapter_optional(self):
        self.assertFalse(self.check("sinopia-s3", "sinopia-kosync", optional=True))
        self.assertTrue(self.check("sinopia-s3", "sinopia-kosync", optional=False))
        self.assertTrue(self.check("sinopia-esp32", "sinopia-kosync", optional=True))
        self.assertFalse(self.check("sinopia-s3", "sinopia-esp32"))
        self.assertTrue(self.check("sinopia-s3", "sinopia-kindle"))

    def test_window_dependencies_stay_optional_on_desktop(self):
        for dependency in ("sinopia-device", "arboard", "ab_glyph", "png", "zune-jpeg", "unicode-segmentation"):
            self.assertFalse(self.check("sinopia", dependency, optional=True))
            self.assertTrue(self.check("sinopia", dependency, optional=False))
            self.assertTrue(self.check("sinopia-reader", dependency, optional=True))

    def test_appkit_is_only_for_mac_windows(self):
        mac = 'cfg(target_os = "macos")'
        self.assertFalse(self.check("sinopia", "sinopia-appkit", optional=True, target=mac))
        self.assertTrue(self.check("sinopia", "sinopia-appkit", optional=True))
        self.assertTrue(self.check("sinopia", "sinopia-appkit", optional=False, target=mac))
        self.assertTrue(self.check("sinopia-core", "sinopia-appkit", optional=True, target=mac))

    def test_desktop_keeps_kosync_optional(self):
        self.assertFalse(self.check("sinopia", "sinopia-kosync", optional=True))
        self.assertTrue(self.check("sinopia", "sinopia-kosync", optional=False))
        self.assertFalse(self.check("sinopia", "sinopia-kosync", "dev", optional=False))

    def test_unknown_packages_and_shadow_paths_need_review(self):
        self.assertTrue(self.check("sinopia-new", "sinopia-core"))
        dep = dict(name="sinopia-core", path=ROOT / "elsewhere", kind=None)
        package = dict(name="sinopia-reader", dependencies=[dep], features={})
        self.assertTrue(list(check_package(package, self.paths)))

    def test_embedded_inputs_cannot_reach_into_another_host(self):
        web = ROOT / "platforms/web/src/lib.rs"
        device = ROOT / "crates/sinopia-device/src/lib.rs"
        self.assertFalse(list(check_includes(web, 'include_str!("../README.md")')))
        self.assertTrue(list(check_includes(web, 'include_bytes!("../../desktop/font")')))
        self.assertTrue(list(check_includes(device, 'include!(\n"../../../platforms/web/src/lib.rs")')))


if __name__ == "__main__":
    unittest.main()
