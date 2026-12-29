/* StepCore SDL 1.2 shim (see SDL/SDL.h).
 *
 * The video surface is a 16-bit RGB565 software buffer in guest memory.
 * SDL_Flip converts it to RGBA8, uploads it as texture handle 1
 * (SC_GFX_CREATE_TEXTURE, suspends the call until the host answers) and
 * presents a full-viewport sprite (SC_GFX_FRAME: CLEAR + SPRITE + PRESENT).
 * If the pixels did not change since the last Flip, nothing is uploaded.
 *
 * Keyboard: SDL_PollEvent drains stdin when it is readable (SC_POLL_IN) and
 * turns bytes into SDL_KEYDOWN events; arrows arrive as ESC [ A/B/C/D.
 * Keystate reads as SDL_PRESSED for the frame that received the key.
 */
#include <SDL/SDL.h>
#include <sc_syscalls.h>

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define SCR_W_MAX 1024
#define SCR_H_MAX 1024
#define EVQ_CAP 16

static SDL_Surface video_surface;
static SDL_PixelFormat video_format;
static Uint16 *last_pixels = NULL;     /* previous frame for the dirty check */
static int surf_w = 0, surf_h = 0;
static int view_w = 0, view_h = 0;
static char errbuf[128];
static Uint8 keystate[SDLK_LAST];

static SDL_Event evq[EVQ_CAP];
static int evq_head = 0, evq_tail = 0;

static void set_err(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(errbuf, sizeof errbuf, fmt, ap);
    va_end(ap);
}

const char *SDL_GetError(void) {
    return errbuf;
}

int SDL_Init(Uint32 flags) {
    (void)flags;
    return 0;
}

int SDL_InitSubSystem(Uint32 flags) {
    return SDL_Init(flags);
}

void SDL_QuitSubSystem(Uint32 flags) {
    (void)flags;
}

void SDL_Quit(void) {}

Uint32 SDL_WasInit(Uint32 flags) {
    return flags & SDL_INIT_VIDEO;
}

SDL_Surface *SDL_SetVideoMode(int width, int height, int bpp, Uint32 flags) {
    sc_gfx_size_args_t sa;
    uint32_t wv = 0, hv = 0;

    if (bpp != 16) {
        set_err("SDL_SetVideoMode: only 16bpp surfaces are supported (got %d)", bpp);
        return NULL;
    }
    if (width <= 0 || height <= 0 || width > SCR_W_MAX || height > SCR_H_MAX) {
        set_err("SDL_SetVideoMode: bad size %dx%d", width, height);
        return NULL;
    }
    sa.w_ptr = (uint32_t)(uintptr_t)&wv;
    sa.h_ptr = (uint32_t)(uintptr_t)&hv;
    if (sc_sys(SC_KIND_GFX_SIZE, (int)(uintptr_t)&sa, (int)sizeof sa) < 0) {
        set_err("SDL_SetVideoMode: no gfx sink (EFF_GFX_SIZE failed)");
        return NULL;
    }
    view_w = (int)wv;
    view_h = (int)hv;

    surf_w = width;
    surf_h = height;

    memset(&video_format, 0, sizeof video_format);
    video_format.BitsPerPixel = 16;
    video_format.BytesPerPixel = 2;
    video_format.Rmask = 0xF800;
    video_format.Gmask = 0x07E0;
    video_format.Bmask = 0x001F;
    video_format.Rshift = 11;
    video_format.Gshift = 5;
    video_format.Bshift = 0;
    video_format.Rloss = 3;
    video_format.Gloss = 2;
    video_format.Bloss = 3;
    video_format.Aloss = 8;

    memset(&video_surface, 0, sizeof video_surface);
    video_surface.flags = flags & ~SDL_HWPALETTE;
    video_surface.format = &video_format;
    video_surface.w = width;
    video_surface.h = height;
    video_surface.pitch = (Uint16)(width * 2);
    video_surface.pixels = calloc((size_t)width * height, 2);
    video_surface.refcount = 1;
    last_pixels = (Uint16 *)malloc((size_t)width * height * 2);
    if (!video_surface.pixels || !last_pixels) {
        set_err("SDL_SetVideoMode: out of memory");
        return NULL;
    }
    memset(last_pixels, 0xFF, (size_t)width * height * 2);
    memset(keystate, 0, sizeof keystate);
    evq_head = evq_tail = 0;
    return &video_surface;
}

