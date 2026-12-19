// Standalone KMS experiment for the disposable guest created by kms.py.
// This program switches display modes. The runner never launches it on the host.
// All allocations are bounded. Closing the process releases its test objects.
#include <sys/wait.h>
#include <sys/ioctl.h>
#include <linux/dma-buf.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>
#include <drm_fourcc.h>
#define check(expr)                                                                                \
    do {                                                                                           \
        if (!(expr)) {                                                                             \
            fprintf(stderr, "%d: %s: %s\n", __LINE__, #expr, strerror(errno));                     \
            exit(1);                                                                               \
        }                                                                                          \
    } while (0)
#define PL DRM_MODE_OBJECT_PLANE
#define CO DRM_MODE_OBJECT_CONNECTOR
#define CR DRM_MODE_OBJECT_CRTC
static int fd;
static uint32_t crtc, primary, overlay, output, wb, fbprop, inf, outf;
static drmModeModeInfo mode;
static int64_t us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000LL + t.tv_nsec / 1000;
}

static uint32_t prop(uint32_t id, uint32_t type, const char *name, uint64_t *val) {
    drmModeObjectProperties *p = drmModeObjectGetProperties(fd, id, type);
    check(p);
    uint32_t result = 0;
    for (uint32_t i = 0; i < p->count_props; i++) {
        drmModePropertyRes *r = drmModeGetProperty(fd, p->props[i]);
        check(r);
        if (!strcmp(r->name, name)) {
            result = p->props[i];
            if (val)
                *val = p->prop_values[i];
        }
        drmModeFreeProperty(r);
        if (result)
            break;
    }
    drmModeFreeObjectProperties(p);
    return result;
}
struct buf {
    uint32_t handle, stride, fb, format;
    unsigned char *map;
};
static uint32_t add(struct buf b) {
    uint32_t h[4] = {b.handle}, pitches[4] = {b.stride}, offsets[4] = {0}, fb = 0;
    check(drmModeAddFB2(fd, mode.hdisplay, mode.vdisplay, b.format, h, pitches, offsets, &fb, 0) ==
          0);
    return fb;
}

static struct buf make(int dev, uint32_t format, uint32_t color) {
    struct drm_mode_create_dumb b = {.width = mode.hdisplay, .height = mode.vdisplay, .bpp = 32};
    check(!drmIoctl(dev, DRM_IOCTL_MODE_CREATE_DUMB, &b));
    struct drm_mode_map_dumb m = {.handle = b.handle};
    check(!drmIoctl(dev, DRM_IOCTL_MODE_MAP_DUMB, &m));
    unsigned char *p = mmap(NULL, b.size, PROT_READ | PROT_WRITE, MAP_SHARED, dev, m.offset);
    check(p != MAP_FAILED);
    for (int y = 0; y < mode.vdisplay; y++)
        for (int x = 0; x < mode.hdisplay; x++)
            ((uint32_t *)(p + y * b.pitch))[x] = color;
    struct buf res = {b.handle, b.pitch, 0, format, p};
    if (dev == fd)
        res.fb = add(res);
    return res;
}

static void waitfd(int f) {
    struct pollfd p = {.fd = f, .events = POLLIN};
    int n = poll(&p, 1, 2000);
    if (n == 0)
        errno = ETIMEDOUT;
    check(n == 1 && (p.revents & POLLIN));
}

static int received;
static void done(int dev, unsigned seq, unsigned sec, unsigned usec, void *data) {
    (void)dev;
    (void)seq;
    (void)sec;
    (void)usec;
    (void)data;
    received++;
}

static void waitflip(void) {
    drmEventContext ctx = {.version = 2, .page_flip_handler = done};
    received = 0;
    while (!received) {
        waitfd(fd);
        check(!drmHandleEvent(fd, &ctx));
    }
}

