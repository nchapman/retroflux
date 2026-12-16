#!/bin/sh
# Run from the repository root after build.sh. No external cartridge needed.
set -eu
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
adapter=target/gambatte-trace

# LDH round-trip, SWAP A, CALL/RET, request VBlank, EI, NOP, RETI.
dd if=/dev/zero of="$tmp/rom" bs=32768 count=1 2>/dev/null
xxd -r - "$tmp/rom" <<'EOF_ROM'
0040: d9
0100: 3e01 e080 f080 cb37 cd20 013e 01e0 ffe0
0110: 0ffb 00
0120: c9
EOF_ROM

# Little-endian ticks, address, data, kind, reserved.
xxd -r -p > "$tmp/expected" <<'EOF_BUS'
0000000000000000 0001 3e 00 00
0400000000000000 0101 01 01 00
0800000000000000 0201 e0 00 00
0c00000000000000 0301 80 01 00
1000000000000000 80ff 01 02 00
1400000000000000 0401 f0 00 00
1800000000000000 0501 80 01 00
1c00000000000000 80ff 01 01 00
2000000000000000 0601 cb 00 00
2400000000000000 0701 37 00 00
2800000000000000 0801 cd 00 00
2c00000000000000 0901 20 01 00
3000000000000000 0a01 01 01 00
3800000000000000 fdff 01 02 00
3c00000000000000 fcff 0b 02 00
4000000000000000 2001 c9 00 00
4400000000000000 fcff 0b 01 00
4800000000000000 fdff 01 01 00
5000000000000000 0b01 3e 00 00
5400000000000000 0c01 01 01 00
5800000000000000 0d01 e0 00 00
5c00000000000000 0e01 ff 01 00
6000000000000000 ffff 01 02 00
6400000000000000 0f01 e0 00 00
6800000000000000 1001 0f 01 00
6c00000000000000 0fff 01 02 00
7000000000000000 1101 fb 00 00
7400000000000000 1201 00 00 00
8000000000000000 fdff 01 02 00
8400000000000000 fcff 13 02 00
8c00000000000000 4000 d9 00 00
9000000000000000 fcff 13 01 00
9400000000000000 fdff 01 01 00
9c00000000000000 1301 00 00 00
EOF_BUS

for model in dmg cgb; do
    "$adapter" "$model" 34 bus < "$tmp/rom" > "$tmp/actual"
    cmp "$tmp/expected" "$tmp/actual"
    # Stop between CB and its extension, not at an instruction boundary.
    "$adapter" "$model" 9 bus < "$tmp/rom" > "$tmp/actual"
    dd if="$tmp/expected" bs=13 count=9 2>/dev/null | cmp - "$tmp/actual"
done
if "$adapter" dmg 1 unknown < "$tmp/rom" > "$tmp/actual"; then exit 1; fi
