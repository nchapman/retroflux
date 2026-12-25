/* Contentless Linux GL fixture. Compile with WIDTH and HEIGHT fixed per run. */
#define _POSIX_C_SOURCE 200809L
#include "libretro.h"
#include "hardware-timing.h"
#include <GL/glcorearb.h>
#include <assert.h>
#include <string.h>

static retro_environment_t environment;
static retro_video_refresh_t video;
static retro_input_poll_t poll;
static struct retro_hw_render_callback hw;
static unsigned frame;

static PFNGLBINDFRAMEBUFFERPROC bind_framebuffer;
static PFNGLCLEARCOLORPROC color;
static PFNGLCLEARPROC clear;
static PFNGLENABLEPROC enable;
static PFNGLSCISSORPROC scissor;

static void context_reset(void)
{
    bind_framebuffer = (PFNGLBINDFRAMEBUFFERPROC)hw.get_proc_address("glBindFramebuffer");
    color = (PFNGLCLEARCOLORPROC)hw.get_proc_address("glClearColor");
    clear = (PFNGLCLEARPROC)hw.get_proc_address("glClear");
    enable = (PFNGLENABLEPROC)hw.get_proc_address("glEnable");
    scissor = (PFNGLSCISSORPROC)hw.get_proc_address("glScissor");
    assert(bind_framebuffer && color && clear && enable && scissor);
}

void retro_set_environment(retro_environment_t cb)
{
    environment = cb;
    bool contentless = true;
    environment(RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME, &contentless);
}

void retro_get_system_info(struct retro_system_info *info)
{
    *info = (struct retro_system_info){
        .library_name = "GL benchmark", .library_version = "1", .valid_extensions = "pulse"
    };
}

void retro_get_system_av_info(struct retro_system_av_info *av)
{
    *av = (struct retro_system_av_info){
        .geometry = {WIDTH, HEIGHT, WIDTH, HEIGHT, 4.0f / 3.0f},
        .timing = {60, 48000}
    };
}

bool retro_load_game(const struct retro_game_info *game)
{
    hw = (struct retro_hw_render_callback){
        .context_type = RETRO_HW_CONTEXT_OPENGL_CORE,
        .version_major = 3, .version_minor = 3,
        .bottom_left_origin = true, .context_reset = context_reset
    };
    frame = 0;
    /* Library launches supply an identity for save slots; headless runs need none. */
    (void)game;
    return environment(RETRO_ENVIRONMENT_SET_HW_RENDER, &hw);
}

void retro_run(void)
{
    poll();
    GLuint fbo = hw.get_current_framebuffer();
    assert(fbo);
    bind_framebuffer(GL_FRAMEBUFFER, fbo);
    enable(GL_SCISSOR_TEST);
    scissor(0, 0, WIDTH, HEIGHT);
    color(0.1f, 0.2f, 0.4f, 1);
    clear(GL_COLOR_BUFFER_BIT);
    /* A moving amber bar in the upper half makes stale or inverted output visible. */
    scissor((frame++ * 4) % (WIDTH - 32), HEIGHT / 2, 32, HEIGHT / 2);
    color(1, 0.7f, 0, 1);
    clear(GL_COLOR_BUFFER_BIT);
    scissor(0, 0, WIDTH, HEIGHT);
    video(RETRO_HW_FRAME_BUFFER_VALID, WIDTH, HEIGHT, 0);
    measure_frame(frame);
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
void retro_set_controller_port_device(unsigned port, unsigned device) { (void)port; (void)device; }
unsigned retro_get_region(void) { return RETRO_REGION_NTSC; }
void *retro_get_memory_data(unsigned id) { (void)id; return NULL; }
size_t retro_get_memory_size(unsigned id) { (void)id; return 0; }
/* A save captures the moving bar's next position, not any display state. */
size_t retro_serialize_size(void) { return sizeof(frame); }
bool retro_serialize(void *data, size_t len)
{
    if (!data || len < sizeof(frame)) return false;
    memcpy(data, &frame, sizeof(frame));
    return true;
}
bool retro_unserialize(const void *data, size_t len)
{
    if (!data || len != sizeof(frame)) return false;
    memcpy(&frame, data, sizeof(frame));
    return true;
}
void retro_cheat_reset(void) {}
void retro_cheat_set(unsigned i, bool enabled, const char *code) { (void)i; (void)enabled; (void)code; }
bool retro_load_game_special(unsigned type, const struct retro_game_info *info, size_t count)
{
    (void)type; (void)info; (void)count;
    return false;
}
