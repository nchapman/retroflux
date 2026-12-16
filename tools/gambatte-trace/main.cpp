// Local test adapter for libretro/gambatte-libretro (GPL-2.0-only).
// No sockets, firmware, persistent data or frontend callbacks.
#include <array>
#include <charconv>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string_view>
#include <unistd.h>
#include <vector>

#include "gambatte.h"
#include "gambatte_log.h"

void cartridge_set_rumble(unsigned) {}
extern "C" void gambatte_log(enum retro_log_level, const char *, ...) {}

static unsigned remaining;
static bool bus;

static void emit(const unsigned char *record, unsigned size) {
    if (std::fwrite(record, size, 1, stdout) != 1) std::exit(4);
    --remaining;
}

void trace_bus(unsigned long ticks, unsigned address, unsigned data, BusKind kind) {
    if (!bus || !remaining) return;
    static const auto epoch = ticks;
    unsigned char record[13]{};
    auto relative = ticks - epoch;
    for (unsigned i = 0; i < 8; ++i) {
        record[i] = static_cast<unsigned char>(relative);
        relative >>= 8;
    }
    record[8] = static_cast<unsigned char>(address);
    record[9] = static_cast<unsigned char>(address >> 8);
    record[10] = static_cast<unsigned char>(data);
    record[11] = static_cast<unsigned char>(kind);
    emit(record, sizeof record);
}

void trace_fetch(unsigned long ticks, unsigned pc, unsigned opcode, unsigned sp,
                 unsigned a, unsigned f, unsigned b, unsigned c, unsigned d,
                 unsigned e, unsigned h, unsigned l) {
    // Finish the current runFor so that normal teardown and I/O checks run.
    if (bus || !remaining) return;
    static const auto epoch = ticks;
    unsigned char record[22];
    unsigned pos = 0;
    auto put = [&](unsigned long long value, unsigned bytes) {
        while (bytes--) {
            record[pos++] = static_cast<unsigned char>(value);
            value >>= 8;
        }
    };
    put(ticks - epoch, 8);
    put(pc, 2);
    put(opcode, 2);
    put(sp, 2);
    for (auto reg : {a, f, b, c, d, e, h, l}) put(reg, 1);
    emit(record, sizeof record);
}

int main(int argc, char **argv) {
    bus = argc == 4 && std::string_view(argv[3]) == "bus";
    if (argc != 3 && !bus) return 2;
    const std::string_view model(argv[1]);
    if (model != "dmg" && model != "cgb") return 2;
    const char *end = argv[2] + std::strlen(argv[2]);
    const auto parsed = std::from_chars(argv[2], end, remaining);
    if (parsed.ec != std::errc{} || parsed.ptr != end || remaining == 0) return 2;

    alarm(30);
    std::vector<char> rom(8 * 1024 * 1024 + 1);
    const auto size = std::fread(rom.data(), 1, rom.size(), stdin);
    if (std::ferror(stdin) || size == rom.size() || size < 32768) return 2;
    gambatte::GB gb;
    const auto mode = model == "dmg" ? gambatte::GB::FORCE_DMG : gambatte::GB::FORCE_CGB;
    if (gb.load(rom.data(), size, mode) || gb.isCgb() != (model == "cgb")) return 3;

    // Also bound guests that halt indefinitely. This budget keeps the CPU
    // cycle counter well below its rebase even in CGB double speed.
    std::array<gambatte::video_pixel_t, 160 * 144> pixels{};
    std::array<gambatte::uint_least32_t, 35112 + 2064> audio{};
    for (unsigned i = 0; remaining && i < 1200; ++i) {
        unsigned samples = 35112;
        gb.runFor(pixels.data(), 160, audio.data(), audio.size(), samples);
    }
    if (remaining) {
        std::fprintf(stderr, "Gambatte: %s budget exhausted (%u records missing)\n",
                     bus ? "bus" : "fetch", remaining);
        return 5;
    }
    return std::fflush(stdout) == 0 ? 0 : 4;
}