int SDL_SetColors(SDL_Surface *screen, SDL_Color *colors, int firstcolor, int ncolors) {
    (void)screen;
    (void)colors;
    (void)firstcolor;
    (void)ncolors;
    return 1; /* 16bpp surface: palette is unused */
}

void SDL_ShowCursor(int toggle) {
    (void)toggle;
}

void SDL_WM_SetCaption(const char *title, const char *icon) {
    (void)title;
    (void)icon;
}

int SDL_LockSurface(SDL_Surface *surface) {
    (void)surface;
    return 0;
}

void SDL_UnlockSurface(SDL_Surface *surface) {
    (void)surface;
}

void SDL_FreeSurface(SDL_Surface *surface) {
    if (surface && surface->pixels && surface != &video_surface) {
        free(surface->pixels);
        surface->pixels = NULL;
    }
}

Uint32 SDL_MapRGB(const SDL_PixelFormat *fmt, Uint8 r, Uint8 g, Uint8 b) {
    return ((Uint32)(r >> fmt->Rloss) << fmt->Rshift) |
           ((Uint32)(g >> fmt->Gloss) << fmt->Gshift) |
           ((Uint32)(b >> fmt->Bloss) << fmt->Bshift);
}

int SDL_FillRect(SDL_Surface *dst, SDL_Rect *dstrect, Uint32 color) {
    int x0 = 0, y0 = 0, x1, y1, y, x;
    Uint16 *px;

    if (!dst || !dst->pixels) return -1;
    if (dstrect) {
        x0 = dstrect->x;
        y0 = dstrect->y;
        x1 = dstrect->x + dstrect->w;
        y1 = dstrect->y + dstrect->h;
    } else {
        x1 = dst->w;
        y1 = dst->h;
    }
    if (x0 < 0) x0 = 0;
    if (y0 < 0) y0 = 0;
    if (x1 > dst->w) x1 = dst->w;
    if (y1 > dst->h) y1 = dst->h;
    px = (Uint16 *)dst->pixels;
    for (y = y0; y < y1; y++) {
        Uint16 *row = px + (size_t)y * dst->w;
        for (x = x0; x < x1; x++) row[x] = (Uint16)color;
    }
    return 0;
}

int SDL_BlitSurface(SDL_Surface *src, SDL_Rect *srcrect, SDL_Surface *dst, SDL_Rect *dstrect) {
    int sx = 0, sy = 0, sw, sh, dx = 0, dy = 0;
    int x, y;

    if (!src || !dst || !src->pixels || !dst->pixels) return -1;
    if (srcrect) {
        sx = srcrect->x;
        sy = srcrect->y;
        sw = srcrect->w;
        sh = srcrect->h;
    } else {
        sw = src->w;
        sh = src->h;
    }
    if (dstrect) {
        dx = dstrect->x;
        dy = dstrect->y;
    }
    for (y = 0; y < sh; y++) {
        int ty = dy + y;
        if (ty < 0 || ty >= dst->h) continue;
        for (x = 0; x < sw; x++) {
            int tx = dx + x;
            if (tx < 0 || tx >= dst->w) continue;
            if (sx + x < 0 || sx + x >= src->w || sy + y < 0 || sy + y >= src->h) continue;
            ((Uint16 *)dst->pixels)[(size_t)ty * dst->w + tx] =
                ((Uint16 *)src->pixels)[(size_t)(sy + y) * src->w + sx + x];
        }
    }
    return 0;
}

static void put_u16(unsigned char *p, unsigned v) {
    p[0] = (unsigned char)(v & 0xFF);
    p[1] = (unsigned char)((v >> 8) & 0xFF);
}

static void put_u32(unsigned char *p, uint32_t v) {
    p[0] = (unsigned char)(v & 0xFF);
    p[1] = (unsigned char)((v >> 8) & 0xFF);
    p[2] = (unsigned char)((v >> 16) & 0xFF);
    p[3] = (unsigned char)((v >> 24) & 0xFF);
}

