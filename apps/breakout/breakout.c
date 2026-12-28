/* breakout: playable 2D brick-breaker as a step-core (profiles core+gfx2d).
 *
 * Logical field 640x480.  Three RGBA8 textures are uploaded on the first tick
 * after boot (handles 1=ball 12x12, 2=paddle 72x10, 3=brick 64x20).  Every
 * IN_TICK advances the simulation with a fixed 16 ms step and emits exactly
 * one EFF_GFX_FRAME (clear, sprites for alive bricks, paddle, ball, header
 * text, present).
 *
 * Input:
 *   IN_BOOT  -> remember gfx2d profile; if absent LOG "gfx2d unavailable" and
 *               degrade to logging every tick (no gfx effects).
 *   IN_TICK  -> physics + one frame (degraded: LOG "tick N").
 *   IN_KEY   -> LEFT/RIGHT move the paddle by 16 px, ENTER restarts after
 *               GAME OVER, ESC emits EFF_EXIT(0).
 *
 * Scoring: 5x8 brick grid, +10 per brick ("brick broken"); clearing the grid
 * LOGs "WIN" and restocks it.  Missing the ball costs a life (start 3); at 0
 * LOG "GAME OVER" and freeze until ENTER.  Ball direction comes from a
 * deterministic xorshift32 seeded in the state.
 */
#include "stepcore_gfx.h"

#define FIELD_W 640
#define FIELD_H 480
#define BALL_SZ 12
#define PADDLE_W 72
#define PADDLE_H 10
#define PADDLE_Y 450
#define BRICK_W 64
#define BRICK_H 20
#define BRICK_COLS 8
#define BRICK_ROWS 5
#define BRICK_GAP_X 4
#define BRICK_GAP_Y 4
#define BRICK_GRID_X ((FIELD_W - (BRICK_COLS * BRICK_W + (BRICK_COLS - 1) * BRICK_GAP_X)) / 2)
#define BRICK_GRID_Y 48
#define BRICK_COUNT (BRICK_COLS * BRICK_ROWS)
#define BRICK_ALL 0xFFFFFFFFFFull

#define BK_MAGIC 0x424B4F31u /* "BKO1" */

#define TEX_BALL   1u
#define TEX_PADDLE 2u
#define TEX_BRICK  3u

static uint8_t in_buf[SC_GFX_IN_CAP];
static uint8_t state_buf[SC_GFX_STATE_CAP];
static uint8_t effects_buf[SC_GFX_EFF_CAP];
static sc_step_result_t result;

static uint8_t tex_ball[BALL_SZ * BALL_SZ * 4];
static uint8_t tex_paddle[PADDLE_W * PADDLE_H * 4];
static uint8_t tex_brick[BRICK_W * BRICK_H * 4];
static int tex_ready;

/* Freestanding safety net: the optimizer may turn byte loops into memcpy/memset. */
void *memcpy(void *dst, const void *src, unsigned long n) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    unsigned long i;
    for (i = 0; i < n; i++) d[i] = s[i];
    return dst;
}

void *memset(void *dst, int c, unsigned long n) {
    uint8_t *d = (uint8_t *)dst;
    unsigned long i;
    for (i = 0; i < n; i++) d[i] = (uint8_t)c;
    return dst;
}

typedef struct __attribute__((packed)) {
    uint32_t magic;
    uint32_t tick;
    uint32_t next_req;
    uint32_t gfx_ok;
    uint32_t uploaded;
    int32_t paddle_x;
    int32_t ball_x;
    int32_t ball_y;
    int32_t vx;
    int32_t vy;
    uint32_t score;
    uint32_t lives;
    uint32_t acc_ms;
    uint64_t brick_mask;
    uint32_t game_over;
    uint32_t rng;
} bk_state_t;

int sc_in_buf(void) { return (int)(uintptr_t)in_buf; }
int sc_state_buf(void) { return (int)(uintptr_t)state_buf; }

static uint32_t bk_put_str(char *dst, const char *s) {
    uint32_t n = 0;
    while (s[n]) { dst[n] = s[n]; n++; }
    return n;
}

