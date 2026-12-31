/* StepCore SDL 1.2 shim (see SDL/SDL.h).
 *
 * Video:
 *   - 16bpp (RGB565) screen or offscreen surfaces (spout);
 *   - 8bpp paletted surfaces (SDL_CreateRGBSurface(..., 8, 0,0,0,0) +
 *     SDL_SetColors), palette applied on Flip/UpdateRect (sopwith).
 *   SDL_Flip / SDL_UpdateRect upload texture handle 1 (SC_GFX_CREATE_TEXTURE,
 *   fmt 2 = RGB565 as-is for 16bpp, fmt 1 = RGBA8 converted here for 8bpp) and
 *   present a full-viewport sprite (SC_GFX_FRAME: CLEAR + SPRITE + PRESENT).
 *   If the converted pixels did not change since the last Flip nothing is
 *   uploaded.  Blits copy 8->8 indices (palettes must match) or 16->16 words.
 *
 * Keyboard: SDL_PollEvent drains stdin when it is readable (SC_POLL_IN) and
 * turns bytes into SDL_KEYDOWN events; arrows arrive as ESC [ A/B/C/D.
 * Bytes 0x80..0x85 map to LCTRL, RCTRL, LSHIFT, RSHIFT, LALT, RALT.  A key
 * pressed from the script/host produces its SDL_KEYUP event after the next
 * presented frame (so the press is visible to the game ticks that run before
 * that frame).  Keystate reads as SDL_PRESSED for the event's cycle.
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
#define EVQ_CAP 32
#define MAX_PENDING_UP 16

static SDL_Surface video_surface;
static SDL_PixelFormat video_format;
static SDL_Palette video_palette;
static SDL_Color video_palette_colors[256];

/* previous frame for the dirty check + staging buffer for 8bpp -> RGBA8 */
static Uint8 *last_buf = NULL;
static size_t last_buf_len = 0;
static Uint8 *stage = NULL;
static size_t stage_len = 0;
static int have_frame = 0;

static int view_w = 0, view_h = 0;
static char errbuf[128];
static Uint8 keystate[SDLK_LAST];

static SDL_Event evq[EVQ_CAP];
static int evq_head = 0, evq_tail = 0;

/* frame counter: a key-up becomes deliverable after the next Flip/Update */
static uint32_t present_seq = 0;
static struct {
    SDLKey sym;
    uint32_t arm;
} pending_up[MAX_PENDING_UP];
static int pending_up_n = 0;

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
    return flags & (SDL_INIT_VIDEO | SDL_INIT_TIMER);
}

static void free_video_buffers(void) {
    if (video_surface.pixels) {
        free(video_surface.pixels);
        video_surface.pixels = NULL;
    }
    if (last_buf) {
        free(last_buf);
        last_buf = NULL;
        last_buf_len = 0;
    }
    if (stage) {
        free(stage);
        stage = NULL;
        stage_len = 0;
    }
    have_frame = 0;
}

