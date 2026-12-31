"""Check production dependency boundaries, including optional and target-specific edges."""

import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HOSTS = {"retroflux", "retroflux-android", "retroflux-handheld"}
FRONTEND = "retroflux-frontend"
LOADER = "retroflux-libretro"
EXPORTER = "retroflux-libretro-export"
RUNTIME = "retroflux-runtime"
PLATFORM = {
    "cpal", "sdl2", "winit", "android-activity", "wgpu", "glow", "ash",
    "retroflux-window", "retroflux-graphics", "retroflux-gpu",
}


def check(packages):
    violations = []
    for package in packages:
        name = package["name"]
        deps = {d["name"] for d in package["dependencies"] if d["kind"] != "dev"}
        manifest = Path(package["manifest_path"])
        if manifest.is_relative_to(ROOT / "apps") and name not in HOSTS:
            violations.append(
                f"{name}: classify new app; interactive hosts must join the "
                "frontend application and resolver behavior matrices"
            )
        if name in HOSTS and FRONTEND not in deps:
            violations.append(f"{name} must host {FRONTEND}")
        # Host binaries can use platform bindings and shared mechanisms directly.
        # Don't let a reusable package acquire application or host dependencies.
        forbidden = deps & (HOSTS | {"retroflux-test-host"})
        if name not in HOSTS and manifest.is_relative_to(ROOT / "crates"):
            forbidden |= deps & {FRONTEND}
        if name not in {LOADER, EXPORTER}:
            forbidden |= deps & {"retroflux-libretro-sys"}
        if name == RUNTIME:
            forbidden |= deps & (PLATFORM | {LOADER, EXPORTER})
        if name == EXPORTER:
            forbidden |= deps & {LOADER, RUNTIME}
        for dependency in sorted(forbidden):
            violations.append(f"{name} must not depend on {dependency}")
    if violations:
        raise SystemExit("\n".join(violations))


def check_features(package, features, forbidden):
    # Resolve one consumer at a time: workspace feature unification would
    # otherwise pull desktop-only backends into unrelated configurations.
    tree = subprocess.check_output([
        "cargo", "tree", "--locked", "--target", "aarch64-unknown-linux-gnu",
        "--no-default-features", "-p", package, "--features", features,
        "--edges", "normal", "--prefix", "none", "--format", "{p}",
    ], cwd=ROOT, text=True)
    unexpected = forbidden & {line.split()[0] for line in tree.splitlines() if line.strip()}
    if unexpected:
        raise SystemExit(f"{package}/{features} unexpectedly enables {sorted(unexpected)}")


if __name__ == "__main__":
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"], cwd=ROOT
    )
    check(json.loads(metadata)["packages"])
    check_features(FRONTEND, "gles", {"cpal", "winit"})
    check_features("retroflux-handheld", "handheld", {"winit"})
