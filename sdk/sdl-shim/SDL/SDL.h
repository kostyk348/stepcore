/* StepCore SDL 1.2 shim: a console-sized subset of SDL 1.2 over the gfx2d
 * command buffer.  Real SDL 1.2 C programs compile against this header and
 * link sdl.c; SDL_SetVideoMode creates a 16-bit (RGB565) software surface in
 * guest memory, SDL_Flip converts it to RGBA8 and presents it through
 * SC_GFX_CREATE_TEXTURE + SC_GFX_FRAME (docs/ABI.md section 7, kinds 10..13).
 *
 * Supported: video 16bpp (RGB565) or 8bpp paletted surfaces (palette applied
 * at Flip), CreateRGBSurface/RGB surface 8bpp, SetColors, Flip/UpdateRect,
 * FillRect, MapRGB, BlitSurface, Lock/Unlock, keyboard events (KEYDOWN and
 * KEYUP) + SDL_GetKeyState, SDL_GetTicks, SDL_Delay.
 * Not supported: audio, joystick, CD, threads, GL, mouse, 32bpp. */
#ifndef _SC_SDL_H
#define _SC_SDL_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef uint8_t  Uint8;
typedef int8_t   Sint8;
typedef uint16_t Uint16;
typedef int16_t  Sint16;
typedef uint32_t Uint32;
typedef int32_t  Sint32;

#define SDL_VERSION_ATLEAST(x, y, z) 0

/* --- init flags ---------------------------------------------------------- */
#define SDL_INIT_TIMER    0x00000001
#define SDL_INIT_AUDIO    0x00000010
#define SDL_INIT_VIDEO    0x00000020
#define SDL_INIT_CDROM    0x00000100
#define SDL_INIT_JOYSTICK 0x00000200
#define SDL_INIT_NOPARACHUTE 0x00100000
#define SDL_INIT_EVENTTHREAD 0x01000000
#define SDL_INIT_EVERYTHING 0x0000FFFF

/* --- video flags --------------------------------------------------------- */
#define SDL_SWSURFACE  0x00000000
#define SDL_HWSURFACE  0x00000001
#define SDL_ASYNCBLIT  0x00000004
#define SDL_ANYFORMAT  0x10000000
#define SDL_HWPALETTE  0x20000000
#define SDL_DOUBLEBUF  0x40000000
#define SDL_FULLSCREEN 0x80000000
#define SDL_RESIZABLE  0x00000010
#define SDL_NOFRAME    0x00000020
#define SDL_RLEACCEL   0x00004000

#define SDL_MUSTLOCK(surface) (((surface)->flags & SDL_RLEACCEL) != 0)

/* --- events -------------------------------------------------------------- */
#define SDL_NOEVENT      0
#define SDL_ACTIVEEVENT  1
#define SDL_KEYDOWN      2
#define SDL_KEYUP        3
#define SDL_MOUSEMOTION  4
#define SDL_MOUSEBUTTONDOWN 5
#define SDL_MOUSEBUTTONUP 6
#define SDL_JOYAXISMOTION 7
#define SDL_QUIT         12
#define SDL_SYSWMEVENT   13
#define SDL_VIDEORESIZE  16

#define SDL_PRESSED  1
#define SDL_RELEASED  0

#define SDL_DISABLE 0
#define SDL_ENABLE  1

typedef enum {
    SDLK_UNKNOWN = 0,
    SDLK_BACKSPACE = 8,
    SDLK_TAB = 9,
    SDLK_CLEAR = 12,
    SDLK_RETURN = 13,
    SDLK_PAUSE = 19,
    SDLK_ESCAPE = 27,
    SDLK_SPACE = 32,
    SDLK_EXCLAIM = 33,
    SDLK_QUOTEDBL = 34,
    SDLK_HASH = 35,
    SDLK_DOLLAR = 36,
    SDLK_AMPERSAND = 38,
    SDLK_QUOTE = 39,
    SDLK_LEFTPAREN = 40,
    SDLK_RIGHTPAREN = 41,
    SDLK_ASTERISK = 42,
    SDLK_PLUS = 43,
    SDLK_COMMA = 44,
    SDLK_MINUS = 45,
    SDLK_PERIOD = 46,
    SDLK_SLASH = 47,
    SDLK_0 = 48, SDLK_1, SDLK_2, SDLK_3, SDLK_4, SDLK_5, SDLK_6, SDLK_7, SDLK_8, SDLK_9,
    SDLK_COLON = 58,
    SDLK_SEMICOLON = 59,
    SDLK_LESS = 60,
    SDLK_EQUALS = 61,
    SDLK_GREATER = 62,
    SDLK_QUESTION = 63,
    SDLK_AT = 64,
    SDLK_a = 97, SDLK_b, SDLK_c, SDLK_d, SDLK_e, SDLK_f, SDLK_g, SDLK_h, SDLK_i,
    SDLK_j, SDLK_k, SDLK_l, SDLK_m, SDLK_n, SDLK_o, SDLK_p, SDLK_q, SDLK_r,
    SDLK_s, SDLK_t, SDLK_u, SDLK_v, SDLK_w, SDLK_x, SDLK_y, SDLK_z,
    SDLK_DELETE = 127,
    SDLK_KP0 = 256, SDLK_KP1, SDLK_KP2, SDLK_KP3, SDLK_KP4, SDLK_KP5, SDLK_KP6,
    SDLK_KP7, SDLK_KP8, SDLK_KP9,
    SDLK_KP_PERIOD = 266, SDLK_KP_DIVIDE, SDLK_KP_MULTIPLY, SDLK_KP_MINUS,
    SDLK_KP_PLUS, SDLK_KP_ENTER, SDLK_KP_EQUALS,
    SDLK_UP = 273, SDLK_DOWN = 274, SDLK_RIGHT = 275, SDLK_LEFT = 276,
    SDLK_INSERT = 277, SDLK_HOME = 278, SDLK_END = 279, SDLK_PAGEUP = 280,
    SDLK_PAGEDOWN = 281,
    SDLK_F1 = 282, SDLK_F2, SDLK_F3, SDLK_F4, SDLK_F5, SDLK_F6, SDLK_F7, SDLK_F8,
    SDLK_F9, SDLK_F10, SDLK_F11, SDLK_F12, SDLK_F13, SDLK_F14, SDLK_F15,
    SDLK_NUMLOCK = 300, SDLK_CAPSLOCK, SDLK_SCROLLOCK,
    SDLK_RSHIFT = 303, SDLK_LSHIFT = 304, SDLK_RCTRL = 305, SDLK_LCTRL = 306,
    SDLK_RALT = 307, SDLK_LALT = 308, SDLK_RMETA = 309, SDLK_LMETA = 310,
    SDLK_LSUPER = 311, SDLK_RSUPER = 312, SDLK_MODE = 313, SDLK_COMPOSE = 314,
    SDLK_HELP = 315, SDLK_PRINT = 316, SDLK_SYSREQ = 317, SDLK_BREAK = 318,
    SDLK_MENU = 319, SDLK_POWER = 320, SDLK_EURO = 321, SDLK_UNDO = 322,
    SDLK_LAST = 512
} SDLKey;

