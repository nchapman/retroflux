#!/bin/sh
# Keep the same entry point for both app packagers. Updating is never implicit.
exec python3 -B tools/bundled_cores.py fetch "$@"
