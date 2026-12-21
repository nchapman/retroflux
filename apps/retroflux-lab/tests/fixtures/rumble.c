// No content or physical controller required. Exercise the public callback ABI.
#include <libretro.h>
#include <string.h>

static retro_environment_t env;
static retro_audio_sample_t sample;
static struct retro_rumble_interface motors;
static const char *mode;
static unsigned frame;
static bool restored;

void retro_set_environment(retro_environment_t cb) {
    env = cb;
    bool supported = true;
    env(RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME, &supported);
    struct retro_variable variables[] = {
        {"feedback", "Feedback; normal|repeat|change|miss|off|restore|require"},
        {NULL, NULL},
    };
    env(RETRO_ENVIRONMENT_SET_VARIABLES, variables);
}

bool retro_load_game(const struct retro_game_info *game) {
    struct retro_variable option = {"feedback", NULL};
    if (!env(RETRO_ENVIRONMENT_GET_VARIABLE, &option) || !option.value)
        return false;
    mode = option.value;
    bool enabled = strcmp(mode, "off") && env(RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE, &motors);
    return enabled || strcmp(mode, "require");
}

void retro_run(void) {
    frame++;
    // Expose accidental negotiation even when only default channels are compared.
    sample(motors.set_rumble_state != NULL, 0);
    if (!motors.set_rumble_state)
        return;
    if (frame == 1) {
        motors.set_rumble_state(1, RETRO_RUMBLE_STRONG, 65535);
        motors.set_rumble_state(1, RETRO_RUMBLE_WEAK, 300);
    } else if (frame == 2) {
        if (!strcmp(mode, "repeat")) {
            motors.set_rumble_state(1, RETRO_RUMBLE_STRONG, 0);
            motors.set_rumble_state(1, RETRO_RUMBLE_STRONG, 65535);
        }
        bool change = !strcmp(mode, "change") || (restored && !strcmp(mode, "restore"));
        motors.set_rumble_state(1, RETRO_RUMBLE_WEAK, change ? 513 : 257);
    } else if (frame == 3 && strcmp(mode, "miss")) {
        motors.set_rumble_state(1, RETRO_RUMBLE_STRONG, 0);
    }
}

size_t retro_serialize_size(void) { return sizeof(frame); }
bool retro_serialize(void *data, size_t len) {
    if (len != sizeof(frame)) return false;
    memcpy(data, &frame, len);
    return true;
}
bool retro_unserialize(const void *data, size_t len) {
    if (len != sizeof(frame)) return false;
    memcpy(&frame, data, len);
    restored = true;
    return true;
}
void retro_reset(void) { frame = 0; }
void retro_get_system_info(struct retro_system_info *info) {
    *info = (struct retro_system_info){"Feedback", "1", "", false, false};
}
void retro_get_system_av_info(struct retro_system_av_info *info) {
    *info = (struct retro_system_av_info){{1, 1, 1, 1, 1}, {60, 48000}};
}
unsigned retro_api_version(void) { return RETRO_API_VERSION; }
void retro_init(void) {}
void retro_deinit(void) {}
void retro_unload_game(void) {}
void retro_set_video_refresh(retro_video_refresh_t cb) {}
void retro_set_audio_sample(retro_audio_sample_t cb) { sample = cb; }
void retro_set_audio_sample_batch(retro_audio_sample_batch_t cb) {}
void retro_set_input_poll(retro_input_poll_t cb) {}
void retro_set_input_state(retro_input_state_t cb) {}
void retro_set_controller_port_device(unsigned port, unsigned device) {}
void retro_cheat_reset(void) {}
void retro_cheat_set(unsigned index, bool enabled, const char *code) {}
bool retro_load_game_special(unsigned type, const struct retro_game_info *info, size_t n) { return false; }
unsigned retro_get_region(void) { return RETRO_REGION_NTSC; }
void *retro_get_memory_data(unsigned id) { return NULL; }
size_t retro_get_memory_size(unsigned id) { return 0; }