static uint32_t damage;
static int clip;
static int commit(uint32_t fb, int fence, int *out, int test) {
    drmModeAtomicReq *req = drmModeAtomicAlloc();
    check(req);
    check(drmModeAtomicAddProperty(req, primary, fbprop, fb) > 0);
    uint32_t blob = 0;
    if (clip) {
        struct drm_mode_rect rect = {8, 8, 18, 28};
        check(!drmModeCreatePropertyBlob(fd, &rect, sizeof(rect), &blob));
        check(drmModeAtomicAddProperty(req, primary, damage, blob) > 0);
    }
    if (out)
        check(drmModeAtomicAddProperty(req, crtc, outf, (uintptr_t)out) > 0);
    if (fence >= 0)
        check(drmModeAtomicAddProperty(req, primary, inf, fence) > 0);
    int rc = drmModeAtomicCommit(fd, req,
                                 test ? DRM_MODE_ATOMIC_TEST_ONLY
                                      : DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT,
                                 NULL);
    if (blob)
        check(!drmModeDestroyPropertyBlob(fd, blob));
    drmModeAtomicFree(req);
    return rc;
}

static void flips(const char *label, struct buf *b) {
    int fresh = !strcmp(label, "fresh"), test = !strcmp(label, "test"),
        fences = !strcmp(label, "fence");
    int prev = -1;
    uint32_t last = 0;
    // Skip two warmup flips. Fence mode reuses a signaled fence from
    // the previous flip to isolate the overhead of explicit sync.
    for (int i = 0; i < 26; i++) {
        int next = -1;
        int64_t start = us();
        uint32_t fb = fresh ? add(b[i % 2]) : b[i % 2].fb;
        if (test)
            check(!commit(fb, -1, NULL, 1));
        if (!strcmp(label, "flip"))
            check(!drmModePageFlip(fd, crtc, fb, DRM_MODE_PAGE_FLIP_EVENT, NULL));
        else
            check(!commit(fb, prev, fences ? &next : NULL, 0));
        int64_t submitted = us();
        waitflip();
        if (fences) {
            check(next >= 0);
            waitfd(next);
            if (prev >= 0)
                close(prev);
            prev = next;
        }
        if (last)
            check(!drmModeRmFB(fd, last));
        if (fresh)
            last = fb;
        if (i >= 2)
            printf("sample %s %ld %ld\n", label, (long)(submitted - start), (long)(us() - start));
    }
    if (prev >= 0)
        close(prev);
    if (last) {
        check(!commit(b[1].fb, -1, NULL, 0));
        waitflip();
        check(!drmModeRmFB(fd, last));
    }
}

static void put(drmModeAtomicReq *req, uint32_t id, uint32_t type, const char *name, uint64_t v) {
    uint32_t p = prop(id, type, name, NULL);
    check(p && drmModeAtomicAddProperty(req, id, p, v) > 0);
}

static void layer(drmModeAtomicReq *r, uint32_t plane, uint32_t fb, int width) {
    put(r, plane, PL, "FB_ID", fb);
    put(r, plane, PL, "CRTC_ID", fb ? crtc : 0);
    if (!fb)
        return;
    put(r, plane, PL, "SRC_X", 0);
    put(r, plane, PL, "SRC_Y", 0);
    put(r, plane, PL, "SRC_W", mode.hdisplay << 16);
    put(r, plane, PL, "SRC_H", mode.vdisplay << 16);
    put(r, plane, PL, "CRTC_X", 0);
    put(r, plane, PL, "CRTC_Y", 0);
    put(r, plane, PL, "CRTC_W", width);
    put(r, plane, PL, "CRTC_H", mode.vdisplay);
}