SDL_Surface *SDL_SetVideoMode(int width, int height, int bpp, Uint32 flags) {
    sc_gfx_size_args_t sa;
    uint32_t wv = 0, hv = 0;

    if (bpp != 8 && bpp != 16) {
        set_err("SDL_SetVideoMode: only 8bpp and 16bpp surfaces are supported (got %d)", bpp);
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

    free_video_buffers();

    memset(&video_format, 0, sizeof video_format);
    memset(&video_palette, 0, sizeof video_palette);
    memset(video_palette_colors, 0, sizeof video_palette_colors);

    if (bpp == 8) {
        video_format.palette = &video_palette;
        video_palette.ncolors = 256;
        video_palette.colors = video_palette_colors;
        video_format.BitsPerPixel = 8;
        video_format.BytesPerPixel = 1;
        video_format.Aloss = 8;
        stage_len = (size_t)width * (size_t)height * 4;
        stage = (Uint8 *)malloc(stage_len);
        if (!stage) {
            set_err("SDL_SetVideoMode: out of memory");
            stage_len = 0;
            return NULL;
        }
        last_buf_len = stage_len;
    } else {
        video_format.palette = NULL;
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
        last_buf_len = (size_t)width * (size_t)height * 2;
    }
    last_buf = (Uint8 *)malloc(last_buf_len);
    if (!last_buf) {
        set_err("SDL_SetVideoMode: out of memory");
        return NULL;
    }

    memset(&video_surface, 0, sizeof video_surface);
    video_surface.flags = flags & ~SDL_HWPALETTE;
    video_surface.format = &video_format;
    video_surface.w = width;
    video_surface.h = height;
    video_surface.pitch = (Uint16)((size_t)width * (size_t)(bpp / 8));
    video_surface.pixels = calloc((size_t)width * (size_t)height, (size_t)(bpp / 8));
    video_surface.refcount = 1;
    if (!video_surface.pixels) {
        set_err("SDL_SetVideoMode: out of memory");
        return NULL;
    }
    have_frame = 0;
    pending_up_n = 0;
    memset(keystate, 0, sizeof keystate);
    evq_head = evq_tail = 0;
    return &video_surface;
}

SDL_Surface *SDL_CreateRGBSurface(Uint32 flags, int width, int height, int depth,
                                  Uint32 Rmask, Uint32 Gmask, Uint32 Bmask, Uint32 Amask) {
    SDL_Surface *s;
    SDL_PixelFormat *f;
    SDL_Palette *p;
    SDL_Color *cols;
    (void)Rmask;
    (void)Gmask;
    (void)Bmask;
    (void)Amask;

    if (depth != 8) {
        set_err("SDL_CreateRGBSurface: only 8bpp paletted surfaces are supported (got %d)", depth);
        return NULL;
    }
    if (width <= 0 || height <= 0 || width > SCR_W_MAX || height > SCR_H_MAX) {
        set_err("SDL_CreateRGBSurface: bad size %dx%d", width, height);
        return NULL;
    }
    s = (SDL_Surface *)calloc(1, sizeof(SDL_Surface));
    f = (SDL_PixelFormat *)calloc(1, sizeof(SDL_PixelFormat));
    p = (SDL_Palette *)calloc(1, sizeof(SDL_Palette));
    cols = (SDL_Color *)calloc(256, sizeof(SDL_Color));
    if (!s || !f || !p || !cols) {
        free(s);
        free(f);
        free(p);
        free(cols);
        set_err("SDL_CreateRGBSurface: out of memory");
        return NULL;
    }
    p->ncolors = 256;
    p->colors = cols;
    f->palette = p;
    f->BitsPerPixel = 8;
    f->BytesPerPixel = 1;
    f->Aloss = 8;
    s->flags = flags;
    s->format = f;
    s->w = width;
    s->h = height;
    s->pitch = (Uint16)width;
    s->pixels = calloc((size_t)width * (size_t)height, 1);
    s->refcount = 1;
    if (!s->pixels) {
        free(cols);
        free(p);
        free(f);
        free(s);
        set_err("SDL_CreateRGBSurface: out of memory");
        return NULL;
    }
    return s;
}

int SDL_SetColors(SDL_Surface *screen, SDL_Color *colors, int firstcolor, int ncolors) {
    SDL_Palette *pal;
    int i, n = 0;
    if (!screen || !screen->format || !screen->format->palette || !colors) return 0;
    pal = screen->format->palette;
    for (i = 0; i < ncolors; i++) {
        int idx = firstcolor + i;
        if (idx < 0 || idx >= pal->ncolors) continue;
        pal->colors[idx] = colors[i];
        n++;
    }
    return n > 0 ? 1 : 0;
}

void SDL_WM_SetCaption(const char *title, const char *icon) {
    (void)title;
    (void)icon;
}

void SDL_WM_SetIcon(SDL_Surface *icon, Uint8 *mask) {
    (void)icon;
    (void)mask;
}

void SDL_ShowCursor(int toggle) {
    (void)toggle;
}

int SDL_LockSurface(SDL_Surface *surface) {
    (void)surface;
    return 0;
}

void SDL_UnlockSurface(SDL_Surface *surface) {
    (void)surface;
}

void SDL_FreeSurface(SDL_Surface *surface) {
    if (!surface) return;
    if (surface == &video_surface) {
        free_video_buffers();
        return;
    }
    if (surface->pixels) free(surface->pixels);
    if (surface->format) {
        if (surface->format->palette) {
            if (surface->format->palette->colors) free(surface->format->palette->colors);
            free(surface->format->palette);
        }
        free(surface->format);
    }
    free(surface);
}

Uint32 SDL_MapRGB(const SDL_PixelFormat *fmt, Uint8 r, Uint8 g, Uint8 b) {
    if (fmt->BitsPerPixel == 8 && fmt->palette) {
        int i;
        for (i = 0; i < fmt->palette->ncolors; i++) {
            SDL_Color *c = &fmt->palette->colors[i];
            if (c->r == r && c->g == g && c->b == b) return (Uint32)i;
        }
        return 0;
    }
    return ((Uint32)(r >> fmt->Rloss) << fmt->Rshift) |
           ((Uint32)(g >> fmt->Gloss) << fmt->Gshift) |
           ((Uint32)(b >> fmt->Bloss) << fmt->Bshift);
}

/* clip a rect to [0,w]x[0,h]; returns 0 when empty */
static int clip_rect(SDL_Surface *s, int *x, int *y, int *w, int *h) {
    if (*x < 0) {
        *w += *x;
        *x = 0;
    }
    if (*y < 0) {
        *h += *y;
        *y = 0;
    }
    if (*x >= s->w) *w = 0;
    if (*y >= s->h) *h = 0;
    if (*x + *w > s->w) *w = s->w - *x;
    if (*y + *h > s->h) *h = s->h - *y;
    return *w > 0 && *h > 0;
}

int SDL_FillRect(SDL_Surface *dst, SDL_Rect *dstrect, Uint32 color) {
    int x0 = 0, y0 = 0, w, h, y, x;

    if (!dst || !dst->pixels) return -1;
    if (dstrect) {
        x0 = dstrect->x;
        y0 = dstrect->y;
        w = dstrect->w;
        h = dstrect->h;
    } else {
        w = dst->w;
        h = dst->h;
    }
    if (!clip_rect(dst, &x0, &y0, &w, &h)) return 0;
    if (dst->format->BytesPerPixel == 1) {
        Uint8 v = (Uint8)(color & 0xFF);
        for (y = y0; y < y0 + h; y++) {
            Uint8 *row = (Uint8 *)dst->pixels + (size_t)y * dst->pitch;
            for (x = x0; x < x0 + w; x++) row[x] = v;
        }
    } else {
        Uint16 v = (Uint16)(color & 0xFFFF);
        for (y = y0; y < y0 + h; y++) {
            Uint16 *row = (Uint16 *)((Uint8 *)dst->pixels + (size_t)y * dst->pitch);
            for (x = x0; x < x0 + w; x++) row[x] = v;
        }
    }
    return 0;
}

int SDL_BlitSurface(SDL_Surface *src, SDL_Rect *srcrect, SDL_Surface *dst, SDL_Rect *dstrect) {
    int sx = 0, sy = 0, sw, sh, dx = 0, dy = 0;
    int x, y, sbpp, dbpp;

    if (!src || !dst || !src->pixels || !dst->pixels) return -1;
    sbpp = src->format ? src->format->BytesPerPixel : 0;
    dbpp = dst->format ? dst->format->BytesPerPixel : 0;
    if (sbpp != dbpp || (sbpp != 1 && sbpp != 2)) {
        set_err("SDL_BlitSurface: unsupported format pair (%d -> %d bytes/px)", sbpp, dbpp);
        return -1;
    }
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
        if (sy + y < 0 || sy + y >= src->h) continue;
        for (x = 0; x < sw; x++) {
            int tx = dx + x;
            if (tx < 0 || tx >= dst->w) continue;
            if (sx + x < 0 || sx + x >= src->w) continue;
            if (sbpp == 1) {
                ((Uint8 *)dst->pixels)[(size_t)ty * dst->pitch + tx] =
                    ((Uint8 *)src->pixels)[(size_t)(sy + y) * src->pitch + (sx + x)];
            } else {
                ((Uint16 *)((Uint8 *)dst->pixels + (size_t)ty * dst->pitch))[tx] =
                    ((Uint16 *)((Uint8 *)src->pixels + (size_t)(sy + y) * src->pitch))[sx + x];
            }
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

/* Upload texture handle 1 (already the final pixel format) and present it. */
static int present_texture(int w, int h, const void *ptr, uint32_t len, uint32_t fmt) {
    unsigned char frame[4 + 12 + 52 + 8];
    unsigned char *p;
    sc_gfx_create_texture_args_t ta;
    sc_gfx_frame_args_t fa;

    ta.handle = 1;
    ta.w = (uint32_t)w;
    ta.h = (uint32_t)h;
    ta.ptr = (uint32_t)(uintptr_t)ptr;
    ta.len = len;
    ta.fmt = fmt;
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

int SDL_Flip(SDL_Surface *screen) {
    int w, h, i, n;
    const SDL_Color *pal;
    Uint8 *px;

    /* every Flip/UpdateRect call is a frame boundary for key-up arming,
     * even when the pixels did not change */
    present_seq++;
    if (!screen || !screen->pixels || !screen->format) return -1;
    w = screen->w;
    h = screen->h;
    n = w * h;
    px = (Uint8 *)screen->pixels;

    if (screen->format->BytesPerPixel == 1) {
        if (!stage || stage_len < (size_t)n * 4) {
            set_err("SDL_Flip: no staging buffer for 8bpp surface");
            return -1;
        }
        pal = screen->format->palette ? screen->format->palette->colors : NULL;
        for (i = 0; i < n; i++) {
            unsigned idx = px[i];
            if (pal) {
                stage[i * 4 + 0] = pal[idx].r;
                stage[i * 4 + 1] = pal[idx].g;
                stage[i * 4 + 2] = pal[idx].b;
            } else {
                stage[i * 4 + 0] = stage[i * 4 + 1] = stage[i * 4 + 2] = 0;
            }
            stage[i * 4 + 3] = 255;
        }
        if (have_frame && memcmp(last_buf, stage, (size_t)n * 4) == 0) return 0;
        memcpy(last_buf, stage, (size_t)n * 4);
        have_frame = 1;
        return present_texture(w, h, stage, (uint32_t)((size_t)n * 4), 1);
    } else {
        size_t bytes = (size_t)n * 2;
        if (have_frame && memcmp(last_buf, px, bytes) == 0) return 0;
        memcpy(last_buf, px, bytes);
        have_frame = 1;
        return present_texture(w, h, px, (uint32_t)bytes, 2);
    }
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

static void push_keyup(SDLKey sym) {
    SDL_Event e;
    memset(&e, 0, sizeof e);
    e.type = SDL_KEYUP;
    e.key.type = SDL_KEYUP;
    e.key.state = SDL_RELEASED;
    e.key.keysym.sym = sym;
    keystate[sym < SDLK_LAST ? sym : 0] = SDL_RELEASED;
    push_event(&e);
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
    /* schedule the release for the next frame boundary */
    if (pending_up_n >= MAX_PENDING_UP) {
        memmove(&pending_up[0], &pending_up[1], sizeof pending_up[0] * (MAX_PENDING_UP - 1));
        pending_up_n = MAX_PENDING_UP - 1;
    }
    pending_up[pending_up_n].sym = sym;
    pending_up[pending_up_n].arm = present_seq + 1;
    pending_up_n++;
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
        /* extended control keys used by scripted runs (`key lctrl` etc.) */
        else if (b == 0x80) push_key(SDLK_LCTRL);
        else if (b == 0x81) push_key(SDLK_RCTRL);
        else if (b == 0x82) push_key(SDLK_LSHIFT);
        else if (b == 0x83) push_key(SDLK_RSHIFT);
        else if (b == 0x84) push_key(SDLK_LALT);
        else if (b == 0x85) push_key(SDLK_RALT);
        i++;
    }
}

int SDL_PollEvent(SDL_Event *event) {
    if (evq_head < evq_tail) {
        if (event) *event = evq[evq_head % EVQ_CAP];
        evq_head++;
        return 1;
    }
    /* Queue empty: a new poll cycle starts. */
    evq_head = evq_tail = 0;

    /* 1. Keys pressed before the latest presented frame are released now. */
    {
        int i = 0, n = pending_up_n;
        while (i < n) {
            if (pending_up[i].arm <= present_seq) {
                push_keyup(pending_up[i].sym);
                pending_up[i] = pending_up[n - 1];
                n--;
            } else {
                i++;
            }
        }
        pending_up_n = n;
        if (evq_head < evq_tail) {
            if (event) *event = evq[evq_head % EVQ_CAP];
            evq_head++;
            return 1;
        }
    }

    /* 2. No releases due: this is a fresh input cycle — sample stdin. */
    memset(keystate, 0, sizeof keystate);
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
