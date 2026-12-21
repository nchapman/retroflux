// Linux fbdev and SigmaStar SDK ABI for the Mini Plus. Only the renderer
// touches the panel handle. Load the vendor DSOs only on explicit request:
// the same ARM executable must still start on LessUI and under QEMU.
#include <dlfcn.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <mi_gfx.h>
#include <mi_sys.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>

enum { W = 640, H = 480, SOURCE = W * H * 2, PAGE = W * H * 4 };

#define SYS_API(X) X(MI_SYS_Init) X(MI_SYS_Exit) X(MI_SYS_MMA_Alloc) \
    X(MI_SYS_MMA_Free) X(MI_SYS_Mmap) X(MI_SYS_Munmap) X(MI_SYS_FlushInvCache)
#define GFX_API(X) X(MI_GFX_Open) X(MI_GFX_Close) X(MI_GFX_BitBlit) X(MI_GFX_WaitAllDone)

struct panel {
    void *sys, *gfx, *pixels;
#define DECLARE(name) __typeof__(&name) name;
    SYS_API(DECLARE)
    GFX_API(DECLARE)
    int fd, initialized, opened, allocated, changed;
    struct fb_var_screeninfo original, mode;
    MI_GFX_Surface_t src, dst;
};

void mini_video_poison(void);

int mini_panel_close(struct panel *p) {
    int failed = 0;
    if (p->opened && p->MI_GFX_WaitAllDone(TRUE, 0)) {
        // Neither source nor destination is safe to release. Keep the panel,
        // libraries and display mode alive until process exit.
        mini_video_poison();
        return -1;
    }
    if (p->changed) {
        failed |= ioctl(p->fd, FBIOPUT_VSCREENINFO, &p->original);
        failed |= ioctl(p->fd, FBIOPAN_DISPLAY, &p->original);
    }
    if (p->fd >= 0) close(p->fd);
    if (p->pixels) failed |= p->MI_SYS_Munmap(p->pixels, SOURCE);
    if (p->allocated) failed |= p->MI_SYS_MMA_Free(p->src.phyAddr);
    if (p->opened) failed |= p->MI_GFX_Close();
    if (p->initialized) failed |= p->MI_SYS_Exit();
    if (p->gfx) dlclose(p->gfx);
    if (p->sys) dlclose(p->sys);
    free(p);
    return failed;
}

static int compatible(struct panel *p) {
    const struct fb_var_screeninfo *v = &p->mode;
    struct fb_fix_screeninfo f;
    if (ioctl(p->fd, FBIOGET_FSCREENINFO, &f) || !f.smem_start ||
        f.smem_len < 3 * PAGE || f.line_length != W * 4 ||
        v->xres != W || v->yres != H || v->xoffset || v->bits_per_pixel != 32 ||
        v->red.offset != 16 || v->green.offset != 8 || v->blue.offset ||
        v->red.length != 8 || v->green.length != 8 || v->blue.length != 8)
        return 0;
    p->dst.phyAddr = f.smem_start;
    return 1;
}

struct panel *mini_panel_open(void) {
    struct panel *p = calloc(1, sizeof(*p));
    if (!p) return NULL;
    p->fd = -1;
#define REQUIRE(test) do { if (!(test)) { fprintf(stderr, "MI_GFX: %s failed\n", #test); goto fail; } } while (0)
    p->sys = dlopen("/config/lib/libmi_sys.so", RTLD_NOW);
    p->gfx = dlopen("/config/lib/libmi_gfx.so", RTLD_NOW);
    REQUIRE(p->sys && p->gfx);
#define SYS(name) REQUIRE((p->name = dlsym(p->sys, #name)) != NULL);
#define GFX(name) REQUIRE((p->name = dlsym(p->gfx, #name)) != NULL);
    SYS_API(SYS)
    GFX_API(GFX)
    REQUIRE(!p->MI_SYS_Init());
    p->initialized = 1;
    REQUIRE(!p->MI_GFX_Open());
    p->opened = 1;
    p->fd = open("/dev/fb0", O_RDWR | O_CLOEXEC);
    REQUIRE(p->fd >= 0 && !ioctl(p->fd, FBIOGET_VSCREENINFO, &p->mode));
    REQUIRE(compatible(p));
    p->original = p->mode;
    p->mode.yres_virtual = 3 * H;
    p->mode.yoffset = 0;
    REQUIRE(!ioctl(p->fd, FBIOPUT_VSCREENINFO, &p->mode));
    p->changed = 1;
    REQUIRE(!ioctl(p->fd, FBIOGET_VSCREENINFO, &p->mode));
    REQUIRE(compatible(p) && p->mode.yres_virtual == 3 * H && !p->mode.yoffset);
    p->src.eColorFmt = E_MI_GFX_FMT_RGB565;
    p->dst.eColorFmt = E_MI_GFX_FMT_ARGB8888;
    p->src.u32Width = p->dst.u32Width = W;
    p->src.u32Height = p->dst.u32Height = H;
    p->src.u32Stride = W * 2;
    p->dst.u32Stride = W * 4;
    REQUIRE(!p->MI_SYS_MMA_Alloc(NULL, SOURCE, &p->src.phyAddr));
    p->allocated = 1;
    REQUIRE(!p->MI_SYS_Mmap(p->src.phyAddr, SOURCE, &p->pixels, TRUE) && p->pixels);
    REQUIRE(!((uintptr_t)p->pixels % sizeof(uint16_t)));
    memset(p->pixels, 0, SOURCE);
    return p;
fail:
    if (mini_panel_close(p)) fprintf(stderr, "MI_GFX: rollback failed\n");
    return NULL;
}

uint16_t *mini_panel_pixels(struct panel *p) {
    return p->pixels;
}

int mini_panel_flush(struct panel *p) {
    return p->MI_SYS_FlushInvCache(p->pixels, SOURCE);
}

int mini_panel_blit(struct panel *p, unsigned page, MI_U16 *fence) {
    if (page >= 3) return -1;
    MI_GFX_Surface_t dst = p->dst;
    dst.phyAddr += page * PAGE;
    MI_GFX_Rect_t rect = {.u32Width = W, .u32Height = H};
    MI_GFX_Opt_t opt = {.eRotate = E_MI_GFX_ROTATE_180, .eSrcDfbBldOp = E_MI_GFX_DFB_BLD_ONE};
    return p->MI_GFX_BitBlit(&p->src, &rect, &dst, &rect, &opt, fence);
}

int mini_panel_wait(struct panel *p, MI_U16 fence) {
    return p->MI_GFX_WaitAllDone(FALSE, fence);
}

int mini_panel_pan(int fd, unsigned page) {
    struct fb_var_screeninfo mode;
    if (page >= 3 || ioctl(fd, FBIOGET_VSCREENINFO, &mode)) return -1;
    mode.yoffset = page * H;
    return ioctl(fd, FBIOPAN_DISPLAY, &mode);
}

// Read only the hidden test page, never the panel being scanned out.
int mini_panel_readback(struct panel *p, uint32_t *pixels) {
    // Map from zero as Onion does: this fbdev may ignore mmap offsets.
    uint8_t *buffer = mmap(NULL, 2 * PAGE, PROT_READ, MAP_SHARED, p->fd, 0);
    if (buffer == MAP_FAILED) return -1;
    memcpy(pixels, buffer + PAGE, PAGE);
    return munmap(buffer, 2 * PAGE);
}