static int pixels_same(const Uint16 *a, const Uint16 *b, int n) {
    const Uint32 *wa = (const Uint32 *)a;
    const Uint32 *wb = (const Uint32 *)b;
    int i, w = n >> 1;
    for (i = 0; i < w; i++)
        if (wa[i] != wb[i]) return 0;
    if (n & 1) return a[n - 1] == b[n - 1];
    return 1;
}

static void pixels_copy(Uint16 *dst, const Uint16 *src, int n) {
    Uint32 *wd = (Uint32 *)dst;
    const Uint32 *ws = (const Uint32 *)src;
    int i, w = n >> 1;
    for (i = 0; i < w; i++) wd[i] = ws[i];
    if (n & 1) dst[n - 1] = src[n - 1];
}

int SDL_Flip(SDL_Surface *screen) {
    unsigned char frame[4 + 12 + 52 + 8];
    unsigned char *p;
    Uint16 *px;
    int n;
    sc_gfx_create_texture_args_t ta;
    sc_gfx_frame_args_t fa;

    if (!screen || !screen->pixels || !last_pixels) return -1;
    n = screen->w * screen->h;
    px = (Uint16 *)screen->pixels;
    if (pixels_same(last_pixels, px, n)) {
        return 0; /* nothing changed: no upload, no frame */
    }
    pixels_copy(last_pixels, px, n);

    /* The surface is RGB565 already: upload it as-is (fmt = 2). The host
     * decodes it to RGBA8 in native code — no per-pixel guest loop here. */
    ta.handle = 1;
    ta.w = (uint32_t)screen->w;
    ta.h = (uint32_t)screen->h;
    ta.ptr = (uint32_t)(uintptr_t)px;
    ta.len = (uint32_t)((size_t)n * 2);
    ta.fmt = 2;
    if (sc_sys(SC_KIND_GFX_CREATE_TEXTURE, (int)(uintptr_t)&ta, (int)sizeof ta) < 0) {
        set_err("SDL_Flip: texture upload refused");
        return -1;
    }

    /* frame = CLEAR(black) + SPRITE(tex 1 -> whole viewport) + PRESENT */
    p = frame;
    put_u32(p, 3);
    p += 4;
    /* CLEAR [op 1][flags 0][len 4][r g b a] */
    put_u16(p, 1);
    put_u16(p + 2, 0);
    put_u32(p + 4, 4);
    p[8] = 0;
    p[9] = 0;
    p[10] = 0;
    p[11] = 255;
    p += 12;
    /* SPRITE [op 3][flags 0][len 44] {tex, src x/y/w/h, dst x/y/w/h, tint, flags} */
    put_u16(p, 3);
    put_u16(p + 2, 0);
    put_u32(p + 4, 44);
    put_u32(p + 8, 1);            /* tex */
    put_u32(p + 12, 0);           /* src x */
    put_u32(p + 16, 0);           /* src y */
    put_u32(p + 20, 0);           /* src w = 0 -> whole texture */
    put_u32(p + 24, 0);           /* src h = 0 -> whole texture */
    put_u32(p + 28, 0);           /* dst x */
    put_u32(p + 32, 0);           /* dst y */
    put_u32(p + 36, (uint32_t)view_w);
    put_u32(p + 40, (uint32_t)view_h);
    put_u32(p + 44, 0);           /* tint */
    put_u32(p + 48, 0);           /* flags */
    p += 52;
    /* PRESENT [op 5][flags 0][len 0] */
    put_u16(p, 5);
    put_u16(p + 2, 0);
    put_u32(p + 4, 0);
    p += 8;

    fa.ptr = (uint32_t)(uintptr_t)frame;
    fa.len = (uint32_t)((size_t)(p - frame));
    if (sc_sys(SC_KIND_GFX_FRAME, (int)(uintptr_t)&fa, (int)sizeof fa) < 0) {
        set_err("SDL_Flip: frame refused");
        return -1;
    }
    return 0;
}

void SDL_UpdateRect(SDL_Surface *screen, Sint32 x, Sint32 y, Uint32 w, Uint32 h) {
    (void)x;
    (void)y;
    (void)w;
    (void)h;
    SDL_Flip(screen);
}

