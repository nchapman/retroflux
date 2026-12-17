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
#include "inputgetter.h"
#include "gambatte_log.h"

void cartridge_set_rumble(unsigned) {}
extern "C" void gambatte_log(enum retro_log_level, const char *, ...) {}

static unsigned remaining;
static bool bus;
static unsigned frame, first;
static unsigned long long offset;

// The CPU periodically subtracts elapsed cycles from its internal clocks.
// Preserve the original timeline even for traces starting late in a recording.
void trace_rebase(unsigned long before, unsigned long after) {
    offset += before - after;
}

static void emit(const unsigned char *record, unsigned size) {
    if (first) {
        unsigned char step[4];
        for (unsigned i = 0; i < 4; ++i)
            step[i] = static_cast<unsigned char>(frame >> (8 * i));
        if (std::fwrite(step, sizeof step, 1, stdout) != 1) std::exit(4);
    }
    if (std::fwrite(record, size, 1, stdout) != 1) std::exit(4);
    --remaining;
}

void trace_bus(unsigned long ticks, unsigned address, unsigned data, BusKind kind) {
    if (!bus || !remaining) return;
    static const auto epoch = ticks;
    if (frame < first) return;
    unsigned char record[13]{};
    auto relative = offset + ticks - epoch;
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
    if (frame < first) return;
    unsigned char record[22];
    unsigned pos = 0;
    auto put = [&](unsigned long long value, unsigned bytes) {
        while (bytes--) {
            record[pos++] = static_cast<unsigned char>(value);
            value >>= 8;
        }
    };
    put(offset + ticks - epoch, 8);
    put(pc, 2);
    put(opcode, 2);
    put(sp, 2);
    for (auto reg : {a, f, b, c, d, e, h, l}) put(reg, 1);
    emit(record, sizeof record);
}

static bool positive(const char *arg, unsigned &value) {
    const char *end = arg + std::strlen(arg);
    const auto result = std::from_chars(arg, end, value);
    return result.ec == std::errc{} && result.ptr == end && value > 0;
}

struct Buttons : gambatte::InputGetter {
    unsigned mask = 0;
    unsigned operator()() override { return mask; }
};

static void replay(gambatte::GB &gb, Buttons &buttons, gambatte::video_pixel_t *pixels) {
    // Follow the pinned single-player retro_run cadence: poll before the
    // duplicate check, and stop at the first runFor chunk that reaches a blit.
    constexpr unsigned chunk = 2064;
    std::array<gambatte::uint_least32_t, chunk + 2064> audio{};
    unsigned long long samples_run = 0;
    for (frame = 1; remaining && frame <= 10000000; ++frame) {
        const int next = std::getchar();
        if (next == EOF) break;
        buttons.mask = static_cast<unsigned>(next);
        if (frame - 1 < samples_run / 35112) continue;
        long blit;
        do {
            unsigned samples = chunk;
            blit = gb.runFor(pixels, 160, audio.data(), audio.size(), samples);
            samples_run += samples;
        } while (remaining && blit == -1);
    }
}

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    bus = argc > 3 && std::string_view(argv[3]) == "bus";
    const int extra = bus ? 4 : 3;
    unsigned rom_size = 0;
    if (argc != extra && (argc != extra + 3 || std::string_view(argv[extra]) != "movie"
            || !positive(argv[extra + 1], rom_size) || !positive(argv[extra + 2], first)
            || rom_size > 8 * 1024 * 1024)) return 2;
    const std::string_view model(argv[1]);
    if (model != "dmg" && model != "cgb") return 2;
    if (!positive(argv[2], remaining)) return 2;

    alarm(30);
    std::vector<char> rom(8 * 1024 * 1024 + 1);
    const auto size = std::fread(rom.data(), 1, first ? rom_size : rom.size(), stdin);
    if (first && size != rom_size) return 2;
    if (std::ferror(stdin) || size == rom.size() || size < 32768) return 2;
    Buttons buttons;
    gambatte::GB gb;
    if (first) gb.setInputGetter(&buttons);
    const auto mode = model == "dmg" ? gambatte::GB::FORCE_DMG : gambatte::GB::FORCE_CGB;
    if (gb.load(rom.data(), size, mode) || gb.isCgb() != (model == "cgb")) return 3;

    std::array<gambatte::video_pixel_t, 160 * 144> pixels{};
    if (first) {
        replay(gb, buttons, pixels.data());
    } else {
        std::array<gambatte::uint_least32_t, 35112 + 2064> audio{};
        for (unsigned i = 0; remaining && i < 1200; ++i) {
            unsigned samples = 35112;
            gb.runFor(pixels.data(), 160, audio.data(), audio.size(), samples);
        }
    }
    if (remaining) {
        if (first) std::fprintf(stderr, "Gambatte: recording ended before trace was complete\n");
        std::fprintf(stderr, "Gambatte: %s budget exhausted (%u records missing)\n",
                     bus ? "bus" : "fetch", remaining);
        return 5;
    }
    return std::fflush(stdout) == 0 ? 0 : 4;
}
