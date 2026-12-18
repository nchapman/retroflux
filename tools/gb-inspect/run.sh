#!/bin/sh
# Usage: tools/gb-inspect/run.sh path/to/trusted/retroflux-gb
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
gb=$(cd "${1:?expected path to trusted retroflux-gb checkout}" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Use the actual GB sources with a temporary manifest. Redirect its pinned
# Retroflux dependencies so both sides use the same local SDK trait types.
mkdir "$tmp/gb" "$tmp/src"
ln -s "$root" "$tmp/retroflux"
ln -s "$gb/src" "$tmp/gb/src"
sed -E '
    s/^members = .*/members = []/
    s|^(retroflux-[a-z-]+) = \{ git = .*|\1 = { path = "../retroflux/crates/\1" }|
' "$gb/Cargo.toml" > "$tmp/gb/Cargo.toml"
cp "$root/tools/gb-inspect/main.rs" "$tmp/src/"
cd "$tmp"
cat > Cargo.toml <<'TOML'
[package]
name = "gb-inspect"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
retroflux-sdk = { path = "retroflux/crates/retroflux-sdk" }
retroflux-gb = { path = "gb" }
TOML
cargo run --quiet --target-dir "$tmp/target"
