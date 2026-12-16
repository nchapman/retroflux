// Independent ABI fixture. Inspection must never call lifecycle or playback exports.
#include <stdlib.h>
#include "libretro.h"

unsigned retro_api_version(void) {
#ifdef BAD_API
    return RETRO_API_VERSION + 1;
#else
    return RETRO_API_VERSION;
#endif
}

void retro_get_system_info(struct retro_system_info *info) {
#ifdef BAD_API
    abort();
#endif
    info->library_name = "Fixture";
    info->library_version = "0.2";
    info->valid_extensions = "gb|gbc|dmg";
    info->need_fullpath = true;
    info->block_extract = false;
#ifdef NULL_NAME
    info->library_name = NULL;
#elif defined(BAD_VERSION)
    info->library_version = "\xff";
#elif defined(NO_EXTENSIONS)
    info->valid_extensions = NULL;
#endif
}

void retro_set_environment(retro_environment_t cb) { abort(); }
void retro_set_video_refresh(retro_video_refresh_t cb) { abort(); }
void retro_set_audio_sample(retro_audio_sample_t cb) { abort(); }
void retro_set_audio_sample_batch(retro_audio_sample_batch_t cb) { abort(); }
void retro_set_input_poll(retro_input_poll_t cb) { abort(); }
void retro_set_input_state(retro_input_state_t cb) { abort(); }
void retro_init(void) { abort(); }
void retro_deinit(void) { abort(); }
void retro_get_system_av_info(struct retro_system_av_info *info) { abort(); }
void retro_set_controller_port_device(unsigned port, unsigned device) { abort(); }
void retro_reset(void) { abort(); }
#ifndef MISSING_RUN
void retro_run(void) { abort(); }
#endif
size_t retro_serialize_size(void) { abort(); }
bool retro_serialize(void *data, size_t size) { abort(); }
bool retro_unserialize(const void *data, size_t size) { abort(); }
void retro_cheat_reset(void) { abort(); }
void retro_cheat_set(unsigned index, bool enabled, const char *code) { abort(); }
bool retro_load_game(const struct retro_game_info *game) { abort(); }
bool retro_load_game_special(unsigned type, const struct retro_game_info *info, size_t count) { abort(); }
void retro_unload_game(void) { abort(); }
unsigned retro_get_region(void) { abort(); }
void *retro_get_memory_data(unsigned id) { abort(); }
size_t retro_get_memory_size(unsigned id) { abort(); }