void SDL_UpdateRects(SDL_Surface *screen, int numrects, SDL_Rect *rects) {
    (void)numrects;
    (void)rects;
    SDL_Flip(screen);
}

/* ---- input --------------------------------------------------------------- */

static void push_event(const SDL_Event *e) {
    if (evq_tail - evq_head >= EVQ_CAP) return;
    evq[evq_tail % EVQ_CAP] = *e;
    evq_tail++;
}

static void push_key(SDLKey sym) {
    SDL_Event e;
    memset(&e, 0, sizeof e);
    e.type = SDL_KEYDOWN;
    e.key.type = SDL_KEYDOWN;
    e.key.state = SDL_PRESSED;
    e.key.keysym.sym = sym;
    e.key.keysym.unicode = (Uint16)(sym < 128 ? sym : 0);
    keystate[sym < SDLK_LAST ? sym : 0] = SDL_PRESSED;
    push_event(&e);
}

static void parse_input(const unsigned char *buf, int n) {
    int i = 0;
    while (i < n) {
        unsigned char b = buf[i];
        if (b == 0x1B && i + 2 < n && buf[i + 1] == '[') {
            unsigned char c = buf[i + 2];
            SDLKey k = 0;
            if (c == 'A') k = SDLK_UP;
            else if (c == 'B') k = SDLK_DOWN;
            else if (c == 'C') k = SDLK_RIGHT;
            else if (c == 'D') k = SDLK_LEFT;
            if (k) {
                push_key(k);
                i += 3;
                continue;
            }
        }
        if (b == 0x1B) push_key(SDLK_ESCAPE);
        else if (b == '\r' || b == '\n') push_key(SDLK_RETURN);
        else if (b == '\t') push_key(SDLK_TAB);
        else if (b == 0x7F || b == 0x08) push_key(SDLK_BACKSPACE);
        else if (b >= 32 && b < 127) push_key((SDLKey)b);
        i++;
    }
}

int SDL_PollEvent(SDL_Event *event) {
    if (evq_head < evq_tail) {
        if (event) *event = evq[evq_head % EVQ_CAP];
        evq_head++;
        return 1;
    }
    /* Queue empty: a new frame starts — release keys pressed last frame. */
    memset(keystate, 0, sizeof keystate);
    evq_head = evq_tail = 0;
    if (sc_sys(SC_KIND_POLL_IN, 0, 0) > 0) {
        unsigned char buf[64];
        int n = (int)read(0, buf, sizeof buf);
        if (n > 0) {
            parse_input(buf, n);
        } else if (n == 0) {
            SDL_Event q;
            memset(&q, 0, sizeof q);
            q.type = SDL_QUIT;
            push_event(&q);
        }
    }
    if (evq_head < evq_tail) {
        if (event) *event = evq[evq_head % EVQ_CAP];
        evq_head++;
        return 1;
    }
    if (event) {
        memset(event, 0, sizeof *event);
        event->type = SDL_NOEVENT;
    }
    return 0;
}

int SDL_WaitEvent(SDL_Event *event) {
    for (;;) {
        if (SDL_PollEvent(event)) return 1;
        SDL_Delay(10);
    }
}

int SDL_PushEvent(SDL_Event *event) {
    if (event) push_event(event);
    return 1;
}

Uint8 *SDL_GetKeyState(int *numkeys) {
    if (numkeys) *numkeys = SDLK_LAST;
    return keystate;
}

char *SDL_GetKeyName(SDLKey key) {
    static char name[16];
    snprintf(name, sizeof name, "Key %d", (int)key);
    return name;
}

int SDL_EnableKeyRepeat(int delay, int interval) {
    (void)delay;
    (void)interval;
    return 0;
}

int SDL_EnableUNICODE(int enable) {
    (void)enable;
    return 0;
}

Uint32 SDL_GetTicks(void) {
    int64_t now = 0;
    if (sc_sys(SC_KIND_NOW_US, (int)(uintptr_t)&now, (int)sizeof now) < 0) return 0;
    return (Uint32)(now / 1000);
}

void SDL_Delay(Uint32 ms) {
    usleep((useconds_t)ms * 1000u);
}
