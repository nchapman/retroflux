// Keep SDL 1.2 structs, unions and macros on the SDK side of the ABI.
#include <SDL/SDL.h>
#include <stdint.h>

SDL_Surface *mini_open(int width, int height, int use_32bit) {
    if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER) < 0)
        return NULL;
    SDL_ShowCursor(SDL_DISABLE);
    SDL_WM_SetCaption("Retroflux Miyoo Mini", NULL);
    // Stock SDL accepts 16 bpp on Onion but requires a 32-bit display.
    return SDL_SetVideoMode(width, height, use_32bit ? 32 : 16,
                            use_32bit ? SDL_HWSURFACE : SDL_SWSURFACE);
}

void *mini_lock(SDL_Surface *screen, int width, int height, int bytes, int *stride) {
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
