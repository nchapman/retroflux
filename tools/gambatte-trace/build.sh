#!/bin/sh
# Compile only a private, throwaway copy. Never patch a sibling checkout.
set -eu
revision=c29be25df4e65241cb91830f138e2ef93a4cbdbd
mkdir -p target
tmp=$(mktemp -d target/gambatte-trace.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
git -C ../gambatte-libretro archive -o "$PWD/$tmp/source.tar" "$revision" common libgambatte COPYING
tar -xf "$tmp/source.tar" -C "$tmp"
gb=$tmp/libgambatte

# Preserve the actual fetch (including HALT bug PC handling). The second site
# is the CB extension, not a new instruction. Refuse a changed dispatch shape.
awk '
    /^[[:space:]]*PC_READ\(opcode\);/ {
        if (++sites == 1) {
            print "const unsigned trace_pc = pc;"
            print "const unsigned long trace_cc = cycleCounter;"
        }
        print
        if (sites == 1) print "if (opcode != 0xCB)"
        op = sites == 1 ? "opcode" : "(0xCB00 | opcode)"
        print "::trace_fetch(trace_cc, trace_pc, " op ", sp, a,"
        print "    toF(updateHf2FromHf1(hf1, hf2), cf, zf), b, c, d, e, h, l);"
        next
    }
    { print }
    END { if (sites != 2) exit 1 }
' "$gb/src/cpu.cpp" > "$tmp/instrumented.cpp"

set -- "$tmp/instrumented.cpp"
for source in "$gb"/src/*.cpp "$gb"/src/mem/*.cpp "$gb"/src/sound/*.cpp "$gb"/src/video/*.cpp; do
    if [ "$source" != "$gb/src/cpu.cpp" ]; then set -- "$@" "$source"; fi
done
"${CXX:-c++}" -std=c++17 -O2 -D__LIBRETRO__ -DVIDEO_RGB565 \
    -DHAVE_STDINT_H -DHAVE_INTTYPES_H -I"$tmp/common" -I"$gb/include" \
    -I"$gb/src" -I"$gb/libretro" -I"$gb/libretro-common/include" \
    -include tools/gambatte-trace/hook.h tools/gambatte-trace/main.cpp "$@" \
    -o "$tmp/adapter"
mv "$tmp/adapter" target/gambatte-trace
