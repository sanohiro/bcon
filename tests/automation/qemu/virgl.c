// Test-only capture for QEMU's SDL virgl scanout. QMP screendump has no
// software surface here. Read the top-down source FBO before SDL swaps.
#define _GNU_SOURCE
#include <SDL2/SDL.h>
#include <GL/gl.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <stdint.h>
#include <time.h>

// A full GL readback on every video frame can stall even the next guest
// page flip. Record the actual counter scanline at swap time instead.
// Keep full screenshots for non-video frames and periodic visual review.
static int record_row(const char *path, unsigned char *pixels, int w, int h) {
    static unsigned int frames;
    char rows[4096];
    if (snprintf(rows, sizeof(rows), "%s.rows", path) >= (int)sizeof(rows)) abort();
    FILE *out = fopen(rows, "r+b");
    if (!out) {
        frames = 0;
        return 0;
    }
    int y;
    if (fscanf(out, "%d", &y) != 1 || y < 0 || y >= h) abort();
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    uint64_t ns = (uint64_t)now.tv_sec * 1000000000 + now.tv_nsec;
    glReadPixels(0, y, w, 1, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
    if (fseek(out, 0, SEEK_END) || fwrite(&ns, sizeof(ns), 1, out) != 1
        || fwrite(pixels, 4, w, out) != (size_t)w || fclose(out)) abort();
    int bright = 0;
    for (int i = 0; i < w; i++) bright += pixels[i*4] > 192;
    return bright > 200 && ++frames % 60 != 0;
}


void SDL_GL_SwapWindow(SDL_Window *window) {
    static void (*swap)(SDL_Window *);
    static unsigned char *pixels;
    if (!swap) swap = dlsym(RTLD_NEXT, "SDL_GL_SwapWindow");

    int w, h;
    SDL_GL_GetDrawableSize(window, &w, &h);
    const char *path = getenv("BCON_FRAME");
    // Ignore auxiliary windows. Compare runs use one fixed display per VM.
    if (path && w == atoi(getenv("BCON_WIDTH")) && h == atoi(getenv("BCON_HEIGHT"))
        && w > 0 && w <= 4096 && h > 0 && h <= 4096) {
        size_t bytes = (size_t)w * h * 3;
        if (!pixels) {
            fprintf(stderr, "Host renderer %s\n", glGetString(GL_RENDERER));
            pixels = malloc((size_t)w * h * 4);
            if (!pixels) abort();
        }
        if (record_row(path, pixels, w, h)) {
            swap(window);
            return;
        }
        GLint alignment;
        glGetIntegerv(GL_PACK_ALIGNMENT, &alignment);
        glPixelStorei(GL_PACK_ALIGNMENT, 1);
        glReadPixels(0, 0, w, h, GL_RGB, GL_UNSIGNED_BYTE, pixels);
        glPixelStorei(GL_PACK_ALIGNMENT, alignment);

        char tmp[4096];
        if (snprintf(tmp, sizeof(tmp), "%s.tmp", path) >= (int)sizeof(tmp)) abort();
        FILE *out = fopen(tmp, "wb");
        if (!out || fprintf(out, "P6\n%d %d\n255\n", w, h) < 0
            || fwrite(pixels, 1, bytes, out) != bytes || fclose(out)
            || rename(tmp, path)) {
            perror("virgl capture");
            abort();
        }
    }
    swap(window);
}