// Verify rejection caching on VKMS, which cannot scale an overlay.
// Always retest the complete state after a layout or mode change.
static void reject_scaling(struct buf b) {
    drmModeAtomicReq *r = drmModeAtomicAlloc();
    check(r);
    layer(r, overlay, b.fb, mode.hdisplay / 2);
    for (int run = 0; run < 4; run++) {
        int cached = run == 1 || run == 2;
        int rejected = 0;
        int calls = 0;
        int64_t start = us();
        for (int i = 0; i < 100; i++) {
            if (cached && rejected)
                continue;
            int rc = drmModeAtomicCommit(fd, r, DRM_MODE_ATOMIC_TEST_ONLY, NULL);
            check(rc == -EINVAL || rc == -ERANGE);
            rejected = 1;
            calls++;
        }
        printf("rejected %s %d calls %ld us\n", cached ? "cached" : "always", calls,
               (long)(us() - start));
    }
    drmModeAtomicFree(r);
}

static void writeback(struct buf dest, uint32_t base, uint32_t above, uint32_t changed_plane) {
    int fence = -1;
    drmModeAtomicReq *r = drmModeAtomicAlloc();
    if (changed_plane) {
        // Leave the other plane untouched, including its FB_ID.
        put(r, changed_plane, PL, "FB_ID", changed_plane == primary ? base : above);
    } else {
        layer(r, primary, base, mode.hdisplay);
        layer(r, overlay, above, mode.hdisplay);
    }
    // Use the writeback connector alone. VKMS cannot clone this output.
    put(r, output, CO, "CRTC_ID", 0);
    put(r, wb, CO, "CRTC_ID", crtc);
    put(r, wb, CO, "WRITEBACK_FB_ID", dest.fb);
    put(r, wb, CO, "WRITEBACK_OUT_FENCE_PTR", (uintptr_t)&fence);
    check(!drmModeAtomicCommit(fd, r, DRM_MODE_ATOMIC_ALLOW_MODESET, NULL));
    check(fence >= 0);
    waitfd(fence);
    close(fence);
    drmModeAtomicFree(r);
    // End the one-shot writeback job before requesting another capture.
    // Leave the displayed planes intact on the virtual output.
    r = drmModeAtomicAlloc();
    check(r);
    put(r, wb, CO, "CRTC_ID", 0);
    put(r, output, CO, "CRTC_ID", crtc);
    check(!drmModeAtomicCommit(fd, r, DRM_MODE_ATOMIC_ALLOW_MODESET, NULL));
    drmModeAtomicFree(r);
}

// Compare single-cell updates with and without a damage blob.
// The two buffers must agree outside the damaged cell.
static void check_damage(void) {
    damage = prop(primary, PL, "FB_DAMAGE_CLIPS", NULL);
    printf("damage clips primary %u overlay %u\n", damage,
           overlay ? prop(overlay, PL, "FB_DAMAGE_CLIPS", NULL) : 0);
    if (!damage)
        return;
    struct buf pair[] = {make(fd, DRM_FORMAT_XRGB8888, 0),
                         make(fd, DRM_FORMAT_XRGB8888, 0)};
    for (int y = 8; y < 28; y++)
        for (int x = 8; x < 18; x++)
            ((uint32_t *)(pair[1].map + y * pair[1].stride))[x] = 0xffffff;
    for (int n = 0; n < 4; n++) {
        clip = n == 1 || n == 2;
        flips(clip ? "cell-clip" : "cell-full", pair);
    }
}

