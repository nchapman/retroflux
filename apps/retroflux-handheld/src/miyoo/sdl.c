// Keep SDL 1.2 structs, unions and macros on the SDK side of the ABI.
#include <SDL/SDL.h>
#include <stdint.h>

SDL_Surface *mini_open(int width, int height) {
    if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER) < 0)
        return NULL;
    SDL_ShowCursor(SDL_DISABLE);
    SDL_WM_SetCaption("Retroflux Miyoo Mini", NULL);
    // LessUI's SDL handles rotation, conversion and scanout in SDL_Flip.
    return SDL_SetVideoMode(width, height, 16, SDL_SWSURFACE);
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
