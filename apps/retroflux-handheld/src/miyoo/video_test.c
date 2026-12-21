// ARM/QEMU fault injection against the SDK declarations and real video shims.
#include "sdl.c"
#include "gfx.c"
#include <assert.h>

static int flips, waits, releases, fail_wait, quits;

void SDL_Quit(void) { quits++; }
static Uint8 state;

MI_S32 MI_GFX_WaitAllDone(MI_BOOL all, MI_U16 fence) {
    assert(all && fence == 0);
    waits++;
    return fail_wait ? -1 : 0;
}

static MI_S32 release(void) {
    releases++;
    return 0;
}

int SDL_Flip(SDL_Surface *surface) {
    assert(surface);
    flips++;
    return 0;
}

int SDL_PollEvent(SDL_Event *event) {
    event->type = SDL_ACTIVEEVENT;
    event->active.state = SDL_APPACTIVE;
    event->active.gain = 1;
    return 1;
}

Uint8 SDL_GetAppState(void) { return state; }

int main(int argc, char **argv) {
    assert(argc == 2);
    if (!strcmp(argv[1], "focus")) {
        int key;
        state = SDL_APPACTIVE;
        assert(mini_poll(&key) == 4);
        state |= SDL_APPINPUTFOCUS;
        assert(mini_poll(&key) == 3);
    } else if (!strcmp(argv[1], "close")) {
        struct panel *p = calloc(1, sizeof(*p));
        p->fd = -1;
        p->opened = 1;
        p->MI_GFX_WaitAllDone = MI_GFX_WaitAllDone;
        p->MI_GFX_Close = release;
        fail_wait = 1;
        assert(mini_panel_close(p) != 0);
        assert(waits == 1 && releases == 0);
    } else if (!strcmp(argv[1], "flip")) {
        SDL_Surface *screen = mini_open(640, 480, 0, 1);
        assert(screen);
        assert(mini_flip(screen) == 0);
        assert(flips == 1 && waits == 1);
        fail_wait = 1;
        assert(mini_flip(screen) < 0);
        int stride;
        assert(!mini_lock(screen, 640, 480, 2, &stride));
        assert(mini_flip(screen) < 0 && flips == 2);
        assert(!mini_open(640, 480, 0, 1));
    } else {
        return 2;
    }
    mini_quit();
    assert(quits == (!strcmp(argv[1], "focus") ? 1 : 0));
}
