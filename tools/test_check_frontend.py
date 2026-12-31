"""Exercise the frontend boundary check with small Cargo metadata graphs."""

import unittest

from check_frontend import ROOT, check


def package(directory, name, *dependencies):
    return {
        "name": name,
        "manifest_path": str(ROOT / directory / name / "Cargo.toml"),
        "dependencies": dependencies,
    }


def dependency(name, kind=None, **attributes):
    return {"name": name, "kind": kind, **attributes}


class FrontendBoundaries(unittest.TestCase):
    def test_hosts_may_use_platform_bindings_and_shared_mechanisms(self):
        check([
            package("apps", "retroflux-handheld", dependency("retroflux-frontend"),
                    dependency("sdl2"), dependency("retroflux-video")),
            package("crates", "retroflux-frontend", dependency("retroflux-video")),
            package("crates", "retroflux-video", dependency("retroflux-frontend", "dev")),
            package("apps", "retroflux", dependency("retroflux-frontend"),
                    dependency("retroflux-test-host", "dev")),
        ])

    def test_dev_edge_does_not_make_an_app_a_frontend_host(self):
        app = package("apps", "retroflux-android", dependency("retroflux-frontend", "dev"))
        with self.assertRaisesRegex(SystemExit, "retroflux-android must host retroflux-frontend"):
            check([app])

    def test_optional_target_specific_edges_still_count(self):
        edge = dependency("retroflux-frontend", optional=True, target='cfg(target_os = "android")')
        with self.assertRaisesRegex(SystemExit, "retroflux-video must not depend on retroflux-frontend"):
            check([package("crates", "retroflux-video", edge)])

    def test_host_dependencies_are_forbidden_even_from_another_host(self):
        for directory, name in [("crates", "retroflux-frontend"), ("apps", "retroflux")]:
            with self.subTest(name=name):
                deps = [dependency("retroflux-handheld")]
                if directory == "apps":
                    deps.append(dependency("retroflux-frontend"))
                with self.assertRaisesRegex(SystemExit, f"{name} must not depend on retroflux-handheld"):
                    check([package(directory, name, *deps)])

    def test_adapter_boundaries(self):
        for name, forbidden in [
            ("retroflux-runtime", "retroflux-libretro"),
            ("retroflux-runtime", "winit"),
            ("retroflux", "retroflux-test-host"),
            ("retroflux-sdk", "retroflux-libretro-sys"),
            ("retroflux-libretro-export", "retroflux-libretro"),
            ("retroflux-libretro-export", "retroflux-runtime"),
        ]:
            with self.subTest(name=name, forbidden=forbidden):
                with self.assertRaisesRegex(SystemExit, f"{name} must not depend on {forbidden}"):
                    check([package("crates", name, dependency(forbidden, optional=True))])
        for name in ("retroflux-libretro", "retroflux-libretro-export"):
            check([package("crates", name, dependency("retroflux-libretro-sys"))])

    def test_new_apps_require_explicit_classification(self):
        app = package("apps", "new-host", dependency("retroflux-frontend"))
        with self.assertRaisesRegex(SystemExit, "new-host: classify new app"):
            check([app])


if __name__ == "__main__":
    unittest.main()
