#!/bin/sh
# Exercise the installer without downloading, loading or signing a native core.
set -eu
script=$PWD/tools/fetch-core.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

# Simulate the macOS tools at the installer boundary. A wrong digest, CPU
# architecture or signature must independently disqualify a cached copy.
uname() { echo 'Darwin arm64'; }
shasum() {
    read -r digest file
    test -n "$digest" && ! grep -q 'wrong hash' "$file"
}
lipo() { ! grep -q 'wrong architecture' "$3"; }
codesign() { ! grep -q 'wrong signature' "$3"; }
curl() { echo download >> requests; printf '%s\n' "$nightly" > "$3"; }
unzip() { printf '%s\n' "$(head -1 "$2")"; }
fetch() (
    set -- gambatte
    # shellcheck source=tools/fetch-core.sh
    . "$script"
)

core=target/compatibility/gambatte/gambatte_libretro.dylib
nightly=original
fetch
printf 'original\n' > expected
cmp expected "$core"

# A moved nightly must not prevent an offline restore after cargo clean.
nightly='wrong hash'
rm -rf target
fetch
cmp expected "$core"
test "$(wc -l < requests)" -eq 1

# Also preserve copies installed before caching was introduced.
rm -rf .retroflux
fetch
rm -rf target
fetch
cmp expected "$core"
test "$(wc -l < requests)" -eq 1

# Invalid cache + invalid download must not clobber the existing file.
for fault in hash architecture signature; do
    printf 'wrong %s\n' "$fault" > bad
    set -- .retroflux/cores/*/gambatte_libretro.dylib
    test "$#" -eq 1 && test -f "$1" || exit 1
    cp bad "$1"
    printf 'wrong hash: retain me\n' > existing
    cp existing "$core"
    if fetch 2> error; then exit 1; fi
    grep -q 'Unexpected gambatte build' error
    cmp existing "$core"
    nightly=original
    fetch
    cmp expected "$core"
    nightly='wrong hash'
done
