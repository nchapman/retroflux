// Keep SDL 1.2 structs, unions and macros on the SDK side of the ABI.
#include <SDL/SDL.h>
#include <stdint.h>

SDL_Surface *mini_open(int width, int height, int use_32bit) {
    if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER) < 0)
        return NULL;
    SDL_ShowCursor(SDL_DISABLE);
    SDL_WM_SetCaption("Retroflux Miyoo Mini", NULL);
    if (!use_32bit)
        return SDL_SetVideoMode(width, height, 16, SDL_SWSURFACE);

    // The Plus's stock SDL accepts 16 bpp but scans out garbage in that mode.
    // Match Onion's display format; keep the renderer on an RGB565 surface.
    SDL_Surface *display = SDL_SetVideoMode(width, height, 32, SDL_HWSURFACE);
    if (!display)
        return NULL;
    if (display->w != width || display->h != height ||
        display->format->BitsPerPixel != 32 || display->format->Rmask != 0xff0000 ||
        display->format->Gmask != 0xff00 || display->format->Bmask != 0xff) {
        SDL_SetError("Expected a %dx%d XRGB8888 display", width, height);
        return NULL;
    }
    return SDL_CreateRGBSurface(SDL_SWSURFACE, width, height, 16, 0xf800, 0x07e0, 0x001f, 0);
}

// Onion's panel is mounted upside down. Rotate while expanding RGB565,
// leaving the logical framebuffer intact for incremental drawing and saves.
static int present_onion(SDL_Surface *screen, SDL_Surface *display) {
    if (SDL_MUSTLOCK(display) && SDL_LockSurface(display) < 0)
        return -1;
    int valid = display->pixels && (uintptr_t)display->pixels % 4 == 0 &&
                display->pitch >= display->w * 4 && display->pitch % 4 == 0;
    if (valid) {
        for (int y = 0; y < screen->h; ++y) {
            const Uint16 *src = (Uint16 *)((Uint8 *)screen->pixels + y * screen->pitch);
            Uint32 *dst = (Uint32 *)((Uint8 *)display->pixels + (screen->h - 1 - y) * display->pitch);
            for (int x = 0; x < screen->w; ++x) {
                Uint32 p = src[x];
                Uint32 r = p >> 11, g = (p >> 5) & 63, b = p & 31;
                r = (r << 3) | (r >> 2);
                g = (g << 2) | (g >> 4);
                b = (b << 3) | (b >> 2);
                dst[screen->w - 1 - x] = 0xff000000 | (r << 16) | (g << 8) | b;
            }
        }
    }
    if (SDL_MUSTLOCK(display))
        SDL_UnlockSurface(display);
    if (!valid)
        SDL_SetError("Invalid 32-bit display buffer");
    return valid ? 0 : -1;
}

int mini_flip(SDL_Surface *screen) {
    SDL_Surface *display = SDL_GetVideoSurface();
    if (screen != display && present_onion(screen, display) < 0)
        return -1;
    return SDL_Flip(display);
}

void mini_close(SDL_Surface *screen) {
    if (screen != SDL_GetVideoSurface())
        SDL_FreeSurface(screen);
    SDL_Quit();
}

uint16_t *mini_lock(SDL_Surface *screen, int width, int height, int *stride) {
    SDL_PixelFormat *format = screen->format;
    if (screen->w != width || screen->h != height || format->BytesPerPixel != 2 ||
        format->Rmask != 0xf800 || format->Gmask != 0x07e0 || format->Bmask != 0x001f ||
        screen->pitch < width * 2 || screen->pitch % 2) {
        SDL_SetError("Expected a %dx%d RGB565 surface", width, height);
        return NULL;
    }
    if (SDL_MUSTLOCK(screen) && SDL_LockSurface(screen) < 0)
        return NULL;
    if (!screen->pixels || (uintptr_t)screen->pixels % 2) {
        if (SDL_MUSTLOCK(screen))
            SDL_UnlockSurface(screen);
        SDL_SetError("Missing or unaligned video pixels");
        return NULL;
    }
    *stride = screen->pitch / 2;
    return screen->pixels;
}

void mini_unlock(SDL_Surface *screen) {
    if (SDL_MUSTLOCK(screen))
        SDL_UnlockSurface(screen);
}

// The renderer's RGB565 capture alone cannot detect a broken final conversion.
// Only read back the test pattern on the SDL dummy driver.
int mini_check_scanout(void) {
    SDL_Surface *display = SDL_GetVideoSurface();
    if (!display || display->format->BitsPerPixel != 32) {
        SDL_SetError("Expected a 32-bit display surface");
        return -1;
    }
    if (SDL_MUSTLOCK(display) && SDL_LockSurface(display) < 0)
        return -1;
    // The original quadrants are red/green over blue/white. Check all
    // four in panel order, ignoring the unused high byte of XRGB8888.
    const Uint32 *top = display->pixels;
    const Uint32 *bottom = top + (display->h - 1) * (display->pitch / 4);
    int left = display->w / 4, right = display->w * 3 / 4;
    int ok = (top[left] & 0xffffff) == 0xffffff && (top[right] & 0xffffff) == 0x0000ff &&
             (bottom[left] & 0xffffff) == 0x00ff00 && (bottom[right] & 0xffffff) == 0xff0000;
    if (SDL_MUSTLOCK(display))
        SDL_UnlockSurface(display);
    if (!ok) {
        SDL_SetError("Unexpected colors or rotation on 32-bit display");
        return -1;
    }
    return 0;
}

// Return one event at a time; preserve press/release ordering within a pump.
int mini_poll(int *key) {
    SDL_Event event;
    while (SDL_PollEvent(&event)) {
        switch (event.type) {
        case SDL_QUIT: return 1;
        case SDL_VIDEOEXPOSE: return 2;
        case SDL_ACTIVEEVENT:
            if (event.active.state & (SDL_APPINPUTFOCUS | SDL_APPACTIVE))
                return event.active.gain ? 3 : 4;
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
