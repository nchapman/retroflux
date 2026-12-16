/* Link every export and drive a session through the pinned C declarations. */
#define RETRO_IMPORT_SYMBOLS
#include "libretro.h"
#include <assert.h>
#include <string.h>

static unsigned polls, batches, frames, changes;
static bool registered, shutdown_requested;

static bool RETRO_CALLCONV environment(unsigned command, void *data)
{
    switch (command) {
    case RETRO_ENVIRONMENT_SET_VARIABLES: {
        const struct retro_variable *options = data;
        assert(!strcmp(options[0].key, "diagnostic_mode"));
        assert(!strcmp(options[0].value, "Mode; first|second"));
        assert(!options[1].key && !options[1].value);
        registered = true;
        return true;
    }
    case RETRO_ENVIRONMENT_GET_VARIABLE: {
        struct retro_variable *option = data;
        assert(registered && !strcmp(option->key, "diagnostic_mode"));
        option->value = "first";
        return true;
    }
    case RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE:
        *(bool *)data = false;
        return true;
    case RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY:
        *(const char **)data = "system";
        return true;
    case RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY:
        *(const char **)data = "save";
        return true;
    case RETRO_ENVIRONMENT_GET_CAN_DUPE:
        *(bool *)data = true;
        return true;
    case RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME:
        return *(const bool *)data;
    case RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL:
        return *(const unsigned *)data == 2;
    case RETRO_ENVIRONMENT_SET_PIXEL_FORMAT:
        return *(const enum retro_pixel_format *)data == RETRO_PIXEL_FORMAT_RGB565;
    case RETRO_ENVIRONMENT_SET_GEOMETRY: {
        const struct retro_game_geometry *g = data;
        assert(g->base_width == 1 && g->base_height == 2 && g->aspect_ratio == 1.5f);
        changes++;
        return true;
    }
    case RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO: {
        const struct retro_system_av_info *av = data;
        assert(av->geometry.max_width == 3 && av->geometry.max_height == 2);
        assert(av->timing.fps == 50 && av->timing.sample_rate == 44100);
        changes++;
        return true;
    }
    case RETRO_ENVIRONMENT_SHUTDOWN:
        shutdown_requested = true;
        return true;
    default:
        return false;
    }
}

static void RETRO_CALLCONV poll(void) { polls++; }
static int16_t RETRO_CALLCONV input(unsigned port, unsigned device, unsigned index, unsigned id)
{
    assert(polls == batches + 1);
    if (port == 1) {
        assert(device == RETRO_DEVICE_ANALOG && index == RETRO_DEVICE_INDEX_ANALOG_RIGHT);
        assert(id == RETRO_DEVICE_ID_ANALOG_X);
        return -123;
    }
    assert(!port && device == RETRO_DEVICE_JOYPAD && !index && id == RETRO_DEVICE_ID_JOYPAD_A);
    return 1;
}
static void RETRO_CALLCONV sample(int16_t l, int16_t r) { (void)l; (void)r; assert(false); }
static size_t RETRO_CALLCONV batch(const int16_t *data, size_t count)
{
    assert(count == 2 && data[0] == -123 && data[1] == 1);
    assert(data[2] == -7 && data[3] == (int16_t)batches);
    batches++;
    return count;
}
static void RETRO_CALLCONV video(const void *data, unsigned width, unsigned height, size_t pitch)
{
    assert(pitch == 6 && width == (frames == 2 ? 3u : 2u) && height == (frames == 2 ? 1u : 2u));
    assert((data == NULL) == (frames == 1));
    if (data) assert(((const uint16_t *)data)[1] == 2);
    frames++;
}

int main(void)
{
    static struct retro_system_info info;
    struct retro_system_av_info av = {0};
    const struct retro_game_info game = {NULL, "test\0data", 9, NULL};
    assert(retro_api_version() == RETRO_API_VERSION);
    retro_set_environment(environment);
    retro_set_video_refresh(video);
    retro_set_audio_sample(sample);
    retro_set_audio_sample_batch(batch);
    retro_set_input_poll(poll);
    retro_set_input_state(input);
    retro_get_system_info(&info);
    assert(!strcmp(info.library_name, "Diagnostic") && !strcmp(info.library_version, "1"));
    assert(!strcmp(info.valid_extensions, "diag") && !info.need_fullpath && !info.block_extract);
    retro_init();
    assert(retro_load_game(&game));
    retro_get_system_av_info(&av);
    assert(av.geometry.base_width == 2 && av.geometry.base_height == 2);
    assert(av.geometry.max_width == 2 && av.geometry.max_height == 2 && av.geometry.aspect_ratio == 0);
    assert(av.timing.fps == 60 && av.timing.sample_rate == 48000);
    retro_set_controller_port_device(0, RETRO_DEVICE_JOYPAD);
    assert(retro_get_region() == RETRO_REGION_NTSC);
    assert(!retro_get_memory_data(0) && !retro_get_memory_size(0));
    assert(!retro_serialize_size() && !retro_serialize(NULL, 0) && !retro_unserialize(NULL, 0));
    retro_cheat_set(0, false, "");
    retro_cheat_reset();
    retro_reset();
    for (int i = 0; i < 3; ++i) retro_run();
    assert(polls == 3 && frames == 3 && batches == 3 && changes == 2 && shutdown_requested);
    retro_unload_game();
    assert(!retro_load_game_special(0, &game, 1));
    retro_deinit();
    return 0;
}
