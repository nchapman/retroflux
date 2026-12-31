"""Build SDK tools and fixtures with output in the player's target directory."""

import os
import subprocess
import sys

from sdk_root import workspace_paths


if __name__ == "__main__":
    sdk, target = workspace_paths()
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    sys.exit(subprocess.call(["cargo", *sys.argv[1:]], cwd=sdk, env=env))