static uint32_t bk_rand(uint32_t *state) {
    uint32_t x = *state;
    if (x == 0) x = 0x9E3779B9u;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    return x;
}

static void bk_build_textures(void) {
    int x, y;
    if (tex_ready) return;

    /* Ball: 12x12 bright yellow-ish disc, transparent corners. */
    for (y = 0; y < BALL_SZ; y++) {
        for (x = 0; x < BALL_SZ; x++) {
            int dx = 2 * x + 1 - BALL_SZ;
            int dy = 2 * y + 1 - BALL_SZ;
            int d2 = dx * dx + dy * dy;
            uint8_t *p = tex_ball + (y * BALL_SZ + x) * 4;
            if (d2 <= 100) {
                int r = 255 - d2 / 5;
                int g = 232 - d2 / 2;
                int b = 72 - d2 / 2;
                p[0] = (uint8_t)r;
                p[1] = (uint8_t)g;
                p[2] = (uint8_t)(b < 0 ? 0 : b);
                p[3] = 255;
            } else {
                p[0] = 0; p[1] = 0; p[2] = 0; p[3] = 0;
            }
        }
    }

    /* Paddle: 72x10 teal slab with highlight and shadow rows. */
    for (y = 0; y < PADDLE_H; y++) {
        for (x = 0; x < PADDLE_W; x++) {
            uint8_t *p = tex_paddle + (y * PADDLE_W + x) * 4;
            if (y == 0) {
                p[0] = 150; p[1] = 255; p[2] = 245;
            } else if (y < 3) {
                p[0] = 60; p[1] = 230; p[2] = 214;
            } else if (y >= PADDLE_H - 2) {
                p[0] = 0; p[1] = 132; p[2] = 128;
            } else {
                p[0] = 0; p[1] = 196; p[2] = 184;
            }
            p[3] = 255;
        }
    }

    /* Brick: 64x20 orange/red with lighter top/left and darker bottom/right. */
    for (y = 0; y < BRICK_H; y++) {
        for (x = 0; x < BRICK_W; x++) {
            uint8_t *p = tex_brick + (y * BRICK_W + x) * 4;
            if (y == 0 || y == 1) {
                p[0] = 255; p[1] = 168; p[2] = 78;
            } else if (x == 0) {
                p[0] = 250; p[1] = 148; p[2] = 60;
            } else if (y >= BRICK_H - 2) {
                p[0] = 164; p[1] = 56; p[2] = 14;
            } else if (x >= BRICK_W - 2) {
                p[0] = 188; p[1] = 68; p[2] = 18;
            } else {
                p[0] = 232; p[1] = 106; p[2] = 30;
            }
            p[3] = 255;
        }
    }

    tex_ready = 1;
}

static void bk_serve(bk_state_t *s) {
    int bx = s->paddle_x + (PADDLE_W - BALL_SZ) / 2;
    if (bx < 0) bx = 0;
    if (bx > FIELD_W - BALL_SZ) bx = FIELD_W - BALL_SZ;
    s->ball_x = bx;
    s->ball_y = PADDLE_Y - BALL_SZ;
    {
        uint32_t rng = s->rng;
        s->vx = (bk_rand(&rng) & 1u) ? 3 : -3;
        s->rng = rng;
    }
    s->vy = -3;
}

static void bk_new_game(bk_state_t *s) {
    s->score = 0;
    s->lives = 3;
    s->brick_mask = BRICK_ALL;
    s->game_over = 0;
    s->acc_ms = 0;
    s->paddle_x = (FIELD_W - PADDLE_W) / 2;
    bk_serve(s);
}

static void bk_defaults(bk_state_t *s) {
    s->magic = BK_MAGIC;
    s->tick = 0;
    s->next_req = 1;
    s->gfx_ok = 0;
    s->uploaded = 0;
    s->rng = 0x13579BDFu;
    bk_new_game(s);
}