// Exercise a source crop independently of scaling. Keep the source
// rectangle inside the FB and compare every destination pixel.
static void check_crop(struct buf base, struct buf dest) {
    struct buf src = make(fd, DRM_FORMAT_XRGB8888, 0xffffff);
    for (int y = 0; y < mode.vdisplay; y++)
        for (int x = 0; x < mode.hdisplay; x++)
            ((uint32_t *)(src.map + y * src.stride))[x] = (y << 12) | x;
    drmModeAtomicReq *r = drmModeAtomicAlloc();
    layer(r, primary, base.fb, mode.hdisplay);
    layer(r, overlay, src.fb, 512);
    put(r, overlay, PL, "SRC_X", 32 << 16);
    put(r, overlay, PL, "SRC_Y", 16 << 16);
    put(r, overlay, PL, "SRC_W", 512 << 16);
    put(r, overlay, PL, "SRC_H", 384 << 16);
    put(r, overlay, PL, "CRTC_H", 384);
    put(r, overlay, PL, "CRTC_X", 80);
    put(r, overlay, PL, "CRTC_Y", 60);
    int rc = drmModeAtomicCommit(fd, r, DRM_MODE_ATOMIC_TEST_ONLY, NULL);
    if (!rc) {
        check(!drmModeAtomicCommit(fd, r, 0, NULL));
        writeback(dest, base.fb, src.fb, overlay);
        int errors = 0;
        for (int y = 0; y < mode.vdisplay; y++)
            for (int x = 0; x < mode.hdisplay; x++) {
                uint32_t got = ((uint32_t *)(dest.map + y * dest.stride))[x] & 0xffffff;
                uint32_t want = (x >= 80 && x < 592 && y >= 60 && y < 444)
                    ? ((y - 60 + 16) << 12) | (x - 80 + 32) : 0xff0000;
                errors += got != want;
            }
        printf("source crop mismatched pixels %d\n", errors);
        check(!errors);
    } else {
        check(rc == -EINVAL || rc == -ERANGE);
        printf("source crop rejected %d\n", rc);
    }
    drmModeAtomicFree(r);
}

// Alternate a translucent subtitle, a moving background and removal.
// Only the plane that changed should be submitted after the first frame.
static void check_subtitle(struct buf *b, struct buf dest) {
    struct buf title = make(fd, DRM_FORMAT_ARGB8888, 0);
    struct buf empty = make(fd, DRM_FORMAT_ARGB8888, 0);
    for (int y = 500; y < 540; y++)
        for (int x = 320; x < 700; x++)
            ((uint32_t *)(title.map + y * title.stride))[x] =
                (x % 8 < 4) ? 0xffffffff : 0x80000080;
    for (int n = 0; n < 4; n++) {
        int green = n >= 2, visible = n == 1 || n == 2;
        writeback(dest, b[green].fb, visible ? title.fb : empty.fb,
                  !n ? 0 : n == 2 ? primary : overlay);
        for (int y = 0; y < mode.vdisplay; y++)
            for (int x = 0; x < mode.hdisplay; x++) {
                uint32_t got = ((uint32_t *)(dest.map + y * dest.stride))[x] & 0xffffff;
                uint32_t want = green ? 0xff00 : 0xff0000;
                if (visible && x >= 320 && x < 700 && y >= 500 && y < 540)
                    want = x % 8 < 4 ? 0xffffff : green ? 0x007f80 : 0x7f0080;
                check(got == want);
            }
    }
    printf("subtitle 4 writebacks passed\n");
}

static void check_layers(struct buf *b) {
    struct buf top = make(fd, DRM_FORMAT_ARGB8888, 0xff336699);
    reject_scaling(top);
    struct buf dest = make(fd, DRM_FORMAT_XRGB8888, 0);
    check_crop(b[0], dest);
    check_subtitle(b, dest);
    for (int y = 80; y < 240; y++)
        for (int x = 100; x < 300; x++)
            ((uint32_t *)(top.map + y * top.stride))[x] = 0;
    for (int i = 0; i < 4; i++) {
        writeback(dest, b[i % 2].fb, i == 3 ? 0 : top.fb, 0);
        for (int y = 0; y < mode.vdisplay; y++)
            for (int x = 0; x < mode.hdisplay; x++) {
                uint32_t got = ((uint32_t *)(dest.map + y * dest.stride))[x] & 0xffffff;
                uint32_t want = (i == 3 || (x >= 100 && x < 300 && y >= 80 && y < 240))
                                    ? (i % 2 ? 0x00ff00 : 0xff0000)
                                    : 0x336699;
                if (got != want) {
                    fprintf(stderr, "pixel %d %d %d: %x vs %x\n", i, x, y, got, want);
                    exit(1);
                }
            }
        printf("writeback %d pass\n", i);
    }
}

