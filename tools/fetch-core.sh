#!/bin/sh
# Official buildbot nightlies move. Only install a reviewed, matching binary.
set -eu
if [ "$(uname -sm)" != "Darwin arm64" ]; then
    echo 'Core fetch currently supports macOS ARM64 only' >&2
    exit 1
fi
case ${1-} in
    gambatte) expected=89cb74e747d7e6a13aaa4fe5e08af46227a3543348282358449b1e58de0bd1b7 ;;
    nestopia) expected=337260e23ec6b19485e3a0ba9d1f4d502a37b76ce29b0b3f7ca79a18707a9342 ;;
    snes9x) expected=f8176c8eb3df1a3bf7a537413e16f13d812227af4bfc8107f7868e427330293a ;;
    mesen2) expected=8bab1981853e9049b128414949a847158744ccfda609406f45b421c0fedfa60f ;;
    *) echo 'Expected gambatte, nestopia, mesen2 or snes9x' >&2; exit 1 ;;
esac
out=target/compatibility/$1
core=${1}_libretro.dylib
verify() {
    printf '%s  %s\n' "$expected" "$1" | shasum -a 256 -c - &&
        lipo -verify_arch arm64 "$1" && codesign --verify --strict "$1"
}
# Keep the exact reviewed build outside Cargo's disposable target tree.
# The cache is not a trust boundary: verify the staged bytes before use.
umask 077
cache=.retroflux/cores/$expected
mkdir -p "$out" "$cache"
tmp=$(mktemp -d "$out/.fetch.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
remember() {
    if ! cmp -s "$out/$core" "$cache/$core"; then
        cp "$out/$core" "$tmp/$core"
        verify "$tmp/$core"
        mv -f "$tmp/$core" "$cache/$core"
    fi
}
if [ -f "$out/$core" ] && verify "$out/$core"; then
    remember
    exit 0
fi
if [ -f "$cache/$core" ]; then
    cp "$cache/$core" "$tmp/$core"
    if verify "$tmp/$core"; then
        mv -f "$tmp/$core" "$out/$core"
        exit 0
    fi
    rm -f "$tmp/$core"
fi
curl -fsS -o "$tmp/core.zip" "https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/$core.zip"
unzip -p "$tmp/core.zip" "$core" > "$tmp/$core"
if ! verify "$tmp/$core"; then
    echo "Unexpected $1 build. Restore $core (SHA-256 $expected) to $cache/ and retry; see docs/compatibility.md." >&2
    exit 1
fi
mv -f "$tmp/$core" "$out/$core"
remember