static void bk_sim(bk_state_t *s, sc_effects_t *w) {
    int i;

    s->ball_x += s->vx;
    s->ball_y += s->vy;

    /* Walls: left, right, top. */
    if (s->ball_x < 0) {
        s->ball_x = 0;
        if (s->vx < 0) s->vx = -s->vx;
    }
    if (s->ball_x > FIELD_W - BALL_SZ) {
        s->ball_x = FIELD_W - BALL_SZ;
        if (s->vx > 0) s->vx = -s->vx;
    }
    if (s->ball_y < 0) {
        s->ball_y = 0;
        if (s->vy < 0) s->vy = -s->vy;
    }
    if (s->vx == 0) s->vx = 1;
    if (s->vy == 0) s->vy = 3;

    /* Paddle bounce: reflect and steer by where the ball hit. */
    if (s->vy > 0 &&
        s->ball_x + BALL_SZ > s->paddle_x &&
        s->ball_x < s->paddle_x + PADDLE_W &&
        s->ball_y + BALL_SZ >= PADDLE_Y &&
        s->ball_y < PADDLE_Y + PADDLE_H) {
        int hit = (s->ball_x + BALL_SZ / 2) - (s->paddle_x + PADDLE_W / 2);
        s->ball_y = PADDLE_Y - BALL_SZ;
        s->vy = -3;
        s->vx = hit / 9;
        if (s->vx > 4) s->vx = 4;
        if (s->vx < -4) s->vx = -4;
        if (s->vx == 0) s->vx = (hit < 0) ? -1 : 1;
    }

    /* Bricks: 5 rows x 8 cols; one brick per step. */
    for (i = 0; i < BRICK_COUNT; i++) {
        int col, row, rx, ry;
        if (!(s->brick_mask & (1ull << i))) continue;
        col = i % BRICK_COLS;
        row = i / BRICK_COLS;
        rx = BRICK_GRID_X + col * (BRICK_W + BRICK_GAP_X);
        ry = BRICK_GRID_Y + row * (BRICK_H + BRICK_GAP_Y);
        if (s->ball_x + BALL_SZ > rx && s->ball_x < rx + BRICK_W &&
            s->ball_y + BALL_SZ > ry && s->ball_y < ry + BRICK_H) {
            s->brick_mask &= ~(1ull << i);
            s->score += 10;
            gfx_log_str(w, 1, "brick broken");
            if (s->vy > 0) s->ball_y = ry - BALL_SZ;
            else s->ball_y = ry + BRICK_H;
            s->vy = -s->vy;
            break;
        }
    }

    if (s->brick_mask == 0) {
        gfx_log_str(w, 1, "WIN");
        s->brick_mask = BRICK_ALL;
        bk_serve(s);
        return;
    }

    /* Missed the paddle: lose a life. */
    if (s->ball_y > FIELD_H) {
        if (s->lives > 0) s->lives--;
        if (s->lives == 0) {
            gfx_log_str(w, 1, "GAME OVER");
            s->game_over = 1;
        }
        bk_serve(s);
    }
}

static void bk_draw(const bk_state_t *s, sc_effects_t *w) {
    gfx_frame_t f;
    char line[64];
    uint32_t n = 0;
    int i;

    gfx_frame_begin(&f, w);
    gfx_clear(&f, gfx_rgba(10, 12, 22, 255));

    for (i = 0; i < BRICK_COUNT; i++) {
        int col, row, rx, ry;
        if (!(s->brick_mask & (1ull << i))) continue;
        col = i % BRICK_COLS;
        row = i / BRICK_COLS;
        rx = BRICK_GRID_X + col * (BRICK_W + BRICK_GAP_X);
        ry = BRICK_GRID_Y + row * (BRICK_H + BRICK_GAP_Y);
        gfx_sprite(&f, TEX_BRICK, 0, 0, 0, 0, rx, ry, BRICK_W, BRICK_H,
                   0xffffffffu, 0);
    }

    gfx_sprite(&f, TEX_PADDLE, 0, 0, 0, 0, s->paddle_x, PADDLE_Y,
               PADDLE_W, PADDLE_H, 0xffffffffu, 0);
    gfx_sprite(&f, TEX_BALL, 0, 0, 0, 0, s->ball_x, s->ball_y,
               BALL_SZ, BALL_SZ, 0xffffffffu, 0);

    n += bk_put_str(line + n, "BREAKOUT score=");
    n += sc_format_u32(line + n, s->score);
    n += bk_put_str(line + n, " lives=");
    n += sc_format_u32(line + n, s->lives);
    gfx_text(&f, 12, 8, gfx_rgba(235, 240, 255, 255), 1, line, n);

    if (s->game_over) {
        gfx_text_str(&f, 136, 220, gfx_rgba(255, 90, 90, 255), 2,
                     "GAME OVER - PRESS ENTER");
    }

    gfx_present(&f);
    gfx_frame_end(&f);
}