// Distinct corners and a moving stripe expose stale buffers and row offsets.
static uint32_t pattern(int x, int y, int frame) {
    return 0xff000000u | (x < frame * 17 ? 0x940000 : 0x210000) |
           (y < mode.vdisplay / 2 ? 0x9900 : 0x3300) | frame;
}

// Use real PRIME handles for direct display, video above a static background,
// and video under an ARGB foreground. Drop the video plane on the final frame.
static void verify_video(struct buf dest, struct buf ui, struct buf video, int frame) {
    int above = frame >= 4 && frame < 7;
    int below = frame >= 7 && frame < 10;
    int removed = frame == 10;
    uint32_t base = above || removed ? ui.fb : video.fb;
    uint32_t foreground = above ? video.fb : below ? ui.fb : 0;
    uint32_t video_only = above && frame > 4 ? overlay : below && frame > 7 ? primary : 0;
    writeback(dest, base, foreground, video_only);
    for (int y = 0; y < mode.vdisplay; y++) {
        const uint32_t *pixels = (uint32_t *)(dest.map + y * dest.stride);
        for (int x = 0; x < mode.hdisplay; x++) {
            uint32_t expected = removed ? 0 : pattern(x, y, frame) & 0xffffff;
            if ((below || removed) && y >= 72 && y < 96 && x >= 100 && x < 380)
                expected = 0x336699;
            if ((pixels[x] & 0xffffff) != expected) {
                fprintf(stderr, "PRIME frame %d at %d,%d got %x expected %x\n",
                        frame, x, y, pixels[x], expected);
                exit(1);
            }
        }
    }
}

// Exercise the fallback in the probe after VKMS rejects a scaled overlay.
// Sample the imported frame at half width and rotate it 180 degrees.
static void fallback(struct buf src, int handle, struct buf ui, struct buf dest, int frame) {
    drmModeAtomicReq *r = drmModeAtomicAlloc();
    check(r);
    layer(r, primary, ui.fb, mode.hdisplay);
    layer(r, overlay, src.fb, mode.hdisplay / 2);
    int rc = drmModeAtomicCommit(fd, r, DRM_MODE_ATOMIC_TEST_ONLY, NULL);
    drmModeAtomicFree(r);
    check(rc == -EINVAL || rc == -ERANGE);
    struct buf merged = make(fd, DRM_FORMAT_XRGB8888, 0);
    struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ};
    check(!ioctl(handle, DMA_BUF_IOCTL_SYNC, &sync));
    for (int y = 0; y < mode.vdisplay; y++) {
        const uint32_t *row = (uint32_t *)(src.map + y * src.stride);
        uint32_t *output_row = (uint32_t *)(merged.map + (mode.vdisplay - 1 - y) * merged.stride);
        for (int x = 0; x < mode.hdisplay / 2; x++)
            output_row[mode.hdisplay / 2 - 1 - x] = row[2 * x];
    }
    sync.flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ;
    check(!ioctl(handle, DMA_BUF_IOCTL_SYNC, &sync));
    writeback(dest, merged.fb, 0, 0);
    for (int y = 0; y < mode.vdisplay; y++) {
        const uint32_t *row = (uint32_t *)(dest.map + y * dest.stride);
        for (int x = 0; x < mode.hdisplay; x++) {
            uint32_t expected = x < mode.hdisplay / 2
                ? pattern(mode.hdisplay - 2 - 2 * x, mode.vdisplay - 1 - y, frame) : 0;
            check(((row[x] ^ expected) & 0xffffff) == 0);
        }
    }
}

enum path { COPY, PRIME, VERIFY_PRIME };

