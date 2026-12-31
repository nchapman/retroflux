"""Locate the complete SDK workspace selected by the player's locked Git dependency."""

import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def workspace_paths():
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", "host-tuple",
    ], cwd=ROOT))
    manifests = [Path(p["manifest_path"]) for p in metadata["packages"]
                 if p["name"] == "retroflux-sdk"]
    if len(manifests) != 1:
        raise SystemExit("expected exactly one locked retroflux-sdk dependency")
    sdk = manifests[0].parents[2]
    if not (sdk / "tests/test-core/Cargo.toml").is_file():
        raise SystemExit("SDK fixtures require the complete pinned Git checkout")
    return sdk, Path(metadata["target_directory"])


if __name__ == "__main__":
    print(workspace_paths()[0])
