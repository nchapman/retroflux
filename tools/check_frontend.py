"""Check production dependency boundaries, including optional and target-specific edges."""

import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HOSTS = {"retroflux", "retroflux-android", "retroflux-handheld"}
FRONTEND = "retroflux-frontend"


def check(packages):
    violations = []
    for package in packages:
        name = package["name"]
        deps = {d["name"] for d in package["dependencies"] if d["kind"] != "dev"}
        manifest = Path(package["manifest_path"])
        if manifest.is_relative_to(ROOT / "apps") and name not in HOSTS | {"retroflux-lab"}:
            violations.append(
                f"{name}: classify new app; interactive hosts must join the "
                "frontend application and resolver behavior matrices"
            )
        if name in HOSTS and FRONTEND not in deps:
            violations.append(f"{name} must host {FRONTEND}")
        # Host binaries can use platform bindings and shared mechanisms directly.
        # Don't let a reusable package acquire application or host dependencies.
        forbidden = deps & HOSTS
        if name not in HOSTS and manifest.is_relative_to(ROOT / "crates"):
            forbidden |= deps & {FRONTEND}
        for dependency in sorted(forbidden):
            violations.append(f"{name} must not depend on {dependency}")
    if violations:
        raise SystemExit("\n".join(violations))


if __name__ == "__main__":
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"], cwd=ROOT
    )
    check(json.loads(metadata)["packages"])