// Exchange two preallocated, linear frames with a producer via inherited
// descriptors. Send release tokens only after the successor is on screen.
static void transfer(const char *node, enum path path) {
    int shared = path != COPY, verify = path == VERIFY_PRIME;
    int from = open(node, O_RDWR | O_CLOEXEC);
    check(from >= 0);
    struct buf src[2], dst[2];
    int handles[2] = {-1, -1};
    int token[2], ready[2];
    check(!pipe(token) && !pipe(ready));
    size_t bytes = mode.hdisplay * mode.vdisplay * 4;
    for (int k = 0; k < 2; k++) {
        if (shared) {
            src[k] = make(from, DRM_FORMAT_XRGB8888, 0);
            check(!drmPrimeHandleToFD(from, src[k].handle, DRM_RDWR | DRM_CLOEXEC, &handles[k]));
            dst[k] = src[k];
            check(!drmPrimeFDToHandle(fd, handles[k], &dst[k].handle));
            dst[k].fb = add(dst[k]);
        } else {
            dst[k] = make(fd, DRM_FORMAT_XRGB8888, 0);
            src[k] = dst[k];
            src[k].map =
                mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
            check(src[k].map != MAP_FAILED);
        }
        check(dst[k].stride == mode.hdisplay * 4);
    }
    pid_t pid = fork();
    check(pid >= 0);
    if (!pid) {
        close(fd);
        close(token[1]);
        close(ready[0]);
        unsigned char t;
        while (read(token[0], &t, 1) == 1) {
            int k = t % 2;
            struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_WRITE};
            if (shared)
                check(!ioctl(handles[k], DMA_BUF_IOCTL_SYNC, &sync));
            if (verify) {
                for (int y = 0; y < mode.vdisplay; y++) {
                    uint32_t *pixels = (uint32_t *)(src[k].map + y * src[k].stride);
                    for (int x = 0; x < mode.hdisplay; x++)
                        pixels[x] = pattern(x, y, t);
                }
            } else {
                memset(src[k].map, t, bytes);
            }
            sync.flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_WRITE;
            if (shared)
                check(!ioctl(handles[k], DMA_BUF_IOCTL_SYNC, &sync));
            check(write(ready[1], &t, 1) == 1);
        }
        _exit(0);
    }
    close(token[0]);
    close(ready[1]);
    struct buf dest = {0}, ui = {0};
    if (verify) {
        dest = make(fd, DRM_FORMAT_XRGB8888, 0);
        ui = make(fd, DRM_FORMAT_ARGB8888, 0);
        check(mode.hdisplay >= 380 && mode.vdisplay >= 96);
        for (int y = 72; y < 96; y++)
            for (int x = 100; x < 380; x++)
                ((uint32_t *)(ui.map + y * ui.stride))[x] = 0xff336699;
    }
    for (unsigned char t = 1; t <= (verify ? 11 : 26); t++) {
        int k = t % 2;
        unsigned char ack;
        int64_t start = us();
        check(write(token[1], &t, 1) == 1 && read(ready[0], &ack, 1) == 1 && ack == t);
        if (verify) {
            printf("PRIME writeback %u\n", t);
            if (t == 11)
                fallback(dst[k], handles[k], ui, dest, t);
            else
                verify_video(dest, ui, dst[k], t);
            continue;
        }
        if (!shared)
            memcpy(dst[k].map, src[k].map, bytes);
        check(!commit(dst[k].fb, -1, NULL, 0));
        int64_t submitted = us();
        waitflip();
        if (t >= 3)
            printf("sample %s %ld %ld\n", shared ? "prime" : "copy", (long)(submitted - start),
                   (long)(us() - start));
        check(dst[k].map[0] == t && dst[k].map[bytes - 1] == t);
    }
    close(token[1]);
    close(ready[0]);
    int status;
    check(waitpid(pid, &status, 0) == pid && status == 0);
    for (int k = 0; k < 2; k++)
        if (handles[k] >= 0)
            close(handles[k]);
    close(from);
}

