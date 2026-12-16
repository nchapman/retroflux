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
    /cycleCounter_ = mem_\.resetCounters\(cycleCounter_\);/ {
        ++rebases
        print "{ const auto before = cycleCounter_;"
        print
        print "  ::trace_rebase(before, cycleCounter_); }"
        next
    }
    /^#define PC_READ\(dest\)/ {
        if (!sub(/mem_\.read\(/, "::trace_read(mem_, ")) exit 1
        print
        sub(/PC_READ/, "OP_READ")
        if (!sub(/cycleCounter\)/, "cycleCounter, BusKind::Fetch)")) exit 1
        print
        next
    }
    # Includes the direct LD A,(HL-) read outside the READ macro. Only
    # instrument FF macros, not the internal IF/IE checks for the HALT bug.
    {
        reads += sub(/mem_\.read\(/, "::trace_read(mem_, ")
        writes += sub(/mem_\.write\(/, "::trace_write(mem_, ")
    }
    /^#define FF_READ/  { ffreads += sub(/mem_\.ff_read\(/, "::trace_read<true>(mem_, ") }
    /^#define FF_WRITE/ { ffwrites += sub(/mem_\.ff_write\(/, "::trace_write<true>(mem_, ") }
    /^[[:space:]]*PC_READ\(opcode\);/ {
        if (++sites == 1) {
            print "const unsigned trace_pc = pc;"
            print "const unsigned long trace_cc = cycleCounter;"
        }
        sub(/PC_READ/, "OP_READ")
        print
        if (sites == 1) print "if (opcode != 0xCB)"
        op = sites == 1 ? "opcode" : "(0xCB00 | opcode)"
        print "::trace_fetch(trace_cc, trace_pc, " op ", sp, a,"
        print "    toF(updateHf2FromHf1(hf1, hf2), cf, zf), b, c, d, e, h, l);"
        next
    }
    { print }
    END { if (sites != 2 || rebases != 1 || reads != 2 || writes != 1 || ffreads != 1 || ffwrites != 1) exit 1 }
' "$gb/src/cpu.cpp" > "$tmp/instrumented.cpp"

# Interrupt entry pushes PC outside CPU::process. Exclude cheat writes.
awk '
    { pushes += sub(/memory\.write\(sp_,/, "::trace_write(memory, sp_,"); print }
    END { if (pushes != 2) exit 1 }
' "$gb/src/interrupter.cpp" > "$tmp/interrupts.cpp"

mv "$tmp/instrumented.cpp" "$gb/src/cpu.cpp"
mv "$tmp/interrupts.cpp" "$gb/src/interrupter.cpp"
set -- "$gb"/src/*.cpp "$gb"/src/mem/*.cpp "$gb"/src/sound/*.cpp "$gb"/src/video/*.cpp
"${CXX:-c++}" -std=c++17 -O2 -D__LIBRETRO__ -DVIDEO_RGB565 \
    -DHAVE_STDINT_H -DHAVE_INTTYPES_H -I"$tmp/common" -I"$gb/include" \
    -I"$gb/src" -I"$gb/libretro" -I"$gb/libretro-common/include" \
    -include tools/gambatte-trace/hook.h tools/gambatte-trace/main.cpp "$@" \
    -o "$tmp/adapter"
mv "$tmp/adapter" target/gambatte-trace
