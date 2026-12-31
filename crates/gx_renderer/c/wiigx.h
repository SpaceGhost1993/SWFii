/* WiiFlash GX device layer (libogc). Used by the Rust crate wiiflash_gx
 * (src/ogc.rs). Structs must match src/device.rs byte-for-byte. */
#ifndef WIIFLASH_WIIGX_H
#define WIIFLASH_WIIGX_H

typedef struct {
    float x, y;
    unsigned char rgba[4];
} wgx_vertex; /* 12 bytes: GX_VA_POS (XY F32) + GX_VA_CLR0 (RGBA8) */

typedef struct {
    float m[6];          /* x' = m0*x + m2*y + m4 ; y' = m1*x + m3*y + m5 */
    short mul[4];        /* TEV C1, 0..255 */
    short add[4];        /* TEV C2, -1023..1023 */
    unsigned char blend, zmode, color_write, prim;
    unsigned int zlevel;
    const void *tex;     /* GX_TF_RGBA8 tiled, 32-byte aligned, flushed; NULL = vertex colour */
    unsigned short tex_w, tex_h;
    unsigned char wrap_s, wrap_t, linear, pad;
    float tm[6];         /* s = t0*x + t1*y + t2 ; t = t3*x + t4*y + t5 (object space) */
} wgx_draw_params;

/* Video + GX init. Text console is created on its own framebuffer and shown
 * first; GX output is shown only after the first successful frame. Returns 0. */
int wgx_init(void);
/* Logical (Ruffle viewport) size; width = EFB width unless changed below. */
void wgx_dims(unsigned int *w, unsigned int *h);
/* Map a logical width onto the EFB width (e.g. 854 on 16:9 TVs). Opt-in. */
void wgx_set_logical_width(unsigned int w);
/* 1 if the Wii system setting is 16:9. */
int wgx_widescreen(void);
void wgx_flush(const void *p, unsigned int len);
void wgx_begin_frame(const unsigned char clear[4]);
void wgx_draw_indexed(const wgx_draw_params *p, const wgx_vertex *verts, const unsigned short *idx, unsigned int nidx, unsigned int nverts);
/* Mission 144 (F2): nverts positions (8 B each) followed by one RGBA8 colour; colour array stride 0. */
void wgx_draw_indexed_uni(const wgx_draw_params *p, const unsigned char *verts, const unsigned short *idx, unsigned int nidx, unsigned int nverts);
void wgx_draw_indexed_dl(const wgx_draw_params *p, const unsigned char *verts, int uni, const unsigned char *list, unsigned int bytes, unsigned int nidx, unsigned int nverts);
void wgx_dl_flush(const void *p, unsigned int len);
void wgx_draw_direct(const wgx_draw_params *p, const wgx_vertex *verts, unsigned int n);
void wgx_end_frame(void);
void wgx_debug_snapshot(unsigned int out[98]);
/* 1 = show the text console framebuffer, 0 = show GX output. */
void wgx_show_console(int show);
void wgx_console_redraw_begin(void);
void wgx_console_redraw_end(void);
int wgx_console_shown(void);
/* Reports EFB/XFB/FIFO setup for diagnostics. */
void wgx_info(unsigned int out[6]);
/* Mission 60: render to texture. Between frames only (before wgx_begin_frame), on the render thread. begin: 1 if the
 * EFB now holds the cleared region x0,y0 w x h of a cache (clear = premultiplied RGBA; x0, y0 multiples of 4; w, h at
 * most 640 x 528); draws in cache pixel coordinates then go there. end: copies the region as GX_TF_RGBA8 texels into
 * its place in dst (the cache texture: tex_w x tex_h, tiled, 32-byte aligned), waits for the GPU, restores the frame
 * state. A cache larger than the EFB is drawn region by region. */
int wgx_rtt_begin(unsigned int x0, unsigned int y0, unsigned int w, unsigned int h, const unsigned char clear[4]);
/* Mission 95: 1 = alpha writes follow colour writes during a render to texture (mask stencils leave alpha alone). */
void wgx_set_mask_alpha_fix(int on);
void wgx_rtt_end(void *dst, unsigned int tex_w, unsigned int tex_h, unsigned int x0, unsigned int y0, unsigned int w, unsigned int h);
void wgx_rtt_counts(unsigned int out[2]);
/* Mission 116.1: restart robustness (wiigx.c explains each). */
void wgx_m1161_set_restart(int restart, int gxreset);
void wgx_m1161_set_bounded(int on);
void wgx_m1161_set_test_stall(int on);
void wgx_m1161_mark(unsigned int id);
void wgx_vsync_bounded(void);
void wgx_m1161_quiesce(unsigned int out[8], int freeze);
void wgx_m1161_force_console(void);
void wgx_m1551_bare_console(void); /* Mission 155.1 */
void wgx_m1161_freeze(void);
void wgx_m1161_stats(unsigned int out[8]);
void wgx_m1161_crumbs(unsigned int us[12], unsigned int probe[8]);
unsigned int wgx_m1161_now_us(void);
void wgx_m1161_stop_tick(void);

/* Mission 116.2 (S2): silent restart (black framebuffer instead of the console until the first GX frame) */
void wgx_m1162_set_silent_boot(int on);
void wgx_m1162_hold(void);
void wgx_m1162_reveal(void);
int wgx_m1162_holding(void);

/* Mission 118: Stage3D on the GPU (src/s3dgx.rs explains the model). Inside a frame, on the render thread, outside
 * render-to-texture. begin: m maps back-buffer pixels to logical pixels; then clears and draws in order; end restores
 * the 2D state (one colour channel, no alpha compare, depth = mask level 0 everywhere). */
typedef struct {
    float x, y, z;          /* back-buffer pixels; GX view-space z (s3dgx::zv) */
    float s, t, q;          /* projective texture coordinates (sent as the normal: GX_TG_NRM, MTX3x4) */
    unsigned char c0[4];    /* TEX: multiplier; COLOR: the colour */
    unsigned char c1[4];    /* TEX: adder */
} wgx_v3d;                  /* 32 bytes */
typedef struct {
    float m[6];
    const void *tex;        /* tiled in tex_fmt, 32-byte aligned, flushed */
    unsigned short tex_w, tex_h;
    unsigned char wrap_s, wrap_t, linear, recipe; /* recipe 0: c0 ; 1: tex * c0 + c1 */
    unsigned char kil, kref;                      /* kil 1: keep texA >= kref ; 2: keep texA <= kref */
    unsigned char ztest, zfunc, zwrite, cmask, bsrc, bdst;
    unsigned char tex_fmt;                        /* Mission 119: 0 RGBA8, 1 CMPR, 2 IA8, 3 RGB5A3 */
} wgx_p3d;
void wgx_s3d_begin(const float m[6], unsigned int w, unsigned int h);
void wgx_s3d_clear(const unsigned char rgba[4], int color, int depth_on, float z);
void wgx_s3d_draw(const wgx_p3d *p, const wgx_v3d *v, unsigned int n);
void wgx_s3d_end(void);
void wgx_s3d_counts(unsigned int out[4]);
/* Mission 126 (B): Stage3D render-to-texture on the GPU (RGB8 EFB, between frames; see wiigx.c). */
int wgx_s3drtt_begin(unsigned int w, unsigned int h, const unsigned char clear[4]);
void wgx_s3drtt_end(void *dst, unsigned int w, unsigned int h);
void wgx_s3drtt_counts(unsigned int out[4]);
void wgx_s3drtt_set_diag(int on);
void wgx_s3drtt_peek(unsigned int out[8]);

#endif
