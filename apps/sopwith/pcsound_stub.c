/* Silent PC-speaker stub for SDL Sopwith on StepCore.
 *
 * Replaces the upstream src/sdl/pcsound.c (which needs SDL_OpenAudio): ABI 1.0
 * has no audio profile, so every speaker entry point is a no-op.  Sound calls
 * in the game are gated by `soundflg`, which is off by default; with -p the
 * game calls these stubs, which do nothing (no tones, no busy-wait).
 */
#include "pcsound.h"

void Speaker_Init(void) {}
void Speaker_Shutdown(void) {}
void Speaker_On(void) {}
void Speaker_Off(void) {}
void Speaker_Output(unsigned short count) { (void)count; }
void Speaker_Sound(int freq, int duration) {
    (void)freq;
    (void)duration;
}