// Submit a flip to virtio with an unsignaled input fence from a VKMS flip.
static void delayed(struct buf *b) {
    // All helpers operate on fd. Keep the producer's mode and CRTC
    // unchanged while the consumer uses a separate atomic request.
    int vk = fd;
    fd = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
    check(fd >= 0);
    drmVersion *ver = drmGetVersion(fd);
    check(ver && !strcmp(ver->name, "virtio_gpu"));
    check(!drmSetClientCap(fd, DRM_CLIENT_CAP_ATOMIC, 1));
    drmModePlaneRes *ps = drmModeGetPlaneResources(fd);
    check(ps);
    uint32_t p = 0;
    for (unsigned i = 0; i < ps->count_planes; i++) {
        uint64_t type = 0;
        check(prop(ps->planes[i], PL, "type", &type));
        if (type == DRM_PLANE_TYPE_PRIMARY)
            p = ps->planes[i];
    }
    uint32_t in = prop(p, PL, "IN_FENCE_FD", NULL), fb = prop(p, PL, "FB_ID", NULL);
    struct buf dest[2] = {make(fd, DRM_FORMAT_XRGB8888, 0xff0000),
                          make(fd, DRM_FORMAT_XRGB8888, 0xff00)};
    int guest = fd;
    check(p && in && fb);
    drmModeFreePlaneResources(ps);
    drmFreeVersion(ver);
    int pending = 0;
    for (int i = 0; i < 8; i++) {
        fd = vk;
        int fence = -1;
        check(!commit(b[i % 2].fb, -1, &fence, 0));
        fd = guest;
        drmModeAtomicReq *r = drmModeAtomicAlloc();
        check(r);
        check(drmModeAtomicAddProperty(r, p, fb, dest[i % 2].fb) > 0);
        check(drmModeAtomicAddProperty(r, p, in, fence) > 0);
        struct pollfd pollfd = {.fd = fence, .events = POLLIN};
        check(
            !drmModeAtomicCommit(fd, r, DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT, NULL));
        if (!poll(&pollfd, 1, 0))
            pending++;
        waitflip();
        check(poll(&pollfd, 1, 0) == 1 && (pollfd.revents & POLLIN));
        close(fence);
        drmModeAtomicFree(r);
        fd = vk;
        waitflip();
    }
    close(guest);
    printf("delayed fences %d/8 pending at submit\n", pending);
    check(pending > 0);
}

