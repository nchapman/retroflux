/* Deterministic, contentless XRGB8888 / RGB565 software fixture. */
#define _DARWIN_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#include "libretro.h"
#include "hardware-timing.h"
#include <sys/resource.h>

static retro_environment_t environment;
static retro_video_refresh_t video;
static retro_input_poll_t poll;
static unsigned frame;
static uint32_t pixels[4][WIDTH * HEIGHT];
static uint16_t packed[4][WIDTH * HEIGHT];
static bool repeats, rgb565;

void retro_set_environment(retro_environment_t cb)
{
    environment = cb;
    bool contentless = true;
    environment(RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME, &contentless);
}

void retro_get_system_info(struct retro_system_info *info)
{
    *info = (struct retro_system_info){
        .library_name = "SW benchmark", .library_version = "1", .valid_extensions = "pulse"};
}

void retro_get_system_av_info(struct retro_system_av_info *av)
{
    *av = (struct retro_system_av_info){.geometry = {WIDTH, HEIGHT, WIDTH, HEIGHT, 4.0f / 3.0f},
                                        .timing = {60, 48000}};
}

bool retro_load_game(const struct retro_game_info *game)
{
    (void)game;
    frame = 0;
    repeats = getenv("RF_BENCH_REPEATS") != NULL;
    bool dupe = false;
    if (repeats && (!environment(RETRO_ENVIRONMENT_GET_CAN_DUPE, &dupe) || !dupe))
        return false;
    rgb565 = getenv("RF_BENCH_RGB565") != NULL;
    enum retro_pixel_format f = rgb565 ? RETRO_PIXEL_FORMAT_RGB565 : RETRO_PIXEL_FORMAT_XRGB8888;
    for (unsigned k = 0; k < 4; k++)
        for (unsigned i = 0; i < WIDTH * HEIGHT; i++) {
            unsigned r = (i % WIDTH + 40 * k) & 255, g = (i / WIDTH) & 255, b = i & 255;
            pixels[k][i] = 0xff000000 | (r << 16) | (g << 8) | b;
            packed[k][i] = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
        }
    return environment(RETRO_ENVIRONMENT_SET_PIXEL_FORMAT, &f);
}

void retro_run(void)
{
    measure_frame(frame);
    if (frame == WARMUP + INTERVAL) {
        struct rusage u;
        if (getrusage(RUSAGE_SELF, &u))
            abort();
        long kib = u.ru_maxrss;
#ifdef __APPLE__
        kib /= 1024;
#endif
        fprintf(stderr, "RSS %ld KiB p50 %.4f p99 %.4f ms\n", kib,
                intervals[INTERVAL / 2 - 1], intervals[INTERVAL * 99 / 100]);
    }
    poll();
    unsigned k = frame % 4;
    const void *p = rgb565 ? (void *)packed[k] : (void *)pixels[k];
    video((repeats && (frame & 1)) ? NULL : p, WIDTH, HEIGHT, WIDTH * (rgb565 ? 2 : 4));
    frame++;
}

unsigned retro_api_version(void) { return RETRO_API_VERSION; }
void retro_init(void) {}
void retro_deinit(void) {}
void retro_reset(void) { frame = 0; }
void retro_unload_game(void) {}
void retro_set_video_refresh(retro_video_refresh_t cb) { video = cb; }
void retro_set_input_poll(retro_input_poll_t cb) { poll = cb; }
void retro_set_input_state(retro_input_state_t cb) { (void)cb; }
void retro_set_audio_sample(retro_audio_sample_t cb) { (void)cb; }
void retro_set_audio_sample_batch(retro_audio_sample_batch_t cb) { (void)cb; }
void retro_set_controller_port_device(unsigned port, unsigned device)
{
    (void)port;
    (void)device;
}
unsigned retro_get_region(void) { return RETRO_REGION_NTSC; }
void *retro_get_memory_data(unsigned id)
{
    (void)id;
    return NULL;
}
size_t retro_get_memory_size(unsigned id)
{
    (void)id;
    return 0;
}

size_t retro_serialize_size(void) { return 0; }
bool retro_serialize(void *data, size_t len)
{
    (void)data;
    (void)len;
    return false;
}
bool retro_unserialize(const void *data, size_t len)
{
    (void)data;
    (void)len;
    return false;
}
void retro_cheat_reset(void) {}
void retro_cheat_set(unsigned i, bool enabled, const char *code)
{
    (void)i;
    (void)enabled;
    (void)code;
}
bool retro_load_game_special(unsigned type, const struct retro_game_info *info, size_t count)
{
    (void)type;
    (void)info;
    (void)count;
    return false;
}