static void bk_on_tick(bk_state_t *s, sc_effects_t *w, const sc_input_t *in) {
    uint32_t dt = gfx_in_tick_dt(in);
    s->tick++;

    if (!s->gfx_ok) {
        char line[24];
        uint32_t n = bk_put_str(line, "tick ");
        n += sc_format_u32(line + n, s->tick);
        sc_eff_log(w, 1, line, n);
        return;
    }

    if (!s->uploaded) {
        uint32_t r1, r2, r3;
        bk_build_textures();
        r1 = sc_effects_next_req(w);
        r2 = sc_effects_next_req(w);
        r3 = sc_effects_next_req(w);
        gfx_eff_create_texture(w, TEX_BALL, r1, BALL_SZ, BALL_SZ, tex_ball);
        gfx_eff_create_texture(w, TEX_PADDLE, r2, PADDLE_W, PADDLE_H, tex_paddle);
        gfx_eff_create_texture(w, TEX_BRICK, r3, BRICK_W, BRICK_H, tex_brick);
        s->uploaded = 1;
    }

    if (!s->game_over) {
        int guard = 0;
        if (dt > 64) dt = 64;
        s->acc_ms += dt;
        while (s->acc_ms >= 16 && guard < 4) {
            s->acc_ms -= 16;
            bk_sim(s, w);
            guard++;
            if (s->game_over) break;
        }
        if (s->acc_ms > 64) s->acc_ms = 64;
    }

    bk_draw(s, w);
}

static void bk_on_key(bk_state_t *s, sc_effects_t *w, uint32_t code) {
    if (code == SC_KEY_ESC) {
        sc_eff_exit(w, 0);
        return;
    }
    if (!s->gfx_ok) return;

    if (code == SC_KEY_LEFT) {
        s->paddle_x -= 16;
        if (s->paddle_x < 0) s->paddle_x = 0;
    } else if (code == SC_KEY_RIGHT) {
        s->paddle_x += 16;
        if (s->paddle_x > FIELD_W - PADDLE_W) s->paddle_x = FIELD_W - PADDLE_W;
    } else if (code == SC_KEY_ENTER) {
        if (s->game_over) bk_new_game(s);
    }
}

int step(int in_len, int state_len) {
    bk_state_t s;
    sc_effects_t ew;
    sc_input_t in;

    gfx_state_load(state_buf, (uint32_t)state_len, &s, sizeof(s));
    if (s.magic != BK_MAGIC) bk_defaults(&s);

    gfx_effects_begin(&ew, effects_buf, SC_GFX_EFF_CAP);
    ew.next_req = s.next_req ? s.next_req : 1u;

    in = gfx_input_parse(in_buf, (uint32_t)in_len);
    if (in.valid) {
        switch (in.kind) {
        case SC_IN_BOOT:
            s.gfx_ok = gfx_has_gfx2d(gfx_in_boot_profiles(&in)) ? 1u : 0u;
            s.uploaded = 0;
            if (!s.gfx_ok) gfx_log_str(&ew, 1, "gfx2d unavailable");
            else gfx_log_str(&ew, 1, "breakout: boot");
            break;
        case SC_IN_TICK:
            bk_on_tick(&s, &ew, &in);
            break;
        case SC_IN_KEY: {
            uint32_t code = gfx_in_key_code(&in);
            if (code) bk_on_key(&s, &ew, code);
            break;
        }
        default:
            break;
        }
    }

    s.next_req = ew.next_req;
    gfx_state_save(state_buf, &s, sizeof(s));
    return gfx_result(&result, (uint32_t)sizeof(s), effects_buf,
                      gfx_effects_finish(&ew));
}