int main(int argc, char **argv) {
    setbuf(stdout, NULL);
    check(argc == 2 || argc == 3);
    fd = open(argv[1], O_RDWR | O_CLOEXEC);
    check(fd >= 0);
    drmVersion *ver = drmGetVersion(fd);
    check(ver && (!strcmp(ver->name, "virtio_gpu") || !strcmp(ver->name, "vkms")));
    // Read an active VKMS plane without taking master from the login seat.
    if (argc == 3) {
        check(!strcmp(ver->name, "vkms"));
        drmModeFB2 *fb = drmModeGetFB2(fd, strtoul(argv[2], NULL, 10));
        check(fb && fb->handles[0] && ((fb->width == 1024 && fb->height == 768) ||
            (fb->width == 256 && fb->height == 256)));
        check(fb->pixel_format == DRM_FORMAT_XRGB8888 || fb->pixel_format == DRM_FORMAT_ARGB8888);
        struct drm_mode_map_dumb m = {.handle = fb->handles[0]};
        check(!drmIoctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &m));
        unsigned char *map = mmap(NULL, fb->pitches[0] * fb->height, PROT_READ, MAP_SHARED, fd, m.offset);
        check(map != MAP_FAILED);
        for (unsigned y = 0; y < fb->height; y++)
            check(fwrite(map + y * fb->pitches[0], 4, fb->width, stdout) == fb->width);
        return 0;
    }
    check(!drmSetClientCap(fd, DRM_CLIENT_CAP_ATOMIC, 1));
    drmSetClientCap(fd, DRM_CLIENT_CAP_WRITEBACK_CONNECTORS, 1);
    drmModeRes *res = drmModeGetResources(fd);
    check(res && res->count_crtcs == 1);
    crtc = res->crtcs[0];
    for (int i = 0; i < res->count_connectors; i++) {
        drmModeConnector *c = drmModeGetConnector(fd, res->connectors[i]);
        check(c);
        if (c->connector_type == DRM_MODE_CONNECTOR_WRITEBACK)
            wb = c->connector_id;
        else if (c->connection == DRM_MODE_CONNECTED) {
            output = c->connector_id;
            for (int j = 0; j < c->count_modes; j++)
                if (c->modes[j].hdisplay == 1024 && c->modes[j].vdisplay == 768) {
                    mode = c->modes[j];
                    break;
                }
        }
        drmModeFreeConnector(c);
    }
    check(output && mode.hdisplay);
    drmModePlaneRes *ps = drmModeGetPlaneResources(fd);
    check(ps);
    for (unsigned k = 0; k < ps->count_planes; k++) {
        uint64_t type = 0;
        check(prop(ps->planes[k], PL, "type", &type));
        if (type == DRM_PLANE_TYPE_PRIMARY)
            primary = ps->planes[k];
        if (type == DRM_PLANE_TYPE_OVERLAY)
            overlay = ps->planes[k];
    }
    fbprop = prop(primary, PL, "FB_ID", NULL);
    inf = prop(primary, PL, "IN_FENCE_FD", NULL);
    outf = prop(crtc, CR, "OUT_FENCE_PTR", NULL);
    uint64_t vrr = 0;
    uint32_t cap = prop(output, CO, "vrr_capable", &vrr);
    printf("device %s primary %u overlay %u writeback %u fences %u %u vrr %u %lu %u\n", ver->name,
           primary, overlay, wb, inf, outf, cap, (unsigned long)vrr,
           prop(crtc, CR, "VRR_ENABLED", NULL));
    struct buf b[] = {make(fd, DRM_FORMAT_XRGB8888, 0xff0000),
                      make(fd, DRM_FORMAT_XRGB8888, 0xff00)};
    check(!drmModeSetCrtc(fd, crtc, b[1].fb, 0, 0, &output, 1, &mode));
    const char *seq[] = {"flip",  "atomic", "fresh", "test",   "fence",
                         "fence", "test",   "fresh", "atomic", "flip"};
    for (unsigned i = 0; i < sizeof(seq) / sizeof(*seq); i++) {
        if (!strcmp(seq[i], "fence") && (!inf || !outf))
            continue;
        flips(seq[i], b);
    }
    // A successful property test does not imply connector support.
    if (prop(crtc, CR, "VRR_ENABLED", NULL)) {
        drmModeAtomicReq *req = drmModeAtomicAlloc();
        put(req, crtc, CR, "VRR_ENABLED", 1);
        int test = drmModeAtomicCommit(fd, req, DRM_MODE_ATOMIC_TEST_ONLY, NULL);
        printf("vrr test %d capable %lu\n", test, (unsigned long)vrr);
        drmModeAtomicFree(req);
    }
    check_damage();
    transfer(argv[1], COPY);
    transfer(argv[1], PRIME);
    transfer(argv[1], PRIME);
    transfer(argv[1], COPY);
    if (!strcmp(ver->name, "vkms")) {
        check(overlay && wb && outf);
        delayed(b);
        check_layers(b);
        transfer(argv[1], VERIFY_PRIME);
        printf("PRIME direct, overlay, underlay, removal, rotated fallback: 11 writebacks passed (4 video-only)\n");
    }
    drmModeFreePlaneResources(ps);
    drmModeFreeResources(res);
    drmFreeVersion(ver);
    printf("done\n");
}