typedef struct SDL_keysym {
    Uint8 scancode;
    SDLKey sym;
    int mod;
    Uint16 unicode;
} SDL_keysym;

typedef struct SDL_KeyboardEvent {
    Uint8 type;
    Uint8 which;
    Uint8 state;
    SDL_keysym keysym;
} SDL_KeyboardEvent;

typedef struct SDL_QuitEvent {
    Uint8 type;
} SDL_QuitEvent;

typedef union SDL_Event {
    Uint8 type;
    SDL_KeyboardEvent key;
    SDL_QuitEvent quit;
    Uint8 padding[32];
} SDL_Event;

/* --- video --------------------------------------------------------------- */
typedef struct SDL_Rect {
    Sint16 x, y;
    Uint16 w, h;
} SDL_Rect;

typedef struct SDL_Color {
    Uint8 r, g, b, unused;
} SDL_Color;

typedef struct SDL_Palette {
    int ncolors;
    SDL_Color *colors;
} SDL_Palette;

typedef struct SDL_PixelFormat {
    SDL_Palette *palette;
    Uint8 BitsPerPixel;
    Uint8 BytesPerPixel;
    Uint8 Rloss, Gloss, Bloss, Aloss;
    Uint8 Rshift, Gshift, Bshift, Ashift;
    Uint32 Rmask, Gmask, Bmask, Amask;
    Uint32 colorkey;
    Uint8 alpha;
} SDL_PixelFormat;

typedef struct SDL_Surface {
    Uint32 flags;
    SDL_PixelFormat *format;
    int w, h;
    Uint16 pitch;
    void *pixels;
    int clipped;
    SDL_Rect clip_rect;
    int refcount;
} SDL_Surface;

/* --- API ----------------------------------------------------------------- */
int SDL_Init(Uint32 flags);
int SDL_InitSubSystem(Uint32 flags);
void SDL_QuitSubSystem(Uint32 flags);
void SDL_Quit(void);
Uint32 SDL_WasInit(Uint32 flags);
const char *SDL_GetError(void);

SDL_Surface *SDL_SetVideoMode(int width, int height, int bpp, Uint32 flags);
int SDL_Flip(SDL_Surface *screen);
SDL_Surface *SDL_CreateRGBSurface(Uint32 flags, int width, int height, int depth,
                                  Uint32 Rmask, Uint32 Gmask, Uint32 Bmask, Uint32 Amask);
void SDL_WM_SetIcon(SDL_Surface *icon, Uint8 *mask);
void SDL_UpdateRect(SDL_Surface *screen, Sint32 x, Sint32 y, Uint32 w, Uint32 h);
void SDL_UpdateRects(SDL_Surface *screen, int numrects, SDL_Rect *rects);
int SDL_SetColors(SDL_Surface *screen, SDL_Color *colors, int firstcolor, int ncolors);
void SDL_ShowCursor(int toggle);
void SDL_WM_SetCaption(const char *title, const char *icon);
int SDL_LockSurface(SDL_Surface *surface);
void SDL_UnlockSurface(SDL_Surface *surface);
void SDL_FreeSurface(SDL_Surface *surface);
Uint32 SDL_MapRGB(const SDL_PixelFormat *fmt, Uint8 r, Uint8 g, Uint8 b);
int SDL_FillRect(SDL_Surface *dst, SDL_Rect *dstrect, Uint32 color);
int SDL_BlitSurface(SDL_Surface *src, SDL_Rect *srcrect, SDL_Surface *dst, SDL_Rect *dstrect);

int SDL_PollEvent(SDL_Event *event);
int SDL_WaitEvent(SDL_Event *event);
int SDL_PushEvent(SDL_Event *event);
Uint8 *SDL_GetKeyState(int *numkeys);
char *SDL_GetKeyName(SDLKey key);
int SDL_EnableKeyRepeat(int delay, int interval);
int SDL_EnableUNICODE(int enable);

Uint32 SDL_GetTicks(void);
void SDL_Delay(Uint32 ms);

#ifdef __cplusplus
}
#endif

#endif /* _SC_SDL_H */
