// Keep SDL 1.2 structs, unions and macros on the SDK side of the ABI.
#define _GNU_SOURCE
#include <SDL/SDL.h>
#include <stdint.h>
#include <stdio.h>
#ifdef __arm__
#include <dlfcn.h>
#include <mi_gfx.h>
static __typeof__(&MI_GFX_WaitAllDone) drain;
#endif

// Both backends share SDL's display. Once a drain fails even SDL_Quit
// could free a live DMA buffer or reset the framebuffer beneath a blit.
static int poisoned;

void mini_video_poison(void) {
    poisoned = 1;
    fprintf(stderr, "MI_GFX drain failed; retaining display resources until exit\n");
}

void mini_quit(void) {
    if (!poisoned) SDL_Quit();
}

static int display_ready(void) {
    if (poisoned) SDL_SetError("Display DMA still outstanding");
    return !poisoned;
}

SDL_Surface *mini_open(int width, int height, int use_32bit, int require_drain) {
    if (!display_ready()) return NULL;
#ifdef __arm__
    // Resolve the same vendor dependency as LessUI's SDL, not a second SDK.
    drain = use_32bit ? NULL : dlsym(RTLD_DEFAULT, "MI_GFX_WaitAllDone");
    if (require_drain && !drain) {
        SDL_SetError("SDL display requires MI_GFX_WaitAllDone");
        return NULL;
    }
#else
    (void)require_drain;
#endif
    if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER) < 0)
        return NULL;
    SDL_ShowCursor(SDL_DISABLE);
    SDL_WM_SetCaption("Retroflux Miyoo Mini", NULL);
    // Stock SDL accepts 16 bpp on Onion but requires a 32-bit display.
    return SDL_SetVideoMode(width, height, use_32bit ? 32 : 16,
                            use_32bit ? SDL_HWSURFACE : SDL_SWSURFACE);
}

int mini_flip(SDL_Surface *screen) {
    if (!display_ready()) return -1;
    int result = SDL_Flip(screen);
#ifdef __arm__
    // LessUI SDL 0e09195 can submit the surface itself if shadow allocation
    // fails. Drain even on flip errors, before another draw or SDL shutdown.
    if (drain && drain(TRUE, 0)) {
        mini_video_poison();
        SDL_SetError("Cannot drain display DMA");
        return -1;
    }
#endif
    return result;
}

void *mini_lock(SDL_Surface *screen, int width, int height, int bytes, int *stride) {
    if (!display_ready()) return NULL;
    const SDL_PixelFormat *f = screen->format;
    int rgb565 = bytes == 2 && f->Rmask == 0xf800 && f->Gmask == 0x07e0 && f->Bmask == 0x001f;
    int xrgb8888 = bytes == 4 && f->Rmask == 0xff0000 && f->Gmask == 0xff00 && f->Bmask == 0xff;
    if (screen->w != width || screen->h != height || f->BytesPerPixel != bytes ||
        f->BitsPerPixel != bytes * 8 || !(rgb565 || xrgb8888)) {
        SDL_SetError("Expected a %dx%d %s surface", width, height, bytes == 2 ? "RGB565" : "XRGB8888");
        return NULL;
    }
    if (SDL_MUSTLOCK(screen) && SDL_LockSurface(screen) < 0)
        return NULL;
    if (!screen->pixels || (uintptr_t)screen->pixels % bytes ||
        screen->pitch < width * bytes || screen->pitch % bytes) {
        if (SDL_MUSTLOCK(screen))
            SDL_UnlockSurface(screen);
        SDL_SetError("Invalid SDL pixel buffer");
        return NULL;
    }
    *stride = screen->pitch / bytes;
    return screen->pixels;
}

void mini_unlock(SDL_Surface *screen) {
    if (SDL_MUSTLOCK(screen))
        SDL_UnlockSurface(screen);
}

// Return one event at a time; preserve press/release ordering within a pump.
int mini_poll(int *key) {
    SDL_Event event;
    while (SDL_PollEvent(&event)) {
        switch (event.type) {
        case SDL_QUIT: return 1;
        case SDL_VIDEOEXPOSE: return 2;
        case SDL_ACTIVEEVENT:
            if (event.active.state & (SDL_APPINPUTFOCUS | SDL_APPACTIVE)) {
                const Uint8 required = SDL_APPINPUTFOCUS | SDL_APPACTIVE;
                return event.active.gain && (SDL_GetAppState() & required) == required ? 3 : 4;
            }
            break;
        case SDL_KEYDOWN:
        case SDL_KEYUP:
            *key = event.key.keysym.sym;
            return event.type == SDL_KEYDOWN ? 5 : 6;
        }
    }
    return 0;
}

// Exercise the same keyboard event ABI under the SDK dummy driver.
int mini_tap(int key) {
    SDL_Event event = {0};
    event.key.keysym.sym = (SDLKey)key;
    event.type = SDL_KEYDOWN;
    event.key.state = SDL_PRESSED;
    if (SDL_PushEvent(&event) < 0)
        return -1;
    event.type = SDL_KEYUP;
    event.key.state = SDL_RELEASED;
    return SDL_PushEvent(&event);
}
