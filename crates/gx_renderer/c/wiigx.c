/* WiiFlash GX device layer on libogc (devkitPPC r50 / libogc 3.1.0 headers).
 *
 * Pipeline per draw:
 *   - Orthographic projection in EFB pixels; position matrix from Ruffle's
 *     2D affine matrix; z = depth "stencil" level (masks).
 *   - Vertex format 0: POS XY f32 + CLR0 RGBA8, indexed (DMA arrays) or direct.
 *   - One TEV stage: out = b * C1 + C2 (b = rasterized colour or texture),
 *     i.e. Flash colour transform (mult in C1, signed add in C2).
 *   - Textures: GX_TF_RGBA8, texcoords generated from object-space position
 *     with a 2x4 texture matrix (GX_TG_POS).
 *   - Blend modes map to GX_SetBlendMode; masks use Z compare EQUAL/ALWAYS.
 * Frame end: GX_DrawDone, GX_CopyDisp to the back XFB, flip on vsync.
 * All buffers handed in are 32-byte aligned and already flushed by the caller. */
#include <gccore.h>
#include <malloc.h>
#include <string.h>
#include <stdio.h>
#include <math.h>
#include <ogc/lwp_watchdog.h>
#include <ogc/lwp.h>
#include "wiigx.h"

_Static_assert(sizeof(wgx_vertex) == 12, "wgx_vertex layout");
_Static_assert(sizeof(wgx_draw_params) == 84, "wgx_draw_params layout must match src/device.rs");

#define FIFO_SIZE (256 * 1024)

static GXRModeObj *rmode;
static void *xfb[2];
static void *con_xfb;
static int cur_fb;
static void *gp_fifo;
static int console_shown = 1;
/* Mission 116.2 (S2): silent restart. While m1162_hold is set, every place that would put the text console on the TV
 * shows m1162_fb instead: one of the two game framebuffers, filled with black and never the next GX copy target. Set
 * by wgx_init after a clean restart (hand-off without txt=1) and by wgx_m1162_hold (the old process, from the return
 * to the game list until the jump). Cleared when a GX frame is flipped (the first game-list frame) or by
 * wgx_m1162_reveal (FATAL/OOM, text menus, the watchdog's final message). libogc's exception screen sets its own
 * framebuffer, so it stays visible. The console still receives every line. */
static volatile int m1162_hold;
static void *m1162_fb;
static int m1162_silent_boot;
static void *con_target(void) { return m1162_hold ? m1162_fb : con_xfb; }
static void m1162_fill_black(void *fb);
/* Mission #11 freeze diagnostics: last GX step entered (read by the watchdog).
 * 1 draw submit, 2 begin frame, 3 end: DrawDone(1), 4 CopyDisp, 5 DrawDone(2),
 * 6 VSync wait, 0 idle (frame presented). Plain volatile stores only. */
volatile unsigned int wgx_stage;
volatile unsigned int wgx_frames_done;
unsigned int wgx_debug_stage(void) { return wgx_stage; }
unsigned int wgx_debug_frames(void) { return wgx_frames_done; }
/* Mission 12: bounded CPU-side breadcrumbs. No GX calls from the watchdog.
 * Single renderer writer; snapshot disables CPU IRQs briefly to avoid a torn
 * record on this single-core system. Register reads are non-atomic samples. */
#define TRACE_N 8
static volatile u32 diag[16];
static volatile u32 trace[TRACE_N][8];
static volatile u32 finish_irqs;
/* Mission 116.1 (H5): every GPU and VI wait in this file is bounded. Waiters sleep on m1161_q; the finish and retrace
 * notices (interrupt context) and a timeout alarm wake it with LWP_ThreadBroadcast, the same call libogc's own finish
 * and retrace handlers make in the same interrupts (link.py allows exactly that one call: integer-only, no FP). */
static lwpq_t m1161_q = LWP_TQUEUE_NULL;
static void wgx_finish_notice(void) { finish_irqs++; LWP_ThreadBroadcast(m1161_q); } /* integer-only IRQ */
/* Mission 69: retraces counted after the VI registers are written (post-retrace callback; integer-only IRQ). */
static volatile u32 retraces;
static void wgx_retrace_notice(u32 count) { (void)count; retraces++; LWP_ThreadBroadcast(m1161_q); }
static int retrace_ok;      /* the callback slot was free and is ours */
extern volatile u32 wgx_m1161_vtimeouts, wgx_m1161_timeouts, wgx_m1161_frozen;
static int async_present;   /* this frame may skip the VSync wait (set per loop by the player) */
static int flip_pending;    /* a flip was flushed and no retrace was waited for */
static u32 flip_retrace;    /* `retraces` read after that VIDEO_Flush */
static u32 flip_wait_us;
void wgx_set_async_present(int on) { async_present = (on && retrace_ok) ? 1 : 0; }
/* Mission 76: retraces counted so far (read only) and whether the no-wait present is available. */
int wgx_retrace_info(u32 *count) { *count = retraces; return retrace_ok; }

/* ---------------------------------------------------------------- Mission 116.1: restart robustness
 * Bounded waits (H5), restart breadcrumbs (H2), GPU quiesce before a restart (H3), GP reset + sync probe at start-up
 * after a restart (H4), the watchdog's force-console and freeze (H5), the test stall (H7). Hardware registers used
 * (public Flipper/Hollywood register documentation; libogc's gx.c writes the same ones):
 *   CP  0xCC000002 control (bit0 GP FIFO read enable, bit1 CP breakpoint IRQ, bit2 FIFO overflow IRQ, bit3 underflow
 *       IRQ, bit4 GP link, bit5 breakpoint enable) - written 0 = command processor idle, no CP interrupt;
 *   CP  0xCC000004 clear (bit0 overflow, bit1 underflow status);
 *   PE  0xCC00100A interrupt register (bit0/1 token/finish IRQ enable, bit2/3 token/finish status, write 1 clears);
 *   PI  0xCC003004 interrupt mask (0 = no source reaches the CPU);
 *   HID2 (SPR 920) bit 30 = write-gather pipe enable. */
static int m1161_bounded = 1;            /* m1161-gxwait-off.txt (Rust) = libogc's unbounded waits (M116) */
volatile u32 wgx_m1161_timeouts;        /* GPU finish waits that timed out */
volatile u32 wgx_m1161_vtimeouts;       /* retrace waits that timed out */
volatile u32 wgx_m1161_recovers;        /* in-process GP recoveries (abort + resync) after a timeout */
volatile u32 wgx_m1161_ok_frames;       /* frames whose GPU work completed normally */
volatile u32 wgx_m1161_frozen;          /* the watchdog owns the hardware: renderer threads park */
volatile u32 wgx_m1161_test_stall;      /* H7: park the first frame (m1161-test-stall.txt after a restart) */
static lwpq_t m1161_park_q = LWP_TQUEUE_NULL; /* never signalled */
static syswd_t m1161_tick;               /* periodic 20 ms alarm: wakes every bounded waiter to check its deadline */
static int m1161_tick_ok;
volatile u32 wgx_m1161_ticks;           /* alarm ticks so far (the watchdog's interrupt-driven clock check) */
#define M1161_CRUMBS 12
volatile u64 wgx_m1161_crumb[M1161_CRUMBS]; /* time base of each start-up milestone's first occurrence (0 = not yet) */
volatile u32 wgx_m1161_last_crumb;
volatile u32 wgx_m1161_probe[8];        /* restart mode+gxreset, probe tries, result (1 ok), us; CP status, CP control, PE interrupt reg, PI cause found at start-up */
static int m1161_restart_mode;          /* this process was started by a Mission 116 clean restart */
static int m1161_gxreset = 1;          /* m1161-gxreset-off.txt (carried in the hand-off) = no start-up GP reset */
static int m1161_frame_failed;          /* a GPU wait of the current frame timed out */
/* Mission 137 (D): GX FIFO flow control on the Wii (physical beta 1.36 evidence: 8 GPU timeouts whose CP read/write
 * distance was 306-977 KB with a 256 KiB FIFO, i.e. the CPU had written over commands the GPU had not read yet, and
 * byte-shifted index words at the read cursor).
 * libogc protects the immediate-mode FIFO with the CP high/low watermark interrupts: at the high watermark its handler
 * suspends "the GX thread" (_gxcurrentlwp) until the GPU has read down to the low watermark. The GX thread is the thread
 * that called GX_Init, here host.c's main thread, but every GX command is written by the "ruffle" thread (src/wii.rs):
 * the handler suspended main (blocked in join) and the writer kept writing, wrapping over unread commands.
 *  D1 (switch m137-gxthread-off.txt): the ruffle thread becomes the GX thread (GX_SetCurrentGXThread) when it starts,
 *     and main again when it has ended (restart hand-off, shutdown).
 *  D2 (m137-gxresume-off.txt): GX_AbortFrame (the GPU recovery) resets the FIFO and re-enables the overflow interrupt
 *     with the underflow interrupt OFF, but leaves libogc's "suspended by overflow" state set: the suspended GX thread
 *     was never resumed (with 1.36's main as GX thread: SWFii could not leave the game any more after such a timeout).
 *     After an abort that happened in that state, the underflow interrupt is enabled again: the FIFO is empty, so
 *     libogc's own handler resumes the thread and restores the normal interrupt state at once.
 *  D3 (m137-gxwatch-off.txt): the GX thread suspended by overflow while the GPU read cursor does not move for 1 s (a
 *     GPU that stopped mid-frame, no frame in flight to time out) is recovered by the flip thread (abort + D2); the rest
 *     of that frame's draws are skipped and the frame is not shown (as a timed-out frame). Also samples the CP FIFO
 *     read/write distance (max, samples above the FIFO size) for the diagnostics export. */
static volatile int m137_gxthread_on = 1, m137_resume_on = 1, m137_watch_on = 1;
static volatile int m137_skip;           /* D3: the rest of this frame's draws are skipped */
static volatile u32 m137_gx_sets, m137_resumes, m137_hangs, m137_dist_max, m137_overruns, m137_samples;
static u32 m137_rp; static u64 m137_since;
/* host.c, before wgx_init: started by a clean restart? GP reset allowed? */
void wgx_m1161_set_restart(int restart, int gxreset) { m1161_restart_mode = restart ? 1 : 0; m1161_gxreset = gxreset ? 1 : 0; }
static void m1161_crumb(u32 id) {
    if (id < M1161_CRUMBS && !wgx_m1161_crumb[id]) { wgx_m1161_crumb[id] = gettime(); wgx_m1161_last_crumb = id; }
}
void wgx_m1161_mark(unsigned int id) { m1161_crumb(id); }
static void m1161_crumb_fwd(u32 id) { m1161_crumb(id); }
void wgx_m1161_set_bounded(int on) { m1161_bounded = on ? 1 : 0; }
static void m1161_park(void) {
    for (;;) { u32 l = IRQ_Disable(); LWP_ThreadSleep(m1161_park_q); IRQ_Restore(l); }
}
static void m1161_tick_cb(syswd_t alarm, void *arg) { /* decrementer interrupt: integer-only, one call */
    (void)alarm; (void)arg;
    wgx_m1161_ticks++;
    LWP_ThreadBroadcast(m1161_q);
}
/* Waits until *ctr != snap or timeout_ms passed (slot 2 = the watchdog/shutdown, which never parks). Returns 1 if the
 * counter changed. The 20 ms tick wakes the waiter to compare the time base with its deadline, so any number of
 * threads can wait at once. Without the tick (or with bounded waits off) it cannot time out. */
static int m1161_wait(volatile u32 *ctr, u32 snap, u32 timeout_ms, u32 slot) {
    if (*ctr != snap) return 1;
    if (wgx_m1161_frozen && slot != 2) m1161_park();
    int timed = m1161_bounded && m1161_tick_ok;
    u64 deadline = gettime() + millisecs_to_ticks((u64)timeout_ms);
    u32 level = IRQ_Disable();
    while (*ctr == snap && !(timed && gettime() >= deadline)) LWP_ThreadSleep(m1161_q);
    IRQ_Restore(level);
    if (wgx_m1161_frozen && slot != 2) m1161_park();
    return *ctr != snap;
}
/* One VI retrace, bounded (100 ms: a retrace comes every 16.7/20 ms). Falls back to libogc's wait when the post-retrace
 * slot is not ours (then nothing counts retraces here). */
static void m1161_vsync(u32 slot) {
    if (!retrace_ok || !m1161_bounded || !m1161_tick_ok) { VIDEO_WaitVSync(); return; }
    if (!m1161_wait(&retraces, retraces, 100, slot)) wgx_m1161_vtimeouts++;
}
void wgx_vsync_bounded(void) { m1161_vsync(2); }
static void m1161_cp_off(void) {
    volatile u16 *cp = (volatile u16 *)0xCC000000;
    volatile u16 *pe = (volatile u16 *)0xCC001000;
    cp[1] = 0;      /* FIFO read, CP interrupts and GP link off */
    cp[2] = 3;      /* clear overflow/underflow status */
    pe[5] = 0x0C;   /* token/finish interrupts off, their status cleared */
}
static void m1161_wgp_off(void) {
    u32 h;
    __asm__ volatile("mfspr %0,920" : "=r"(h));
    h &= ~0x40000000u;
    __asm__ volatile("mtspr 920,%0\n\tisync" :: "r"(h));
}
/* After a GPU finish wait timed out: stop the GPU so nothing it reads can be freed under it, then let the next frame
 * try again (libogc's own reset handler does GX_Flush + GX_AbortFrame). */
/* Mission 134 (D2): bounded history of GPU finish timeouts (the last M134_EV; physical-Wii diagnosis of freezes with
 * flashing green, which Dolphin does not reproduce). Recorded before the abort resets the FIFO. Entry words:
 * [0] event number, [1] frames done, [2] ms since this process started, [3] GX stage, [4] diag frame, [5] draws, [6] indices, [7] op,
 * [8] CP status, [9] CP control, [10] FIFO read, [11] FIFO write, [12] FIFO bytes, [13] PI cause, [14] PE control,
 * [15] PE token, [16] finish IRQs, [17] last draw texture, [18] its w<<16|h, [19] its vertices, [20] its indices,
 * [21] its op, [22..23] FIFO words at the read cursor. */
#define M134_EV 8
static u32 m134_ev[M134_EV][24];
static volatile u32 m134_ev_n;
volatile u32 wgx_m134_held;            /* D1: failed frames kept off the TV (the last good picture stayed) */
static volatile int m134_hold_on = 1;  /* D1 switch (m134-holdfb-off.txt) */
static volatile int ov_unflipped;      /* D1: the flip thread did not show the frame it finished (timeout) */
void wgx_debug_snapshot(u32 out[98]);
static void m134_record(void) {
    static u32 d[98];
    wgx_debug_snapshot(d);
    u32 n = m134_ev_n;
    u32 *e = m134_ev[n % M134_EV];
    u32 last = d[1] ? (d[1] - 1) % TRACE_N : 0;
    e[0] = n + 1; e[1] = wgx_frames_done; e[2] = wgx_m1161_crumb[0] ? (u32)ticks_to_millisecs(gettime() - wgx_m1161_crumb[0]) : 0; /* since process start */ e[3] = wgx_stage;
    e[4] = d[0]; e[5] = d[1]; e[6] = d[2]; e[7] = d[4];
    e[8] = d[16]; e[9] = d[17]; e[10] = d[18]; e[11] = d[19]; e[12] = d[20]; e[13] = d[21]; e[14] = d[23]; e[15] = d[24];
    e[16] = d[25];
    e[17] = d[26 + last * 8 + 4]; e[18] = d[26 + last * 8 + 5]; e[19] = d[26 + last * 8 + 2]; e[20] = d[26 + last * 8 + 3];
    e[21] = d[26 + last * 8 + 1]; e[22] = d[90]; e[23] = d[91];
    m134_ev_n = n + 1;
}
/* Events recorded so far (all time) and the last min(n, M134_EV) of them, oldest first, 24 words each. */
u32 wgx_m134_events(u32 out[M134_EV * 24]) {
    u32 n = m134_ev_n, k = n < M134_EV ? n : M134_EV;
    for (u32 i = 0; i < k; i++) {
        u32 *e = m134_ev[(n - k + i) % M134_EV];
        for (u32 j = 0; j < 24; j++) out[i * 24 + j] = e[j];
    }
    return n;
}
void wgx_m134_set_hold(int on) { m134_hold_on = on ? 1 : 0; }
/* D1 test hook (dev builds only: not in tester/release builds; m134-test-timeout.txt): every Nth finish wait is treated as timed out although the
 * GPU finished (abort of an idle GPU), to exercise the abort + hold path in Dolphin. 0 = off. */
static volatile u32 m134_test_every, m134_test_n;
void wgx_m134_set_test_timeouts(u32 every) { m134_test_every = every; }
static int m134_test_fail(void) { return m134_test_every && (++m134_test_n % m134_test_every) == 0; }
u32 wgx_m134_held_frames(void) { return wgx_m134_held; }
/* Mission 136 (E, switch m136-gpu-off.txt):
 * (a) wgx_flush while a frame is in flight (M110 overlap: the CPU runs the next input + tick, registering new shapes and
 *     textures, while the GPU still draws the previous frame) no longer writes its GX_InvVtxCache/GX_InvalidateTexAll
 *     into the FIFO: the next wgx_begin_frame / wgx_rtt_begin issues both invalidations before any draw anyway (after
 *     wgx_sync), so they were redundant there. That removes every FIFO write made from the tick while a frame is in
 *     flight: if that frame's 1 s finish wait times out, the flip thread's GX_AbortFrame resets the FIFO, and a command
 *     half-written by the render thread at that moment would leave the GPU parsing garbage (garbage triangles and
 *     further timeouts); with a stalled GPU and a full FIFO such a write could also block the render thread.
 * (b) after any GP recovery (GX_AbortFrame: PI GP reset + FIFO reset, libogc drops pending dirty state) the persistent
 *     state set once by wgx_init (vertex format 0, colour channel, TEV stage count, alpha compare, culling, current
 *     matrix, line width) is issued again at the next wgx_sync on the render thread, before anything is drawn. */
static volatile int m136_gpu_on = 1;
static volatile int m136_need_reinit;
static volatile u32 m136_inv_skipped, m136_reinits;
void wgx_m136_set_gpu(int on) { m136_gpu_on = on ? 1 : 0; }
void wgx_m136_stats(u32 out[4]) { out[0] = m136_inv_skipped; out[1] = m136_reinits; out[2] = m136_gpu_on; out[3] = m136_need_reinit; }
static void m136_reinit(void) {
    m136_need_reinit = 0;
    m136_reinits++;
    GX_SetCullMode(GX_CULL_NONE);
    GX_ClearVtxDesc();
    GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_POS, GX_POS_XY, GX_F32, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_CLR0, GX_CLR_RGBA, GX_RGBA8, 0);
    GX_SetNumChans(1);
    GX_SetChanCtrl(GX_COLOR0A0, GX_DISABLE, GX_SRC_REG, GX_SRC_VTX, 0, GX_DF_NONE, GX_AF_NONE);
    GX_SetNumTevStages(1);
    GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
    GX_SetCurrentMtx(GX_PNMTX0);
    GX_SetLineWidth(6, GX_TO_ZERO);
    GX_InvVtxCache();
    GX_InvalidateTexAll();
}
static void m1161_gp_recover(void) {
    wgx_m1161_recovers++;
    m136_need_reinit = 1; /* Mission 136 (b) */
    m134_record(); /* Mission 134 (D2) */
    volatile u16 *cp = (volatile u16 *)0xCC000000;
    int ovf = (cp[1] & 0xC) == 0x8; /* Mission 137 (D2): libogc suspended the GX thread (overflow) and awaits underflow */
    GX_AbortFrame();
    if (ovf && m137_resume_on) {
        /* empty FIFO: underflow -> libogc resumes it. The writer was suspended inside its frame (whose start the abort
         * discarded): the rest of that frame's draws are skipped and the frame is not shown (D3 skip). */
        m137_skip = 1;
        cp[1] = cp[1] | 0x8; m137_resumes++;
    }
}
static void m1161_gp_recover_fwd(void) { m1161_gp_recover(); }
static int m1161_bounded_fwd(void) { return m1161_bounded && m1161_tick_ok; }
/* Before writing a framebuffer: make sure the last flip has been applied by a retrace, so the framebuffer the VI
 * still showed at the flip (the one about to be written) is no longer on screen. The counter was read after
 * VIDEO_Flush, so a retrace in between only makes this wait one retrace longer, never shorter. */
static void m1161_vsync(u32 slot);
static void m1161_crumb_fwd(u32 id);
static int m1161_wait(volatile u32 *ctr, u32 snap, u32 timeout_ms, u32 slot);
static void wait_flip(void) {
    if (!flip_pending) return;
    if (retraces == flip_retrace) {
        u64 s = gettime();
        u32 stage = wgx_stage;
        wgx_stage = 6;
        /* Mission 116.1: bounded (a retrace that never comes ends the wait after 100 ms; counted) */
        if (!m1161_wait(&retraces, flip_retrace, 100, 0)) wgx_m1161_vtimeouts++;
        else m1161_crumb_fwd(6);
        wgx_stage = stage;
        flip_wait_us += (u32)ticks_to_microsecs(gettime() - s);
    }
    flip_pending = 0;
}
/* Mission 110: CPU/GPU overlap. With overlap allowed (wgx_set_overlap) and a frame that would not wait for the
 * refresh anyway (async_present), wgx_end_frame queues the display copy and a DrawDone and returns at once: the CPU
 * runs the next input + tick while the GPU finishes this frame. The flip thread below (created once, never exits,
 * static stack) sleeps in GX_WaitDrawDone, and when the GPU has finished the frame AND its display copy it hands the
 * framebuffer to the VI exactly as the synchronous path does (SetNextFramebuffer + Flush, then the M69 flip
 * bookkeeping), so a half-drawn frame is never shown. At most one frame is in flight: wgx_sync() waits for it and is
 * called first by every function here that issues GX commands, changes VI state or reads GPU output, and by the
 * Rust backend before it frees, reuses, overwrites or reads anything the frame may read. The finish IRQ itself is
 * unchanged (libogc's handler + the integer-only wgx_finish_notice); the flip runs on a thread, not in an IRQ. */
static int ov_enabled;
static volatile int ov_job;  /* 1 = a frame's copy + DrawDone are queued and the flip has not happened yet */
static void *ov_fb;
static volatile u32 ov_snap; /* Mission 116.1: finish count before the queued DrawDone */
static void m1161_gp_recover_fwd(void);
static int m1161_bounded_fwd(void);
static int m137_check(void);
static lwpq_t ov_qjob, ov_qdone;
static lwp_t ov_thread = LWP_THREAD_NULL;
static u8 ov_stack[16384] __attribute__((aligned(32)));
static volatile u32 ov_frames, ov_waits, ov_wait_us_max, ov_gpu_us_last, ov_gpu_us_max;
static volatile u64 ov_wait_us_total, ov_gpu_us_total, ov_issue_tb;
static void *ov_main(void *arg) {
    (void)arg;
    for (;;) {
        u32 level = IRQ_Disable();
        int m137_hang = 0;
        /* Mission 137 (D3): with the watch on, sleep on m1161_q (woken by every retrace and the 20 ms tick, and by the
         * frame submit) and look at the FIFO in between; else as before on ov_qjob. */
        while (!ov_job) {
            LWP_ThreadSleep(m137_watch_on && m1161_bounded_fwd() ? m1161_q : ov_qjob);
            if (!ov_job && m137_watch_on && m137_check()) { m137_hang = 1; break; }
        }
        IRQ_Restore(level);
        if (m137_hang) {
            m137_hangs++; m137_skip = 1;
            wgx_m1161_timeouts++; m1161_gp_recover_fwd(); /* abort + D2 resume of the GX thread */
            m137_since = 0;
            continue;
        }
        /* Mission 116.1: bounded (1 s); after a timeout the GPU is stopped (abort) before the frame is released */
        if (!m1161_bounded_fwd()) { GX_WaitDrawDone(); wgx_m1161_ok_frames++; }
        else if (!m1161_wait(&finish_irqs, ov_snap, 1000, 1) || m134_test_fail()) {
            wgx_m1161_timeouts++; m1161_gp_recover_fwd();
            /* Mission 134 (D1): the display copy of this frame may never have run: keep the last good picture on the
             * TV; the render thread copies the next frame into this same framebuffer again (see wgx_sync) */
            if (m134_hold_on) { wgx_m134_held++; ov_unflipped = 1; }
        }
        else wgx_m1161_ok_frames++;
        if (!ov_unflipped) {
        VIDEO_SetNextFramebuffer(ov_fb);
        VIDEO_Flush();
        m1162_hold = 0; /* Mission 116.2: a GX frame is on the TV */
        m1161_crumb_fwd(4);
        flip_retrace = retraces; /* after VIDEO_Flush, as in wgx_end_frame */
        flip_pending = 1;
        }
        u32 us = (u32)ticks_to_microsecs(gettime() - ov_issue_tb);
        ov_gpu_us_last = us; ov_gpu_us_total += us; if (us > ov_gpu_us_max) ov_gpu_us_max = us;
        level = IRQ_Disable();
        ov_job = 0;
        LWP_ThreadBroadcast(ov_qdone);
        IRQ_Restore(level);
    }
    return NULL;
}
/* 1 = overlap allowed; starts the flip thread the first time (returns 0 if it cannot be created: overlap stays off). */
int wgx_set_overlap(int on) {
    if (on && ov_thread == LWP_THREAD_NULL) {
        if (LWP_InitQueue(&ov_qjob) < 0 || LWP_InitQueue(&ov_qdone) < 0) return 0;
        if (LWP_CreateThread(&ov_thread, ov_main, NULL, ov_stack, sizeof(ov_stack), 0x28) < 0) { ov_thread = LWP_THREAD_NULL; return 0; }
    }
    ov_enabled = on ? 1 : 0;
    return 1;
}
int wgx_gpu_busy(void) { return ov_job; }
/* Mission 134 (D1): after an unshown in-flight frame the framebuffer on the TV is still xfb[cur_fb] (cur_fb was
 * toggled when the frame was queued): toggle back so the next frame is copied into the unshown one again. */
static void m134_after_flight(void) {
    if (ov_unflipped) { ov_unflipped = 0; cur_fb ^= 1; }
}
static void m136_sync_tail(void) { if (m136_need_reinit && m136_gpu_on) m136_reinit(); }
void wgx_sync(void) {
    if (!ov_job) { m134_after_flight(); m136_sync_tail(); return; }
    u64 s = gettime();
    u32 stage = wgx_stage;
    wgx_stage = 12; /* waiting for the in-flight frame (watchdog breadcrumb) */
    u32 level = IRQ_Disable();
    while (ov_job) LWP_ThreadSleep(ov_qdone); /* Mission 116.1: bounded via the flip thread's 1 s finish wait */
    IRQ_Restore(level);
    if (wgx_m1161_frozen) { for (;;) { u32 l = IRQ_Disable(); LWP_ThreadSleep(ov_qdone); IRQ_Restore(l); } }
    wgx_stage = stage;
    m134_after_flight();
    m136_sync_tail();
    u32 us = (u32)ticks_to_microsecs(gettime() - s);
    ov_waits++; ov_wait_us_total += us; if (us > ov_wait_us_max) ov_wait_us_max = us;
}
/* out: frames left in flight, syncs that waited, wait us total (low 32 bits), wait us max, GPU tail us (issue ->
 * flip) last, max, total (low 32 bits), overlap enabled. */
void wgx_overlap_stats(u32 out[8]) {
    out[0] = ov_frames; out[1] = ov_waits; out[2] = (u32)ov_wait_us_total; out[3] = ov_wait_us_max;
    out[4] = ov_gpu_us_last; out[5] = ov_gpu_us_max; out[6] = (u32)ov_gpu_us_total; out[7] = ov_enabled;
}
static u32 read_cp32(unsigned int lo) {
    volatile u16 *cp = (volatile u16 *)0xCC000000;
    u32 hi = cp[lo+1], low = cp[lo], again = cp[lo+1];
    if (hi != again) { hi = again; low = cp[lo]; }
    return (hi << 16) | low;
}
/* Mission 137 (D3), flip thread: samples the FIFO distance; 1 = the GX thread has been suspended by overflow for 1 s
 * while the GPU read cursor did not move (a stopped GPU with no frame in flight). */
static int m137_check(void) {
    volatile u16 *cp = (volatile u16 *)0xCC000000;
    u32 dist = read_cp32(24);
    m137_samples++;
    if (dist > m137_dist_max) m137_dist_max = dist;
    if (dist > FIFO_SIZE) m137_overruns++;
    if ((cp[1] & 0xC) != 0x8) { m137_since = 0; return 0; }
    u32 rp = read_cp32(28);
    u64 now = gettime();
    if (!m137_since || rp != m137_rp) { m137_rp = rp; m137_since = now; return 0; }
    return ticks_to_millisecs(now - m137_since) >= 1000;
}
void wgx_m137_set(int gxthread, int resume, int watch) {
    m137_gxthread_on = gxthread != 0; m137_resume_on = resume != 0; m137_watch_on = watch != 0;
}
/* D1: the calling thread becomes the GX thread (libogc suspends it at the FIFO high watermark). Called by the ruffle
 * thread at its start and by main after it ended; never while the current GX thread is suspended (both are quiet). */
void wgx_m137_gx_thread(void) {
    if (!m137_gxthread_on) return;
    GX_SetCurrentGXThread();
    m137_gx_sets++;
}
/* out: GX thread changes, D2 resumes, D3 hang recoveries, max CP FIFO distance seen, samples above the FIFO size,
 * libogc high-watermark interrupts (GX_GetOverflowCount), distance samples, switches (gxthread | resume<<1 | watch<<2). */
void wgx_m137_stats(u32 out[8]) {
    out[0] = m137_gx_sets; out[1] = m137_resumes; out[2] = m137_hangs; out[3] = m137_dist_max; out[4] = m137_overruns;
    out[5] = GX_GetOverflowCount(); out[6] = m137_samples;
    out[7] = (u32)m137_gxthread_on | ((u32)m137_resume_on << 1) | ((u32)m137_watch_on << 2);
}
/* out[0..15]: frame,draws,vertices,maxbatch,lastop,completed,request,issued,
 * returned,finishIRQbaseline,token,invalid,maxindex,lastprim,laststate,flushes.
 * [16..23]: CP status/control, FIFO read/write/distance, PI cause/mask, PE ctrl.
 * [24]: last GPU token; [25]: finish IRQ count. [26..89]: eight trace records.
 * Trace: serial,op,nverts,nidx,texture-address,WxH,prim/z/blend,chunk-count.
 * All handles are recorded numerically and never dereferenced by the watchdog. */
void wgx_debug_snapshot(u32 out[98]) {
    u32 level = IRQ_Disable();
    for (unsigned int i=0; i<16; i++) out[i]=diag[i];
    for (unsigned int i=0; i<TRACE_N; i++)
        for (unsigned int j=0; j<8; j++) out[26+i*8+j]=trace[i][j];
    out[25]=finish_irqs;
    IRQ_Restore(level);
    volatile u16 *cp=(volatile u16 *)0xCC000000;
    volatile u16 *pe=(volatile u16 *)0xCC001000;
    volatile u32 *pi=(volatile u32 *)0xCC003000;
    out[16]=cp[0]; out[17]=cp[1];
    out[18]=read_cp32(28); out[19]=read_cp32(26); out[20]=read_cp32(24);
    out[21]=pi[0]; out[22]=pi[1]; out[23]=pe[5]; out[24]=pe[7];
    /* Uncached peek at the CP FIFO read cursor, not a claim that these are
     * faulting instructions. Validate the hardware address before any read. */
    u32 base=(u32)MEM_VIRTUAL_TO_PHYSICAL(gp_fifo), rd=out[18];
    for(u32 i=0;i<8;i++) {
        out[90+i]=0xdeadffff;
        if(rd>=base && rd-base<FIFO_SIZE && !(rd&3)) {
            u32 off=(rd-base+i*4)%FIFO_SIZE;
            out[90+i]=*(volatile u32 *)((u8 *)MEM_K0_TO_K1(gp_fifo)+off);
        }
    }
}
static void record_draw(const wgx_draw_params *p, u32 nv, u32 ni, u32 op) {
    u32 serial=++diag[1], slot=(serial-1)%TRACE_N;
    diag[2]+=ni; diag[4]=op; diag[13]=p->prim;
    diag[14]=(p->zmode<<16)|(p->zlevel&65535);
    trace[slot][0]=serial; trace[slot][1]=op; trace[slot][2]=nv;
    trace[slot][3]=ni; trace[slot][4]=(u32)p->tex;
    trace[slot][5]=((u32)p->tex_w<<16)|p->tex_h;
    trace[slot][6]=(p->prim<<24)|(p->zmode<<16)|(p->color_write<<8)|p->blend;
    trace[slot][7]=0;
}
/* Mission 21: why draws were refused. Same rules as before; diag[11] is still the total.
 * 0 primitive or z mode, 1 position matrix, 2 texture matrix, 3 texture, 4 count or alignment, 5 index or vertex. */
static volatile u32 reject_kind[6];
static int valid_params(const wgx_draw_params *p) {
    if (p->prim>2 || p->zmode>2) { reject_kind[0]++; return 0; }
    for (unsigned int i=0;i<6;i++) {
        if (!isfinite(p->m[i])) { reject_kind[1]++; return 0; }
        if (p->tex && !isfinite(p->tm[i])) { reject_kind[2]++; return 0; }
    }
    if (p->tex && !(((u32)p->tex&31)==0 && p->tex_w>0 && p->tex_w<=1024 && p->tex_h>0 && p->tex_h<=1024)) { reject_kind[3]++; return 0; }
    return 1;
}
static void completion(u32 which) {
    diag[6]=which; diag[7]=0; diag[8]=0; diag[9]=finish_irqs;
    diag[4]=8;
    u32 snap = finish_irqs;
    GX_SetDrawDone(); /* same completion primitive as GX_DrawDone, with issued breadcrumb */
    diag[7]=which; diag[4]=9;
    if (!m1161_bounded_fwd()) {
        GX_WaitDrawDone(); /* M116 behaviour (m1161-gxwait-off.txt) */
    } else if (!m1161_wait(&finish_irqs, snap, 1000, 0) || (which == 2 && m134_test_fail())) {
        /* Mission 116.1: the GPU did not finish within 1 s (normal frames take < 0.1 s). Never pretend completion while
         * it may still read memory: stop it first (abort), count it, and let the next frame try again. */
        wgx_m1161_timeouts++;
        m1161_gp_recover();
        m1161_frame_failed = 1;
        diag[8]=0x8000u|which;
        return;
    }
    diag[8]=which;
    if (which == 1) m1161_crumb(3); /* first DrawDone returned */
}
static int gx_frames_shown;
static unsigned int xfb_height;
/* Logical width the projection maps onto the EFB width (854 for 16:9 output
 * of a 640-wide EFB). Defaults to fbWidth: identical to the Mission #3 setup. */
static unsigned int logical_w;

/* Mission 23, adaptive resolution. While a game frame is active the EFB, the display copy and the
 * XFB stride are narrower than the mode's 640, and the VI shows them 1:1 in a window of the same
 * width. Ruffle keeps its logical viewport: only the projection selects which logical range lands
 * in the EFB, so the pointer and hit testing do not change. Nothing is allocated: 640 buffers fit.
 * The console always needs the normal mode, so VI geometry follows console_shown. */
#define WGX_FRAME_MIN_W 320
static GXRModeObj game_mode;
static int frame_active;          /* game_mode describes the GX state */
static int vi_is_game;            /* the VI was last configured with game_mode */
static int vi_stale;              /* the next presented frame must configure the VI */
static unsigned int xfb_stride = 640; /* width of the last display copy */
static float view_left, view_w;   /* logical range the projection maps onto the EFB */

static unsigned int efb_width(void) { return frame_active ? game_mode.fbWidth : rmode->fbWidth; }
static void load_view(void) {
    Mtx44 proj;
    guOrtho(proj, 0, rmode->efbHeight, view_left, view_left + view_w, 0, 1024);
    GX_LoadProjectionMtx(proj, GX_ORTHOGRAPHIC);
}

/* Mission 25, hardware anti-aliasing, opt-in. GX_PF_RGB565_Z16 turns on multisampling: three 16-bit
 * colour and Z samples per pixel, so the EFB holds only 640x264. As gx.h documents for
 * GX_SetScissorBoxOffset, a 480-line picture is then drawn twice: the top half, copied to the top of the
 * XFB, then the bottom half, shifted up in the EFB and copied below it. The copy resolves the samples.
 * The VI, the XFB and the logical viewport do not change, so this can follow the setting between frames.
 * Each pass renders 2 lines beyond its copy, because the copy filter reads the neighbouring line. The
 * offset is a multiple of 4 so the 4x4 dither matrix stays in phase across the join.
 * Mission 27: the copy uses the vertical filter of libogc's AA modes with their sample pattern. Sample x
 * alternates by line (3,9,3 then 9,3,9), and only this tent filter weighs both x columns equally on every line.
 * With a mode's normal filter, M25 and M26 made vertical edges alternate from line to line.
 * Modes without 480 EFB and XFB lines (PAL 528) are refused. Off restores the exact M23 state. */
#define WGX_AA_HALF 240
#define WGX_AA_EFB_LINES 242
#define WGX_AA_OFFSET 236
static int aa_on;
static u32 aa_pass_us; /* first pass's GPU wait, reported with the frame's */
/* Mission 30: image quality presets, which change only the vertical copy filter. Fixed constants, never user input. tools/filter_math_m30.py and filter_eval_m30.py hold the evidence.
 * With libogc's pattern, x alternates by tap and swaps each line, so a filter avoids M26's alternating lines only if its odd and even taps both sum to 32.
 * Every value fits the 6-bit field GX_SetCopyFilter writes, and each sums to 64 so brightness stays the same. Preset 0 is libogc's own table, not a copy. */
#define WGX_AA_PRESETS 3
static int aa_preset;
static u8 *aa_preset_filter(void) {
    static u8 sharper[7] = {0, 2, 16, 28, 16, 2, 0};
    static u8 smooth[7] = {6, 8, 10, 16, 10, 8, 6};
    return aa_preset == 2 ? smooth : aa_preset == 1 ? sharper : TVNtsc480ProgAa.vfilter;
}
static void *aa_copy_dest(void) {
    return aa_on ? (void *)((u8 *)xfb[cur_fb] + efb_width() * VI_DISPLAY_PIX_SZ * WGX_AA_HALF) : xfb[cur_fb];
}
static int aa_cur_pass; /* Mission 144 (I1): the AA half being drawn (0 top, 1 bottom) */
static void aa_load_pass(int pass) {
    unsigned int w = efb_width();
    aa_cur_pass = pass;
    GX_SetScissorBoxOffset(0, pass ? WGX_AA_OFFSET : 0);
    GX_SetScissor(0, pass ? WGX_AA_HALF - 2 : 0, w, WGX_AA_EFB_LINES);
    GX_SetDispCopySrc(0, pass ? WGX_AA_HALF - WGX_AA_OFFSET : 0, w, WGX_AA_HALF);
    GX_SetDispCopyDst(w, WGX_AA_HALF);
    GX_SetCopyClamp(pass ? GX_CLAMP_BOTTOM : GX_CLAMP_TOP);
}
int wgx_aa_supported(void) {
    return rmode->fbWidth == 640 && rmode->efbHeight == 480 && rmode->xfbHeight == 480 && rmode->viHeight == 480 && !rmode->field_rendering && !rmode->aa;
}
int wgx_aa_on(void) { return aa_on; }
/* Call only between frames, on the render thread: wgx_end_frame has waited for the GPU.
 * The next frame's clear quads rewrite the EFB, whose contents the format change invalidates. */
int wgx_set_aa(int on) {
    wgx_sync(); /* Mission 110 */
    on = on ? 1 : 0;
    if (on && !wgx_aa_supported()) return 0;
    if (on == aa_on) return 1;
    aa_on = on;
    if (on) {
        GX_SetPixelFmt(GX_PF_RGB565_Z16, GX_ZC_LINEAR);
        GX_SetCopyFilter(GX_TRUE, TVNtsc480ProgAa.sample_pattern, GX_TRUE, aa_preset_filter());
    } else {
        unsigned int w = efb_width();
        GX_SetPixelFmt(GX_PF_RGB8_Z24, GX_ZC_LINEAR);
        GX_SetCopyFilter(rmode->aa, rmode->sample_pattern, GX_TRUE, rmode->vfilter);
        GX_SetScissorBoxOffset(0, 0);
        GX_SetScissor(0, 0, w, rmode->efbHeight);
        GX_SetDispCopySrc(0, 0, w, rmode->efbHeight);
        GX_SetDispCopyDst(w, xfb_height);
        GX_SetCopyClamp(GX_CLAMP_TOP | GX_CLAMP_BOTTOM);
    }
    return 1;
}
/* Mission 30: between frames only, on the render thread, like wgx_set_aa. The filter is read by the display copy alone: no format change, nothing in the EFB becomes invalid, no extra copy.
 * Out of range is refused and changes nothing. While AA is off the choice is only stored. */
int wgx_set_aa_preset(int preset) {
    wgx_sync(); /* Mission 110 */
    if (preset < 0 || preset >= WGX_AA_PRESETS) return 0;
    if (preset == aa_preset) return 1;
    aa_preset = preset;
    if (aa_on) GX_SetCopyFilter(GX_TRUE, TVNtsc480ProgAa.sample_pattern, GX_TRUE, aa_preset_filter());
    return 1;
}
/* The preset the copy unit has been given, so a capture can name it. */
int wgx_aa_preset(void) { return aa_preset; }

static float zlevel_to_z(unsigned int level) {
    /* View-space z for depth level n (orthographic, near 0 / far 1024). */
    return -(1.0f + (float)(level & 0x3ff));
}

/* Mission 22: every libogc mode outputs 640 VI samples of the 704 active ones, which leaves the
 * picture about 9% too narrow on a 16:9 display, where 854 logical pixels assume the full width.
 * 704 is 640 x 1.1, so 854 x 480 logical pixels come out square. Same EFB and XFB, no GX change. */
#define WGX_WIDE_VI_WIDTH 704
static void wgx_wide_vi(GXRModeObj *m) {
    if (m->fbWidth != 640 || m->viWidth != 640) return;
    m->viWidth = WGX_WIDE_VI_WIDTH;
    m->viXOrigin = (VI_MAX_WIDTH_NTSC - WGX_WIDE_VI_WIDTH) / 2;
}

/* Mission 116.1 (H4): GP sync probe. After a restart (GP reset on) 64 KiB of NOP bytes first: whatever command the
 * previous process may have left the command processor inside is completed by zeros (vertex data or NOPs) before
 * anything real is sent. Then a DrawDone that must come back within 300 ms. The flood stays far below the FIFO's
 * high watermark, so it can never suspend this thread even if the GPU reads nothing. */
#define M1161_NOP_WORDS (64 * 1024 / 4)
static int m1161_probe_once(void) {
    if (m1161_restart_mode && m1161_gxreset) {
        volatile u32 *wgp = (volatile u32 *)0xCC008000;
        for (u32 i = 0; i < M1161_NOP_WORDS; i++) *wgp = 0;
    }
    u32 snap = finish_irqs;
    GX_SetDrawDone();
    if (!m1161_bounded_fwd()) { GX_WaitDrawDone(); return 1; }
    return m1161_wait(&finish_irqs, snap, 300, 2);
}
static void m1161_gx_start(void) {
    GX_Init(gp_fifo, FIFO_SIZE);
    GX_SetDrawDoneCallback(wgx_finish_notice);
}
int wgx_init(void) {
    m1161_crumb(0); /* Mission 116.1: process start (the breadcrumb clock) */
    /* Mission 116.1: wait queues and the 20 ms tick first, so every wait below is bounded. */
    if (m1161_q == LWP_TQUEUE_NULL) LWP_InitQueue(&m1161_q);
    if (m1161_park_q == LWP_TQUEUE_NULL) LWP_InitQueue(&m1161_park_q);
    if (!m1161_tick_ok && SYS_CreateAlarm(&m1161_tick) == 0) {
        struct timespec p = { 0, 20 * 1000000L };
        if (SYS_SetPeriodicAlarm(m1161_tick, &p, &p, m1161_tick_cb, NULL) == 0) m1161_tick_ok = 1;
    }
    {   /* Mission 116.1 (H4): what the previous process left (evidence), then a known-idle GP before VI/GX init. */
        volatile u16 *cp = (volatile u16 *)0xCC000000;
        volatile u16 *pe = (volatile u16 *)0xCC001000;
        volatile u32 *pi = (volatile u32 *)0xCC003000;
        wgx_m1161_probe[0] = (u32)m1161_restart_mode | ((u32)m1161_gxreset << 1);
        wgx_m1161_probe[4] = cp[0]; wgx_m1161_probe[5] = cp[1]; wgx_m1161_probe[6] = pe[5]; wgx_m1161_probe[7] = pi[0];
        if (m1161_restart_mode && m1161_gxreset) {
            m1161_cp_off();   /* command processor idle, CP/PE interrupts off, stale status cleared */
            GX_AbortFrame();  /* no FIFO attached yet in this process: only the PI FIFO reset (libogc) */
            m1161_wgp_off();  /* GX_Init enables the write-gather pipe again */
        }
    }
    VIDEO_Init();
    rmode = VIDEO_GetPreferredMode(NULL);
    if (CONF_GetAspectRatio() == CONF_ASPECT_16_9) wgx_wide_vi(rmode);
    xfb[0] = MEM_K0_TO_K1(SYS_AllocateFramebuffer(rmode));
    xfb[1] = MEM_K0_TO_K1(SYS_AllocateFramebuffer(rmode));
    con_xfb = MEM_K0_TO_K1(SYS_AllocateFramebuffer(rmode));
    if (m1162_silent_boot) {
        /* Mission 116.2 (S2): after a clean restart the TV shows black (xfb[1]; the first GX copy goes to xfb[0])
         * until the first game-list frame is flipped. */
        m1162_fill_black(xfb[1]);
        m1162_fb = xfb[1];
        m1162_hold = 1;
    }
    console_init(con_xfb, 16, 16, rmode->fbWidth, rmode->xfbHeight, rmode->fbWidth * VI_DISPLAY_PIX_SZ);
    {   /* Mission 69: use the post-retrace slot only if nobody else has it; otherwise keep the VSync wait.
         * Mission 116.1: registered before the first retrace wait, so that wait is bounded too. */
        VIRetraceCallback old = VIDEO_SetPostRetraceCallback(wgx_retrace_notice);
        if (old) { VIDEO_SetPostRetraceCallback(old); retrace_ok = 0; } else retrace_ok = 1;
    }
    VIDEO_Configure(rmode);
    VIDEO_SetNextFramebuffer(con_target()); /* Mission 116.2: black after a silent restart */
    VIDEO_SetBlack(FALSE);
    VIDEO_Flush();
    m1161_vsync(2);
    if (rmode->viTVMode & VI_NON_INTERLACE) m1161_vsync(2);

    gp_fifo = memalign(32, FIFO_SIZE);
    if (!gp_fifo) return -1;
    memset(gp_fifo, 0, FIFO_SIZE);
    DCFlushRange(gp_fifo, FIFO_SIZE);
    m1161_gx_start();
    {   /* Mission 116.1 (H4): the GPU must answer before anything else is drawn; up to 3 tries (abort + GX_Init again). */
        u64 t0 = gettime();
        u32 tries = 0;
        int ok = 0;
        while (!ok && tries < 3) {
            if (tries) { GX_AbortFrame(); m1161_gx_start(); }
            tries++;
            ok = m1161_probe_once();
        }
        wgx_m1161_probe[1] = tries; wgx_m1161_probe[2] = (u32)ok;
        wgx_m1161_probe[3] = (u32)ticks_to_microsecs(gettime() - t0);
        if (!ok) wgx_m1161_timeouts++;
    }

    GXColor black = {0, 0, 0, 255};
    GX_SetCopyClear(black, GX_MAX_Z24);
    f32 yscale = GX_GetYScaleFactor(rmode->efbHeight, rmode->xfbHeight);
    xfb_height = GX_SetDispCopyYScale(yscale);
    GX_SetViewport(0, 0, rmode->fbWidth, rmode->efbHeight, 0, 1);
    GX_SetScissor(0, 0, rmode->fbWidth, rmode->efbHeight);
    GX_SetDispCopySrc(0, 0, rmode->fbWidth, rmode->efbHeight);
    GX_SetDispCopyDst(rmode->fbWidth, xfb_height);
    GX_SetCopyFilter(rmode->aa, rmode->sample_pattern, GX_TRUE, rmode->vfilter);
    GX_SetFieldMode(rmode->field_rendering, ((rmode->viHeight == 2 * rmode->xfbHeight) ? GX_ENABLE : GX_DISABLE));
    /* RGB8_Z24: 24-bit depth is used as the mask "stencil". */
    GX_SetPixelFmt(GX_PF_RGB8_Z24, GX_ZC_LINEAR);
    GX_SetCullMode(GX_CULL_NONE);
    GX_SetDispCopyGamma(GX_GM_1_0);
    GX_SetColorUpdate(GX_TRUE);
    GX_SetAlphaUpdate(GX_FALSE);

    logical_w = rmode->fbWidth;
    view_left = 0; view_w = logical_w;
    xfb_stride = rmode->fbWidth;
    load_view();

    GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_POS, GX_POS_XY, GX_F32, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_CLR0, GX_CLR_RGBA, GX_RGBA8, 0);
    GX_SetNumChans(1);
    GX_SetChanCtrl(GX_COLOR0A0, GX_DISABLE, GX_SRC_REG, GX_SRC_VTX, 0, GX_DF_NONE, GX_AF_NONE);
    GX_SetNumTevStages(1);
    GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
    GX_SetCurrentMtx(GX_PNMTX0);
    GX_SetLineWidth(6, GX_TO_ZERO); /* units of 1/6 pixel -> 1 px */
    cur_fb = 0;
    m1161_crumb(1); /* Mission 116.1: GX init done */
    return 0;
}

void wgx_set_logical_width(unsigned int w) {
    wgx_sync(); /* Mission 110 */
    if (w < 16) w = rmode->fbWidth;
    logical_w = w;
    if (!frame_active) { view_left = 0; view_w = logical_w; }
    load_view();
}

/* Mission 23: fb 0 returns to the normal frame. Call only between frames, on the render thread:
 * wgx_end_frame has waited for the GPU, and these are ordinary FIFO state changes. Returns 1 if
 * applied. Refuses anything except a 1:1 window inside the widened 16:9 mode. */
int wgx_set_frame(unsigned int fb, unsigned int vi_x, float left, float width) {
    wgx_sync(); /* Mission 110 */
    if (fb) {
        if (rmode->fbWidth != 640 || rmode->viWidth != WGX_WIDE_VI_WIDTH) return 0;
        if (fb % 16 || fb < WGX_FRAME_MIN_W || fb > 640) return 0;
        if ((vi_x & 1) || vi_x + fb > VI_MAX_WIDTH_NTSC) return 0;
        if (!isfinite(left) || !isfinite(width) || width <= 0) return 0;
        game_mode = *rmode;
        game_mode.fbWidth = fb;
        game_mode.viWidth = fb;
        game_mode.viXOrigin = vi_x;
        frame_active = 1;
        view_left = left; view_w = width;
    } else {
        frame_active = 0;
        view_left = 0; view_w = logical_w;
    }
    unsigned int w = efb_width();
    GX_SetViewport(0, 0, w, rmode->efbHeight, 0, 1);
    GX_SetScissor(0, 0, w, rmode->efbHeight);
    GX_SetDispCopySrc(0, 0, w, rmode->efbHeight);
    GX_SetDispCopyDst(w, xfb_height);
    load_view();
    if (!console_shown) vi_stale = 1; /* changes with the next presented frame, in one retrace */
    return 1;
}
/* out: [EFB width, VI width, VI origin] of the game frame now in use. */
void wgx_frame_info(unsigned int out[3]) {
    const GXRModeObj *m = frame_active ? &game_mode : rmode;
    out[0] = m->fbWidth; out[1] = m->viWidth; out[2] = m->viXOrigin;
}

int wgx_widescreen(void) {
    return CONF_GetAspectRatio() == CONF_ASPECT_16_9;
}

void wgx_dims(unsigned int *w, unsigned int *h) {
    *w = logical_w;
    *h = rmode->efbHeight;
}

void wgx_reject_kinds(unsigned int out[6]) {
    for (unsigned int i=0;i<6;i++) out[i]=reject_kind[i];
}

/* Mission 21: the video mode actually in use, for reports. Reads only. */
void wgx_video_mode(unsigned int out[8]) {
    out[0] = rmode->viTVMode;
    out[1] = rmode->fbWidth;
    out[2] = rmode->efbHeight;
    out[3] = rmode->xfbHeight;
    out[4] = rmode->viWidth;
    out[5] = rmode->viHeight;
    out[6] = rmode->aa;
    out[7] = rmode->field_rendering;
}

void wgx_info(unsigned int out[6]) {
    out[0] = rmode->fbWidth;
    out[1] = rmode->efbHeight;
    out[2] = rmode->xfbHeight;
    out[3] = xfb_height;
    out[4] = rmode->aa;
    out[5] = FIFO_SIZE;
}

void wgx_flush(const void *p, unsigned int len) {
    /* CPU wrote this buffer (new shape/texture, or BitmapData update, possibly
     * mid-frame during render): push it to RAM, then drop any stale copy the GPU
     * vertex cache / texture cache (TMEM) holds for that address. Both
     * invalidations are FIFO commands, so they are ordered with the draws. */
    diag[4]=4; diag[15]++;
    DCFlushRange((void *)p, len);
    if (m136_gpu_on && ov_job) { m136_inv_skipped++; return; } /* Mission 136 (a): see m136_reinit */
    GX_InvVtxCache();
    GX_InvalidateTexAll();
}

static void load_pos(const float m[6], float z) {
    Mtx mt = {
        {m[0], m[2], 0.0f, m[4]},
        {m[1], m[3], 0.0f, m[5]},
        {0.0f, 0.0f, 1.0f, z},
    };
    GX_LoadPosMtxImm(mt, GX_PNMTX0);
}

/* Mission 51: colour transform of a PREMULTIPLIED texture (pad == 3, device.rs PAD_PREMUL_CT). Stage 0 (set_state)
 * leaves rgb = tex * C1 and a' = texA * A1 + A2 in PREV. Then, per colour channel (the same arithmetic as soft.rs):
 *   + max(add, 0) * texA  (KONST K0, ADD)  |  - max(-add, 0) * texA  (KONST K1, SUB)   (only the stages needed)
 *   C0 = clamp(rgb - a')  (SUB into TEVREG0)  ;  rgb = rgb - C0 = min(rgb, a')  (SUB)
 * Alpha passes through unchanged after stage 0. A, B, C inputs are 8-bit: add is limited to +-255 by the backend. */
static void tev_pass_alpha(u8 st) {
    GX_SetTevAlphaIn(st, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO, GX_CA_APREV);
    GX_SetTevAlphaOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
}
static u8 clamp_u8(int v) { return v < 0 ? 0 : v > 255 ? 255 : (u8)v; }
/* Mission 60: set while a cache is drawn into the EFB for a texture copy (wgx_rtt_begin .. wgx_rtt_end). */
static int rtt_active;
/* Mission 95: see wgx_set_mask_alpha_fix. GX_SetColorUpdate and GX_SetAlphaUpdate are separate PE bits: with only the
 * colour bit off, a mask-stencil draw into the RGBA6 EFB still blended its alpha, so every mask inside a cached object
 * left an opaque, black (cleared colour) area of its shape in the cache texture. */
static int mask_alpha_fix = 1;
/* Mission 95: a premultiplied texel with alpha 0 stays (0,0,0,0) under a positive alpha offset (Ruffle's bitmap shader:
 * transparent texels are not colour-transformed; an uncached object never lights up empty space). Without it a cache
 * texture with an alpha offset showed its whole rectangle. */
static int ct_alpha0_fix = 1;
void wgx_set_mask_alpha_fix(int on) { mask_alpha_fix = (on & 1) ? 1 : 0; ct_alpha0_fix = (on & 2) ? 1 : 0; }
static u32 rtt_renders, rtt_refused;
static u8 tev_stages = 1; /* stages set by the last set_state */
static void premul_ct_stages(const wgx_draw_params *p) {
    GXColor kp = {clamp_u8(p->add[0]), clamp_u8(p->add[1]), clamp_u8(p->add[2]), 0};
    GXColor kn = {clamp_u8(-p->add[0]), clamp_u8(-p->add[1]), clamp_u8(-p->add[2]), 0};
    u8 st = GX_TEVSTAGE1;
    if (ct_alpha0_fix && p->add[3] > 0) {
        /* a' = (TEXA > 0) ? a' : 0; colour passes through (it is 0 there: premultiplied), and min(rgb, a') below keeps it 0. */
        GX_SetTevOrder(st, GX_TEXCOORD0, GX_TEXMAP0, GX_COLORNULL);
        GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_ZERO, GX_CC_ZERO, GX_CC_CPREV);
        GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        GX_SetTevAlphaIn(st, GX_CA_TEXA, GX_CA_ZERO, GX_CA_APREV, GX_CA_ZERO);
        GX_SetTevAlphaOp(st, GX_TEV_COMP_A8_GT, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        st++;
    }
    if (kp.r | kp.g | kp.b) {
        GX_SetTevKColor(GX_KCOLOR0, kp);
        GX_SetTevKColorSel(st, GX_TEV_KCSEL_K0);
        GX_SetTevOrder(st, GX_TEXCOORD0, GX_TEXMAP0, GX_COLORNULL);
        GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_KONST, GX_CC_TEXA, GX_CC_CPREV);
        GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        tev_pass_alpha(st); st++;
    }
    if (kn.r | kn.g | kn.b) {
        GX_SetTevKColor(GX_KCOLOR1, kn);
        GX_SetTevKColorSel(st, GX_TEV_KCSEL_K1);
        GX_SetTevOrder(st, GX_TEXCOORD0, GX_TEXMAP0, GX_COLORNULL);
        GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_KONST, GX_CC_TEXA, GX_CC_CPREV);
        GX_SetTevColorOp(st, GX_TEV_SUB, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        tev_pass_alpha(st); st++;
    }
    GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_APREV, GX_CC_ZERO, GX_CC_ZERO, GX_CC_CPREV);
    GX_SetTevColorOp(st, GX_TEV_SUB, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVREG0);
    tev_pass_alpha(st); st++;
    GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_C0, GX_CC_ZERO, GX_CC_ZERO, GX_CC_CPREV);
    GX_SetTevColorOp(st, GX_TEV_SUB, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    tev_pass_alpha(st); st++;
    GX_SetNumTevStages(st);
    tev_stages = st;
}

/* Mission 60: a straight-alpha draw into a render-to-texture target. The CPU target computes colour
 * (c*a + d*(255-a))/255 and alpha a + da*(255-a)/255; GX blending applies one factor pair to colour and alpha alike,
 * so the colour is premultiplied in TEV (rgb * a, the 8-bit TEV product) and blended ONE / INVSRCALPHA, which gives
 * that alpha equation and the same colour within TEV/blend rounding. */
static void rtt_premultiply_stage(void) {
    u8 st = tev_stages;
    GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_CPREV, GX_CC_APREV, GX_CC_ZERO);
    GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    tev_pass_alpha(st);
    GX_SetNumTevStages(st + 1);
    GX_SetBlendMode(GX_BM_BLEND, GX_BL_ONE, GX_BL_INVSRCALPHA, GX_LO_CLEAR);
}

/* Mission 143 (E1): Flash Invert = dst*(1-a) + (1-dst)*a: a last TEV stage outputs the alpha as the colour, blended
 * INVDSTCLR / INVSRCALPHA ((1-dst)*a + dst*(1-a)); the destination alpha is kept in a render-to-texture target (the
 * same factors would also be applied to it). */
static void invert_stage(void) {
    u8 st = tev_stages;
    GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_ZERO, GX_CC_ZERO, GX_CC_APREV);
    GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    tev_pass_alpha(st);
    GX_SetNumTevStages(st + 1);
    tev_stages = st + 1;
    if (rtt_active) GX_SetAlphaUpdate(GX_FALSE);
}

/* Mission 144 (I1): Flash Difference over the opaque main framebuffer (Da = 1). Ruffle's difference blend reduces to
 *   out = |Cp - a*D| + (1 - a)*D     (Cp premultiplied source colour, a source alpha, D destination colour)
 * The PE adds (1 - a)*D (blend ONE / INVSRCALPHA); TEV computes |Cp - a*D| = clamp(Cp - a*D) + clamp(a*D - Cp) with D
 * read from a copy of the EFB (wgx_m144_diff_backdrop, taken when a Difference group starts) through a second texgen
 * from the vertex position (texture matrix = EFB mapping of the projection x the position matrix). Device blend 10 =
 * straight-alpha colour (shapes: Cp = C*a first), 11 = premultiplied (bitmaps). Not in hardware-AA or render-to-texture
 * targets (the Rust side then falls back to Normal, counted). */
static void *diff_tex;
static u16 diff_w, diff_h, diff_off;
/* backdrops copied, refused (all reasons), Difference draws, refused: render-to-texture, buffer, of the copies: AA */
static u32 wgx_m144_diff_counts[6];
void wgx_m144_diff_stats(u32 out[6]) { for (int i = 0; i < 6; i++) out[i] = wgx_m144_diff_counts[i]; }
/* Hardware AA (Wii default since M41): the frame is drawn twice, top and bottom half, each in an RGB565 multisampled
 * EFB of WGX_AA_EFB_LINES lines whose row 0 is screen line 0 (pass 0) or WGX_AA_OFFSET (pass 1, scissor box offset);
 * Ruffle's commands run once per pass, so a Difference group copies the CURRENT half: 244 EFB lines (>= the 242 drawn,
 * a multiple of 4), the 3 samples of each pixel averaged (AA sample pattern, vertical filter = the current line's taps
 * only: 21+22+21 = 64, as the RTT identity copy), and the backdrop lookup is offset by the pass's first screen line. */
#define WGX_M144_AA_COPY_LINES 244
int wgx_m144_diff_backdrop(void *buf, unsigned int cap) {
    static u8 ident[7] = {0, 0, 21, 22, 21, 0, 0};
    unsigned int w = efb_width(), h = aa_on ? WGX_M144_AA_COPY_LINES : rmode->efbHeight;
    u32 len = GX_GetTexBufferSize(w, h, GX_TF_RGBA8, GX_FALSE, 0);
    if (rtt_active || !buf || ((u32)buf & 31) || cap < len || (w & 3) || (h & 3)) {
        wgx_m144_diff_counts[1]++;
        wgx_m144_diff_counts[rtt_active ? 3 : 4]++;
        diff_tex = NULL;
        return 0;
    }
    DCInvalidateRange(buf, len); /* no CPU cache line may be written back over the GPU's texels later */
    if (aa_on) GX_SetCopyFilter(GX_TRUE, TVNtsc480ProgAa.sample_pattern, GX_TRUE, ident);
    else GX_SetCopyFilter(GX_FALSE, NULL, GX_FALSE, NULL);
    GX_SetTexCopySrc(0, 0, w, h);
    GX_SetTexCopyDst(w, h, GX_TF_RGBA8, GX_FALSE);
    GX_CopyTex(buf, GX_FALSE);
    GX_PixModeSync();
    GX_InvalidateTexAll();
    /* the display copy's filter as wgx_set_aa / wgx_set_aa_preset leave it */
    if (aa_on) GX_SetCopyFilter(GX_TRUE, TVNtsc480ProgAa.sample_pattern, GX_TRUE, aa_preset_filter());
    else GX_SetCopyFilter(rmode->aa, rmode->sample_pattern, GX_TRUE, rmode->vfilter);
    diff_tex = buf;
    diff_w = w;
    diff_h = h;
    diff_off = (aa_on && aa_cur_pass) ? WGX_AA_OFFSET : 0;
    wgx_m144_diff_counts[0]++;
    if (aa_on) wgx_m144_diff_counts[5]++;
    return 1;
}
unsigned int wgx_m144_diff_bytes(void) {
    return GX_GetTexBufferSize(efb_width(), rmode->efbHeight, GX_TF_RGBA8, GX_FALSE, 0);
}
static void difference_stages(const wgx_draw_params *p) {
    u8 st = tev_stages;
    static GXTexObj bd;
    GX_InitTexObj(&bd, diff_tex, diff_w, diff_h, GX_TF_RGBA8, GX_CLAMP, GX_CLAMP, GX_FALSE);
    GX_InitTexObjFilterMode(&bd, GX_NEAR, GX_NEAR);
    GX_LoadTexObj(&bd, GX_TEXMAP7);
    /* backdrop texgen: u = (X - view_left) / view_w, v = (Y - first screen line of the copy) / copy lines, (X, Y) =
     * position matrix x vertex (screen space) */
    Mtx tm = {
        {p->m[0] / view_w, p->m[2] / view_w, 0.0f, (p->m[4] - view_left) / view_w},
        {p->m[1] / diff_h, p->m[3] / diff_h, 0.0f, (p->m[5] - (f32)diff_off) / diff_h},
        {0.0f, 0.0f, 1.0f, 0.0f},
    };
    GX_LoadTexMtxImm(tm, GX_TEXMTX1, GX_MTX2x4);
    GX_SetNumTexGens(p->tex ? 2 : 1);
    u8 tc = p->tex ? GX_TEXCOORD1 : GX_TEXCOORD0;
    GX_SetTexCoordGen(tc, GX_TG_MTX2x4, GX_TG_POS, GX_TEXMTX1);
    if (p->blend == 10) { /* straight colour: Cp = C * a */
        GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
        GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_CPREV, GX_CC_APREV, GX_CC_ZERO);
        GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        tev_pass_alpha(st);
        st++;
    }
    /* REG0 = clamp(Cp - a*D) */
    GX_SetTevOrder(st, tc, GX_TEXMAP7, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_TEXC, GX_CC_APREV, GX_CC_CPREV);
    GX_SetTevColorOp(st, GX_TEV_SUB, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVREG0);
    tev_pass_alpha(st);
    st++;
    /* REG1 = a*D */
    GX_SetTevOrder(st, tc, GX_TEXMAP7, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_TEXC, GX_CC_APREV, GX_CC_ZERO);
    GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVREG1);
    tev_pass_alpha(st);
    st++;
    /* PREV = clamp(a*D - Cp) */
    GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_CPREV, GX_CC_ONE, GX_CC_C1);
    GX_SetTevColorOp(st, GX_TEV_SUB, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    tev_pass_alpha(st);
    st++;
    /* PREV = PREV + REG0 = |Cp - a*D| */
    GX_SetTevOrder(st, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
    GX_SetTevColorIn(st, GX_CC_CPREV, GX_CC_ZERO, GX_CC_ZERO, GX_CC_C0);
    GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    tev_pass_alpha(st);
    st++;
    GX_SetNumTevStages(st);
    tev_stages = st;
    wgx_m144_diff_counts[2]++;
}

static void set_state(const wgx_draw_params *p) {
    float z = zlevel_to_z(p->zlevel);
    load_pos(p->m, z);

    switch (p->zmode) {
    case 1: GX_SetZMode(GX_TRUE, GX_ALWAYS, GX_TRUE); break;  /* write mask level */
    case 2: GX_SetZMode(GX_TRUE, GX_EQUAL, GX_FALSE); break;  /* inside mask */
    default: GX_SetZMode(GX_FALSE, GX_ALWAYS, GX_FALSE); break;
    }
    GX_SetColorUpdate(p->color_write ? GX_TRUE : GX_FALSE);
    if (rtt_active) GX_SetAlphaUpdate((p->color_write || !mask_alpha_fix) ? GX_TRUE : GX_FALSE);

    /* Mission 144 (I1): no backdrop (refused): Difference draws as Normal / Premultiplied */
    u8 blend = p->blend;
    if ((blend == 10 || blend == 11) && !diff_tex) blend = blend == 11 ? 1 : 0;
    switch (blend) {
    case 1: GX_SetBlendMode(GX_BM_BLEND, GX_BL_ONE, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
    case 2: GX_SetBlendMode(GX_BM_BLEND, GX_BL_SRCALPHA, GX_BL_ONE, GX_LO_CLEAR); break;
    case 3: GX_SetBlendMode(GX_BM_BLEND, GX_BL_DSTCLR, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
    case 4: GX_SetBlendMode(GX_BM_BLEND, GX_BL_INVDSTCLR, GX_BL_ONE, GX_LO_CLEAR); break;
    case 5: GX_SetBlendMode(GX_BM_SUBTRACT, GX_BL_ONE, GX_BL_ONE, GX_LO_CLEAR); break;
    case 6: GX_SetBlendMode(GX_BM_BLEND, GX_BL_ONE, GX_BL_ONE, GX_LO_CLEAR); break;
    case 9: GX_SetBlendMode(GX_BM_BLEND, GX_BL_INVDSTCLR, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break; /* M143 Invert (device.rs blend::INVERT; 7 = internal "no mode") */
    case 10: case 11: GX_SetBlendMode(GX_BM_BLEND, GX_BL_ONE, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break; /* M144 Difference */
    default: GX_SetBlendMode(GX_BM_BLEND, GX_BL_SRCALPHA, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
    }

    GXColorS10 mul = {p->mul[0], p->mul[1], p->mul[2], p->mul[3]};
    GXColorS10 add = {p->add[0], p->add[1], p->add[2], p->add[3]};
    GX_SetTevColorS10(GX_TEVREG1, mul);
    GX_SetTevColorS10(GX_TEVREG2, add);

    if (p->tex) {
        static GXTexObj tex;
        GX_InitTexObj(&tex, (void *)p->tex, p->tex_w, p->tex_h, GX_TF_RGBA8, p->wrap_s, p->wrap_t, GX_FALSE);
        GX_InitTexObjFilterMode(&tex, p->linear ? GX_LINEAR : GX_NEAR, p->linear ? GX_LINEAR : GX_NEAR);
        GX_LoadTexObj(&tex, GX_TEXMAP0);
        Mtx tm = {
            {p->tm[0], p->tm[1], 0.0f, p->tm[2]},
            {p->tm[3], p->tm[4], 0.0f, p->tm[5]},
            {0.0f, 0.0f, 1.0f, 0.0f},
        };
        GX_LoadTexMtxImm(tm, GX_TEXMTX0, GX_MTX2x4);
        GX_SetNumTexGens(1);
        GX_SetTexCoordGen(GX_TEXCOORD0, GX_TG_MTX2x4, GX_TG_POS, GX_TEXMTX0);
        GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORD0, GX_TEXMAP0, GX_COLOR0A0);
        GX_SetTevColorIn(GX_TEVSTAGE0, GX_CC_ZERO, GX_CC_TEXC, GX_CC_C1, GX_CC_C2);
        GX_SetTevAlphaIn(GX_TEVSTAGE0, GX_CA_ZERO, GX_CA_TEXA, GX_CA_A1, GX_CA_A2);
    } else {
        GX_SetNumTexGens(0);
        GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR0A0);
        GX_SetTevColorIn(GX_TEVSTAGE0, GX_CC_ZERO, GX_CC_RASC, GX_CC_C1, GX_CC_C2);
        GX_SetTevAlphaIn(GX_TEVSTAGE0, GX_CA_ZERO, GX_CA_RASA, GX_CA_A1, GX_CA_A2);
    }
    GX_SetTevColorOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    GX_SetTevAlphaOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    if (p->tex && p->pad == 3) premul_ct_stages(p);
    else { GX_SetNumTevStages(1); tev_stages = 1; }
    if (rtt_active && p->blend == 0) rtt_premultiply_stage();
    if (p->blend == 9) invert_stage();
    if (blend == 10 || blend == 11) difference_stages(p);
}

static u8 gx_prim(unsigned char prim) {
    return prim == 1 ? GX_LINES : prim == 2 ? GX_LINESTRIP : GX_TRIANGLES;
}

/* Mission 111 (m111-fifo32-off.txt): each index is sent as one 32-bit FIFO write (position index in the high half,
 * colour index in the low half: the same index, so the same bytes in the same order as GX_Position1x16 followed by
 * GX_Color1x16) instead of two 16-bit writes. */
static int m111_fifo32 = 1;
void wgx_set_m111(int fifo32) { m111_fifo32 = fifo32 != 0; }
int wgx_m111_fifo32(void) { return m111_fifo32; }

/* Mission 144 (F2): one indexed draw body for both vertex layouts: positions at `pos` (stride `ps`), colours at `clr`
 * (stride `cs`; 0 = one colour for every vertex: the CP reads the same 4 bytes for each index). Same FIFO words. */
static void draw_indexed_arrays(const wgx_draw_params *p, const void *pos, u8 ps, const void *clr, u8 cs, const unsigned short *idx, unsigned int nidx, unsigned int nverts) {
    if (m137_skip) return; /* Mission 137 (D3) */
    wgx_stage = 1;
    record_draw(p, nverts, nidx, 1);
    if (!valid_params(p)) { diag[11]++; return; }
    if (nverts>65536 || ((u32)pos&31) ||
        (p->prim==0 && nidx%3) || (p->prim==1 && nidx%2)) { reject_kind[4]++; diag[11]++; return; }
    /* Validate before emitting a primitive header: an early exit inside a GX
     * primitive would desynchronise the FIFO. Indices remain CPU reads. */
    for (u32 i=0;i<nidx;i++) {
        if (idx[i]>=nverts) { reject_kind[5]++; diag[11]++; return; }
        if (idx[i]>diag[12]) diag[12]=idx[i];
    }
    set_state(p);
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_INDEX16);
    GX_SetVtxDesc(GX_VA_CLR0, GX_INDEX16);
    GX_SetArray(GX_VA_POS, (void *)pos, ps);
    GX_SetArray(GX_VA_CLR0, (void *)clr, cs);
    u8 prim = gx_prim(p->prim);
    /* GX_Begin takes a u16 count: submit in chunks that keep whole primitives. */
    const unsigned int max = (prim == GX_TRIANGLES) ? 65532 : (prim == GX_LINES ? 65534 : 65535);
    unsigned int off = 0;
    while (off < nidx) {
        unsigned int n = nidx - off;
        if (n > max) n = max;
        if (n>diag[3]) diag[3]=n;
        trace[(diag[1]-1)%TRACE_N][7]++;
        diag[4]=5;
        GX_Begin(prim, GX_VTXFMT0, (u16)n);
        if (m111_fifo32) {
            const unsigned short *s = idx + off;
            for (unsigned int i = 0; i < n; i++) {
                u32 v = s[i];
                wgPipe->U32 = (v << 16) | v;
            }
        } else {
            for (unsigned int i = 0; i < n; i++) {
                GX_Position1x16(idx[off + i]);
                GX_Color1x16(idx[off + i]);
            }
        }
        GX_End();
        if (prim == GX_LINESTRIP && off + n < nidx) n--; /* continue the strip */
        off += n;
    }
    diag[5]=diag[1];
}

void wgx_draw_indexed(const wgx_draw_params *p, const wgx_vertex *verts, const unsigned short *idx, unsigned int nidx, unsigned int nverts) {
    draw_indexed_arrays(p, verts, sizeof(wgx_vertex), (const u8 *)verts + 8, sizeof(wgx_vertex), idx, nidx, nverts);
}

/* Mission 146 (G): the same draw through a display list holding exactly the index words and primitive headers
 * draw_indexed_arrays would write (device.rs dl::build, validated there: indices < nverts, whole primitives). The state,
 * vertex descriptor and arrays are set exactly as there; GX_CallDispList (which also flushes libogc's dirty state, as
 * GX_Begin does) makes the command processor read the list from memory. */
void wgx_draw_indexed_dl(const wgx_draw_params *p, const unsigned char *verts, int uni, const unsigned char *list, unsigned int bytes, unsigned int nidx, unsigned int nverts) {
    if (m137_skip) return; /* Mission 137 (D3) */
    wgx_stage = 1;
    record_draw(p, nverts, nidx, 1);
    if (!valid_params(p)) { diag[11]++; return; }
    if (nverts>65536 || ((u32)verts&31) || ((u32)list&31) || (bytes&31) || bytes == 0) { reject_kind[4]++; diag[11]++; return; }
    set_state(p);
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_INDEX16);
    GX_SetVtxDesc(GX_VA_CLR0, GX_INDEX16);
    if (uni) {
        GX_SetArray(GX_VA_POS, (void *)verts, 8);
        GX_SetArray(GX_VA_CLR0, (void *)(verts + nverts * 8), 0);
    } else {
        GX_SetArray(GX_VA_POS, (void *)verts, sizeof(wgx_vertex));
        GX_SetArray(GX_VA_CLR0, (void *)(verts + 8), sizeof(wgx_vertex));
    }
    trace[(diag[1]-1)%TRACE_N][7]++;
    diag[4]=5;
    GX_CallDispList((void *)list, bytes);
    diag[5]=diag[1];
}

void wgx_dl_flush(const void *p, unsigned int len) {
    DCFlushRange((void *)p, len);
}

/* Mission 144 (F2): compact layout: nverts positions (2 x f32 = 8 B), then the one RGBA8 colour of every vertex. */
void wgx_draw_indexed_uni(const wgx_draw_params *p, const unsigned char *verts, const unsigned short *idx, unsigned int nidx, unsigned int nverts) {
    draw_indexed_arrays(p, verts, 8, verts + (u32)nverts * 8, 0, idx, nidx, nverts);
}

void wgx_draw_direct(const wgx_draw_params *p, const wgx_vertex *v, unsigned int n) {
    if (m137_skip) return; /* Mission 137 (D3) */
    wgx_stage = 1;
    record_draw(p,n,n,2);
    if (n == 0) return;
    if (!valid_params(p)) { diag[11]++; return; }
    if (n > 65535 || (p->prim==0 && n%3) || (p->prim==1 && n%2)) { reject_kind[4]++; diag[11]++; return; }
    for (u32 i=0;i<n;i++) if (!isfinite(v[i].x) || !isfinite(v[i].y)) { reject_kind[5]++; diag[11]++; return; }
    if(n>diag[3]) diag[3]=n;
    set_state(p);
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    GX_Begin(gx_prim(p->prim), GX_VTXFMT0, (u16)n);
    for (unsigned int i = 0; i < n; i++) {
        GX_Position2f32(v[i].x, v[i].y);
        GX_Color4u8(v[i].rgba[0], v[i].rgba[1], v[i].rgba[2], v[i].rgba[3]);
    }
    GX_End();
    diag[5]=diag[1];
}

/* Mission 118: Stage3D on the GPU. The vertices are already shaded, clipped and in back-buffer pixels (s3d.rs /
 * s3dgx.rs); here only state, TEV and the primitives. Vertex format 1 (format 0 stays the 2D one): position XYZ,
 * normal XYZ = projective texture coordinates (texgen MTX3x4 from the normal: s/q, t/q per pixel), two colours.
 * TEV, recipe 1:  stage 0  tex * c0           stage 1  + c1                       (8-bit TEV arithmetic)
 *     with kil:   stage 2  a = max(a, 1)      stage 3  a = (texA vs kref) ? a : 0  + alpha compare a > 0, z after TEV
 * so a discarded pixel writes neither colour nor depth, and a kept one with alpha 0 keeps alpha 1/255. */
static int s3d_on;
static float s3d_m[6];
static unsigned int s3d_w, s3d_h;
static u32 s3d_counts[4]; /* draws, triangles, refused, outside a frame */
void wgx_s3d_counts(unsigned int out[4]) { for (int i = 0; i < 4; i++) out[i] = s3d_counts[i]; }

static void s3d_color_stage(void) {
    GX_SetNumTexGens(0);
    GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR0A0);
    GX_SetTevColorIn(GX_TEVSTAGE0, GX_CC_ZERO, GX_CC_ZERO, GX_CC_ZERO, GX_CC_RASC);
    GX_SetTevAlphaIn(GX_TEVSTAGE0, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO, GX_CA_RASA);
    GX_SetTevColorOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    GX_SetTevAlphaOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    GX_SetNumTevStages(1);
    tev_stages = 1;
    GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
    GX_SetZCompLoc(GX_TRUE);
}

static void s3d_pass_color(u8 st) {
    GX_SetTevColorIn(st, GX_CC_ZERO, GX_CC_ZERO, GX_CC_ZERO, GX_CC_CPREV);
    GX_SetTevColorOp(st, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
}

static void s3d_tev(const wgx_p3d *p) {
    if (p->recipe == 0) { s3d_color_stage(); return; }
    static GXTexObj tex;
    /* Mission 119 (G3): the texture's own GX format */
    static const u8 s3d_fmts[4] = { GX_TF_RGBA8, GX_TF_CMPR, GX_TF_IA8, GX_TF_RGB5A3 };
    GX_InitTexObj(&tex, (void *)p->tex, p->tex_w, p->tex_h, s3d_fmts[p->tex_fmt & 3], p->wrap_s ? GX_REPEAT : GX_CLAMP, p->wrap_t ? GX_REPEAT : GX_CLAMP, GX_FALSE);
    GX_InitTexObjFilterMode(&tex, p->linear ? GX_LINEAR : GX_NEAR, p->linear ? GX_LINEAR : GX_NEAR);
    GX_LoadTexObj(&tex, GX_TEXMAP0);
    GX_SetNumTexGens(1);
    GX_SetTexCoordGen(GX_TEXCOORD0, GX_TG_MTX3x4, GX_TG_NRM, GX_IDENTITY);
    /* stage 0: tex * c0 */
    GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORD0, GX_TEXMAP0, GX_COLOR0A0);
    GX_SetTevColorIn(GX_TEVSTAGE0, GX_CC_ZERO, GX_CC_TEXC, GX_CC_RASC, GX_CC_ZERO);
    GX_SetTevAlphaIn(GX_TEVSTAGE0, GX_CA_ZERO, GX_CA_TEXA, GX_CA_RASA, GX_CA_ZERO);
    GX_SetTevColorOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    GX_SetTevAlphaOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    /* stage 1: + c1 */
    GX_SetTevOrder(GX_TEVSTAGE1, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR1A1);
    GX_SetTevColorIn(GX_TEVSTAGE1, GX_CC_RASC, GX_CC_ZERO, GX_CC_ZERO, GX_CC_CPREV);
    GX_SetTevAlphaIn(GX_TEVSTAGE1, GX_CA_RASA, GX_CA_ZERO, GX_CA_ZERO, GX_CA_APREV);
    GX_SetTevColorOp(GX_TEVSTAGE1, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    GX_SetTevAlphaOp(GX_TEVSTAGE1, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
    if (p->kil == 1 || p->kil == 2) {
        GXColor k0 = {0, 0, 0, 1};
        GXColor k1 = {0, 0, 0, (u8)(p->kil == 1 ? p->kref - 1 : p->kref + 1)};
        GX_SetTevKColor(GX_KCOLOR0, k0);
        GX_SetTevKColor(GX_KCOLOR1, k1);
        /* stage 2: a = a + (1 > a ? 1 : 0) = max(a, 1) */
        GX_SetTevOrder(GX_TEVSTAGE2, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
        GX_SetTevKAlphaSel(GX_TEVSTAGE2, GX_TEV_KASEL_K0_A);
        s3d_pass_color(GX_TEVSTAGE2);
        GX_SetTevAlphaIn(GX_TEVSTAGE2, GX_CA_KONST, GX_CA_APREV, GX_CA_KONST, GX_CA_APREV);
        GX_SetTevAlphaOp(GX_TEVSTAGE2, GX_TEV_COMP_A8_GT, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        /* stage 3: keep (texA > kref - 1, or kref + 1 > texA) ? a : 0 */
        GX_SetTevOrder(GX_TEVSTAGE3, GX_TEXCOORD0, GX_TEXMAP0, GX_COLORNULL);
        GX_SetTevKAlphaSel(GX_TEVSTAGE3, GX_TEV_KASEL_K1_A);
        s3d_pass_color(GX_TEVSTAGE3);
        if (p->kil == 1) GX_SetTevAlphaIn(GX_TEVSTAGE3, GX_CA_TEXA, GX_CA_KONST, GX_CA_APREV, GX_CA_ZERO);
        else GX_SetTevAlphaIn(GX_TEVSTAGE3, GX_CA_KONST, GX_CA_TEXA, GX_CA_APREV, GX_CA_ZERO);
        GX_SetTevAlphaOp(GX_TEVSTAGE3, GX_TEV_COMP_A8_GT, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
        GX_SetNumTevStages(4);
        tev_stages = 4;
        GX_SetAlphaCompare(GX_GREATER, 0, GX_AOP_AND, GX_ALWAYS, 0);
        GX_SetZCompLoc(GX_FALSE);
    } else {
        GX_SetNumTevStages(2);
        tev_stages = 2;
        GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
        GX_SetZCompLoc(GX_TRUE);
    }
}

void wgx_s3d_begin(const float m[6], unsigned int w, unsigned int h) {
    s3d_on = 0;
    if (rtt_active || !w || !h) { s3d_counts[3]++; return; }
    for (int i = 0; i < 6; i++) if (!isfinite(m[i])) { s3d_counts[2]++; return; }
    s3d_on = 1;
    memcpy(s3d_m, m, sizeof(s3d_m));
    s3d_w = w;
    s3d_h = h;
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_POS, GX_POS_XYZ, GX_F32, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_NRM, GX_NRM_XYZ, GX_F32, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_CLR0, GX_CLR_RGBA, GX_RGBA8, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_CLR1, GX_CLR_RGBA, GX_RGBA8, 0);
    GX_SetNumChans(2);
    GX_SetChanCtrl(GX_COLOR1A1, GX_DISABLE, GX_SRC_REG, GX_SRC_VTX, 0, GX_DF_NONE, GX_AF_NONE);
}

void wgx_s3d_clear(const unsigned char rgba[4], int color, int depth_on, float z) {
    if (!s3d_on || !isfinite(z)) return;
    load_pos(s3d_m, 0.0f);
    if (depth_on) GX_SetZMode(GX_TRUE, GX_ALWAYS, GX_TRUE);
    else GX_SetZMode(GX_FALSE, GX_ALWAYS, GX_FALSE);
    GX_SetColorUpdate(color ? GX_TRUE : GX_FALSE);
    GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR);
    s3d_color_stage();
    float w = (float)s3d_w, h = (float)s3d_h;
    float xs[6] = {0, w, w, 0, w, 0}, ys[6] = {0, 0, h, 0, h, h};
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    GX_Begin(GX_TRIANGLES, GX_VTXFMT1, 6);
    for (int i = 0; i < 6; i++) {
        GX_Position3f32(xs[i], ys[i], z);
        GX_Color4u8(rgba[0], rgba[1], rgba[2], 255);
    }
    GX_End();
}

void wgx_s3d_draw(const wgx_p3d *p, const wgx_v3d *v, unsigned int n) {
    if (m137_skip) return; /* Mission 137 (D3) */
    if (!s3d_on) { s3d_counts[3]++; return; }
    if (!n) return;
    if (n % 3 || ((u32)v & 3)) { s3d_counts[2]++; return; }
    for (int i = 0; i < 6; i++) if (!isfinite(p->m[i])) { s3d_counts[2]++; return; }
    if (p->recipe == 1 && !(p->tex && ((u32)p->tex & 31) == 0 && p->tex_w > 0 && p->tex_w <= 1024 && p->tex_h > 0 && p->tex_h <= 1024)) { s3d_counts[2]++; return; }
    if (p->recipe > 1 || p->kil > 2 || p->zfunc > 7 || p->bsrc > 7 || p->bdst > 7 || p->tex_fmt > 3) { s3d_counts[2]++; return; }
    /* Validate everything before the first GX_Begin: an early exit inside a primitive would desynchronise the FIFO. */
    for (u32 i = 0; i < n; i++) {
        const wgx_v3d *a = &v[i];
        if (!isfinite(a->x) || !isfinite(a->y) || !isfinite(a->z) || !isfinite(a->s) || !isfinite(a->t) || !isfinite(a->q)) { s3d_counts[2]++; return; }
    }
    load_pos(p->m, 0.0f);
    if (p->ztest) GX_SetZMode(GX_TRUE, p->zfunc, p->zwrite ? GX_TRUE : GX_FALSE);
    else GX_SetZMode(GX_FALSE, GX_ALWAYS, GX_FALSE);
    GX_SetColorUpdate(p->cmask ? GX_TRUE : GX_FALSE);
    GX_SetBlendMode(GX_BM_BLEND, p->bsrc, p->bdst, GX_LO_CLEAR);
    s3d_tev(p);
    int tex = p->recipe == 1;
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    if (tex) GX_SetVtxDesc(GX_VA_NRM, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    if (tex) GX_SetVtxDesc(GX_VA_CLR1, GX_DIRECT);
    u32 done = 0;
    while (done < n) {
        u32 k = n - done;
        if (k > 65532) k = 65532; /* a multiple of 3 that fits GX_Begin's u16 */
        GX_Begin(GX_TRIANGLES, GX_VTXFMT1, (u16)k);
        for (u32 i = done; i < done + k; i++) {
            const wgx_v3d *a = &v[i];
            GX_Position3f32(a->x, a->y, a->z);
            if (tex) GX_Normal3f32(a->s, a->t, a->q);
            GX_Color4u8(a->c0[0], a->c0[1], a->c0[2], a->c0[3]);
            if (tex) GX_Color4u8(a->c1[0], a->c1[1], a->c1[2], a->c1[3]);
        }
        GX_End();
        done += k;
    }
    s3d_counts[0]++;
    s3d_counts[1] += n / 3;
}

void wgx_s3d_end(void) {
    if (!s3d_on) return;
    s3d_on = 0;
    GX_SetNumChans(1);
    GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
    GX_SetZCompLoc(GX_TRUE);
    /* depth back to mask level 0 over the whole view (as clear_efb leaves it), colour untouched */
    wgx_draw_params q;
    memset(&q, 0, sizeof(q));
    q.m[0] = 1.0f;
    q.m[3] = 1.0f;
    q.mul[0] = q.mul[1] = q.mul[2] = q.mul[3] = 255;
    q.zmode = 1;
    q.color_write = 0;
    set_state(&q);
    GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR);
    float l = view_left, r = view_left + view_w, b = rmode->efbHeight;
    float xs[6] = {l, r, r, l, r, l}, ys[6] = {0, 0, b, 0, b, b};
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    GX_Begin(GX_TRIANGLES, GX_VTXFMT0, 6);
    for (int i = 0; i < 6; i++) {
        GX_Position2f32(xs[i], ys[i]);
        GX_Color4u8(0, 0, 0, 255);
    }
    GX_End();
    GX_SetColorUpdate(GX_TRUE);
}

static void clear_efb(const unsigned char clear[4]) {
    /* Clear colour and reset the depth "stencil" to level 0 with one quad. */
    wgx_draw_params p;
    memset(&p, 0, sizeof(p));
    p.m[0] = 1.0f;
    p.m[3] = 1.0f;
    p.mul[0] = p.mul[1] = p.mul[2] = p.mul[3] = 255;
    p.blend = 7; /* not a defined mode -> handled below */
    p.zmode = 1;
    p.color_write = 1;
    set_state(&p);
    GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR);
    wgx_vertex q[6];
    float l = view_left, w = view_left + view_w, h = rmode->efbHeight;
    float xs[6] = {l, w, w, l, w, l}, ys[6] = {0, 0, h, 0, h, h};
    for (int i = 0; i < 6; i++) {
        q[i].x = xs[i];
        q[i].y = ys[i];
        q[i].rgba[0] = clear[0];
        q[i].rgba[1] = clear[1];
        q[i].rgba[2] = clear[2];
        q[i].rgba[3] = 255;
    }
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    GX_Begin(GX_TRIANGLES, GX_VTXFMT0, 6);
    for (int i = 0; i < 6; i++) {
        GX_Position2f32(q[i].x, q[i].y);
        GX_Color4u8(q[i].rgba[0], q[i].rgba[1], q[i].rgba[2], q[i].rgba[3]);
    }
    GX_End();
}

/* Mission 60: render to texture (see wiigx.h). The EFB is free here: the previous frame ended with its display copy
 * and a GPU wait, and the next one has not begun. GX_PF_RGBA6_Z24 is the EFB format with destination alpha (6 bits
 * per channel) and keeps 24-bit depth for the mask levels. Sizes are rounded up to even numbers for the copy
 * rectangle; that never changes the texture's tile count, so the copy fills exactly the cache texture's tiles. */
#define WGX_RTT_MAX_W 640
#define WGX_RTT_MAX_H 528
int wgx_rtt_begin(unsigned int x0, unsigned int y0, unsigned int w, unsigned int h, const unsigned char clear[4]) {
    wgx_sync(); /* Mission 110 */
    unsigned int w2 = (w + 1) & ~1u, h2 = (h + 1) & ~1u;
    if (!w || !h || w2 > WGX_RTT_MAX_W || h2 > WGX_RTT_MAX_H || (x0 & 3) || (y0 & 3) || x0 > 1024 || y0 > 1024 || rtt_active || !clear) {
        rtt_refused++;
        return 0;
    }
    rtt_active = 1;
    GX_SetPixelFmt(GX_PF_RGBA6_Z24, GX_ZC_LINEAR);
    /* Identity copy: centre samples, and only the current line's taps (21+22+21 = 64) in the vertical filter. */
    GX_SetCopyFilter(GX_FALSE, NULL, GX_FALSE, NULL);
    GX_SetAlphaUpdate(GX_TRUE);
    GX_SetViewport(0, 0, w2, h2, 0, 1);
    GX_SetScissorBoxOffset(0, 0);
    GX_SetScissor(0, 0, w2, h2);
    Mtx44 proj;
    /* The region's cache pixels map 1:1 onto the EFB origin. */
    guOrtho(proj, y0, y0 + h2, x0, x0 + w2, 0, 1024);
    GX_LoadProjectionMtx(proj, GX_ORTHOGRAPHIC);
    /* Arrays/textures may have been rewritten since the last frame (as in wgx_begin_frame). */
    GX_InvVtxCache();
    GX_InvalidateTexAll();
    /* Clear colour, alpha and the depth "stencil" (level 0) with one unblended quad. */
    wgx_draw_params p;
    memset(&p, 0, sizeof(p));
    p.m[0] = 1.0f;
    p.m[3] = 1.0f;
    p.mul[0] = p.mul[1] = p.mul[2] = p.mul[3] = 255;
    p.blend = 7;
    p.zmode = 1;
    p.color_write = 1;
    set_state(&p);
    GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR);
    float l = x0, r = x0 + w2, t = y0, b = y0 + h2;
    float xs[6] = {l, r, r, l, r, l}, ys[6] = {t, t, b, t, b, b};
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    GX_Begin(GX_TRIANGLES, GX_VTXFMT0, 6);
    for (int i = 0; i < 6; i++) {
        GX_Position2f32(xs[i], ys[i]);
        GX_Color4u8(clear[0], clear[1], clear[2], clear[3]);
    }
    GX_End();
    return 1;
}

void wgx_rtt_end(void *dst, unsigned int tex_w, unsigned int tex_h, unsigned int x0, unsigned int y0, unsigned int w, unsigned int h) {
    if (!rtt_active) return;
    unsigned int w2 = (w + 1) & ~1u, h2 = (h + 1) & ~1u;
    /* GX RGBA8 texels: rows of 4x4 blocks (64 bytes each), block rows tile_row bytes apart. The region's rows start at
     * block row y0/4; inside a block row, the blocks of x0..x0+w are one contiguous range starting at block x0/4. */
    u32 tile_row = ((tex_w + 3) / 4) * 64;
    u8 *base = (u8 *)dst + (y0 / 4) * tile_row;
    u32 len = ((h2 + 3) / 4) * tile_row;
    /* Only the last region of a row/column may have a size that is not a multiple of 4 (its padding blocks are the
     * texture's own padding). Anything else would write over a neighbouring region, so nothing is copied. */
    int ok = dst && !((u32)dst & 31) && !(x0 & 3) && !(y0 & 3) && x0 + w <= tex_w && y0 + h <= tex_h
             && (x0 + w == tex_w || !(w & 3)) && (y0 + h == tex_h || !(h & 3));
    if (ok) {
        /* No CPU cache line may be written back over the GPU's texels later. */
        DCInvalidateRange(base, len);
        if (x0 == 0 && w == tex_w) {
            /* Full width: the destination rows are contiguous, one copy. */
            GX_SetTexCopySrc(0, 0, w2, h2);
            GX_SetTexCopyDst(w2, h2, GX_TF_RGBA8, GX_FALSE);
            GX_CopyTex(base, GX_FALSE);
        } else {
            /* Part of the width: one copy per block row (4 EFB lines), each into its contiguous block range. */
            for (unsigned int y = 0; y < h; y += 4) {
                unsigned int sh = h - y < 4 ? ((h - y + 1) & ~1u) : 4;
                GX_SetTexCopySrc(0, y, w2, sh);
                GX_SetTexCopyDst(w2, sh, GX_TF_RGBA8, GX_FALSE);
                GX_CopyTex(base + (y / 4) * tile_row + (x0 / 4) * 64, GX_FALSE);
            }
        }
        GX_PixModeSync();
    } else {
        rtt_refused++;
    }
    /* The texels are in RAM when the GPU has finished; then drop any stale CPU or texture-cache copy. */
    completion(3);
    if (ok) DCInvalidateRange(base, len);
    GX_InvalidateTexAll();
    rtt_active = 0;
    rtt_renders++;
    /* Restore the frame state (as wgx_set_aa leaves it; wgx_begin_frame sets the viewport and the AA pass). */
    GX_SetAlphaUpdate(GX_FALSE);
    unsigned int ew = efb_width();
    if (aa_on) {
        GX_SetPixelFmt(GX_PF_RGB565_Z16, GX_ZC_LINEAR);
        GX_SetCopyFilter(GX_TRUE, TVNtsc480ProgAa.sample_pattern, GX_TRUE, aa_preset_filter());
    } else {
        GX_SetPixelFmt(GX_PF_RGB8_Z24, GX_ZC_LINEAR);
        GX_SetCopyFilter(rmode->aa, rmode->sample_pattern, GX_TRUE, rmode->vfilter);
    }
    GX_SetViewport(0, 0, ew, rmode->efbHeight, 0, 1);
    GX_SetScissorBoxOffset(0, 0);
    GX_SetScissor(0, 0, ew, rmode->efbHeight);
    load_view();
}
void wgx_rtt_counts(unsigned int out[2]) { out[0] = rtt_renders; out[1] = rtt_refused; }

/* Mission 126 (B): Stage3D render-to-texture on the GPU. Between frames only (as wgx_rtt_begin; the Stage3D commands
 * run in the Flash tick, before the frame's begin). The EFB is GX_PF_RGB8_Z24, the frame's own format: 8 bits per
 * colour channel and no destination alpha. The Rust side (s3d.rs, M126 gxrtt) only starts a session when the target is
 * provably opaque afterwards (cleared to alpha 1, every draw keeps alpha 1), so the copy's alpha 255 is exact.
 * begin: view = the target's w x h pixels at the EFB origin (y down, as the back-buffer pixels of wgx_s3d_draw), the
 * Stage3D vertex formats, the clear colour as one unblended quad. Draws: wgx_s3d_draw with the identity matrix.
 * end: one GX_CopyTex of the whole target into its RGBA8 tiles (w, h multiples of 4: every tile byte is a texel), GPU
 * completion, caches invalidated, the frame state restored (as wgx_rtt_end). */
static u32 s3drtt_counts[4]; /* sessions, refused begins, copies, refused copies */
/* Mission 126 (B5 diagnostics): EFB pixels read by the CPU just before the last copy (GXColor RGBA) at (0,0), (w/4,h/4),
 * (w/2,h/2), (3w/4,3h/4), and the clear colour the last session started with; peeks only while s3drtt_diag is set. */
static u32 s3drtt_peek[8]; /* [5], [6]: (1,1) and (w/2,h/2) right after the clear; [7] = 1 when the M60-style clear ran */
static int s3drtt_diag; /* bit 0: peeks; bit 1: M60-style clear (set_state quad) instead of the Stage3D clear quad */
void wgx_s3drtt_set_diag(int on) { s3drtt_diag = on; }
void wgx_s3drtt_peek(unsigned int out[8]) { for (int i = 0; i < 8; i++) out[i] = s3drtt_peek[i]; }
int wgx_s3drtt_begin(unsigned int w, unsigned int h, const unsigned char clear[4]) {
    if (!w || !h || (w & 3) || (h & 3) || w > WGX_RTT_MAX_W || h > WGX_RTT_MAX_H || rtt_active || s3d_on || wgx_stage != 0 || !clear) {
        s3drtt_counts[1]++;
        return 0;
    }
    wgx_sync(); /* Mission 110: no frame in flight while the EFB holds the target */
    rtt_active = 1;
    GX_SetPixelFmt(GX_PF_RGB8_Z24, GX_ZC_LINEAR);
    GX_SetCopyFilter(GX_FALSE, NULL, GX_FALSE, NULL);
    GX_SetViewport(0, 0, w, h, 0, 1);
    GX_SetScissorBoxOffset(0, 0);
    GX_SetScissor(0, 0, w, h);
    Mtx44 proj;
    guOrtho(proj, 0, h, 0, w, 0, 1024);
    GX_LoadProjectionMtx(proj, GX_ORTHOGRAPHIC);
    GX_InvVtxCache();
    GX_InvalidateTexAll();
    /* the Stage3D vertex formats and channels (wgx_s3d_begin), identity position matrix */
    static const float id[6] = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
    memcpy(s3d_m, id, sizeof(s3d_m));
    s3d_w = w;
    s3d_h = h;
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_POS, GX_POS_XYZ, GX_F32, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_NRM, GX_NRM_XYZ, GX_F32, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_CLR0, GX_CLR_RGBA, GX_RGBA8, 0);
    GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_CLR1, GX_CLR_RGBA, GX_RGBA8, 0);
    GX_SetNumChans(2);
    GX_SetChanCtrl(GX_COLOR1A1, GX_DISABLE, GX_SRC_REG, GX_SRC_VTX, 0, GX_DF_NONE, GX_AF_NONE);
    s3d_on = 1;
    if (s3drtt_diag & 2) {
        /* diagnostic: the Mission 60 clear (2D state and vertex format), then the Stage3D channels again */
        wgx_draw_params q;
        memset(&q, 0, sizeof(q));
        q.m[0] = 1.0f;
        q.m[3] = 1.0f;
        q.mul[0] = q.mul[1] = q.mul[2] = q.mul[3] = 255;
        q.blend = 7;
        q.zmode = 1;
        q.color_write = 1;
        set_state(&q);
        GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR);
        float qx[6] = {0, (float)w, (float)w, 0, (float)w, 0}, qy[6] = {0, 0, (float)h, 0, (float)h, (float)h};
        GX_ClearVtxDesc();
        GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
        GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
        GX_Begin(GX_TRIANGLES, GX_VTXFMT0, 6);
        for (int i = 0; i < 6; i++) {
            GX_Position2f32(qx[i], qy[i]);
            GX_Color4u8(clear[0], clear[1], clear[2], 255);
        }
        GX_End();
        GX_SetNumChans(2);
        GX_SetChanCtrl(GX_COLOR1A1, GX_DISABLE, GX_SRC_REG, GX_SRC_VTX, 0, GX_DF_NONE, GX_AF_NONE);
        s3drtt_peek[7] = 1;
        s3drtt_peek[4] = (u32)clear[0] << 24 | (u32)clear[1] << 16 | (u32)clear[2] << 8 | 255;
        s3drtt_counts[0]++;
        if (s3drtt_diag & 1) {
            GX_DrawDone();
            GX_PeekARGB(1, 1, (GXColor *)&s3drtt_peek[5]);
            GX_PeekARGB(w / 2, h / 2, (GXColor *)&s3drtt_peek[6]);
        }
        return 1;
    }
    s3drtt_peek[7] = 0;
    /* the clear: colour, depth far (unused: the session's draws have no depth test) */
    load_pos(s3d_m, 0.0f);
    GX_SetZMode(GX_TRUE, GX_ALWAYS, GX_TRUE);
    GX_SetColorUpdate(GX_TRUE);
    GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR);
    s3d_color_stage();
    float fw = (float)w, fh = (float)h, z = -1023.5f;
    float xs[6] = {0, fw, fw, 0, fw, 0}, ys[6] = {0, 0, fh, 0, fh, fh};
    GX_ClearVtxDesc();
    GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
    GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
    GX_Begin(GX_TRIANGLES, GX_VTXFMT1, 6);
    for (int i = 0; i < 6; i++) {
        GX_Position3f32(xs[i], ys[i], z);
        GX_Color4u8(clear[0], clear[1], clear[2], 255);
    }
    GX_End();
    s3drtt_peek[4] = (u32)clear[0] << 24 | (u32)clear[1] << 16 | (u32)clear[2] << 8 | 255;
    s3drtt_counts[0]++;
    if (s3drtt_diag & 1) {
        GX_DrawDone();
        GX_PeekARGB(1, 1, (GXColor *)&s3drtt_peek[5]);
        GX_PeekARGB(w / 2, h / 2, (GXColor *)&s3drtt_peek[6]);
    }
    return 1;
}

void wgx_s3drtt_end(void *dst, unsigned int w, unsigned int h) {
    if (!rtt_active || !s3d_on) return;
    s3d_on = 0;
    u32 len = (w / 4) * (h / 4) * 64;
    int ok = dst && !((u32)dst & 31) && w == s3d_w && h == s3d_h;
    if (ok && (s3drtt_diag & 1)) {
        GX_DrawDone();
        u16 px[4][2] = {{0, 0}, {w / 4, h / 4}, {w / 2, h / 2}, {3 * w / 4, 3 * h / 4}};
        for (int i = 0; i < 4; i++) GX_PeekARGB(px[i][0], px[i][1], (GXColor *)&s3drtt_peek[i]);
    }
    if (ok) {
        DCInvalidateRange(dst, len); /* no CPU cache line may be written back over the GPU's texels later */
        GX_SetTexCopySrc(0, 0, w, h);
        GX_SetTexCopyDst(w, h, GX_TF_RGBA8, GX_FALSE);
        GX_CopyTex(dst, GX_FALSE);
        GX_PixModeSync();
        s3drtt_counts[2]++;
    } else {
        s3drtt_counts[3]++;
    }
    completion(3);
    if (ok) DCInvalidateRange(dst, len);
    GX_InvalidateTexAll();
    rtt_active = 0;
    /* the 2D frame state (wgx_s3d_end's channel/compare reset, wgx_rtt_end's EFB format and view) */
    GX_SetNumChans(1);
    GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
    GX_SetZCompLoc(GX_TRUE);
    GX_SetColorUpdate(GX_TRUE);
    unsigned int ew = efb_width();
    if (aa_on) {
        GX_SetPixelFmt(GX_PF_RGB565_Z16, GX_ZC_LINEAR);
        GX_SetCopyFilter(GX_TRUE, TVNtsc480ProgAa.sample_pattern, GX_TRUE, aa_preset_filter());
    } else {
        GX_SetPixelFmt(GX_PF_RGB8_Z24, GX_ZC_LINEAR);
        GX_SetCopyFilter(rmode->aa, rmode->sample_pattern, GX_TRUE, rmode->vfilter);
    }
    GX_SetViewport(0, 0, ew, rmode->efbHeight, 0, 1);
    GX_SetScissorBoxOffset(0, 0);
    GX_SetScissor(0, 0, ew, rmode->efbHeight);
    load_view();
}
void wgx_s3drtt_counts(unsigned int out[4]) { for (int i = 0; i < 4; i++) out[i] = s3drtt_counts[i]; }

void wgx_begin_frame(const unsigned char clear[4]) {
    diff_tex = NULL; /* Mission 144 (I1): a backdrop belongs to one frame */
    wgx_sync(); /* Mission 110 */
    m137_skip = 0; /* Mission 137 (D3): a new frame draws again */
    wgx_stage = 2;
    diag[0]++; diag[1]=diag[2]=diag[3]=diag[5]=diag[12]=diag[15]=0;
    diag[4]=3; diag[6]=diag[7]=diag[8]=0;
    for(u32 i=0;i<TRACE_N;i++) trace[i][0]=0;
    /* Arrays/textures may have been rewritten or reallocated since last frame. */
    GX_InvVtxCache();
    GX_InvalidateTexAll();
    GX_SetViewport(0, 0, efb_width(), rmode->efbHeight, 0, 1);
    if (aa_on) aa_load_pass(0);
    clear_efb(clear);
}

/* Mission 25: finishes the top half and starts the bottom one. The same two GPU waits as a frame end. */
void wgx_next_pass(const unsigned char clear[4]) {
    wgx_sync(); /* Mission 110 */
    wait_flip(); /* Mission 69: this pass copies into xfb[cur_fb] */
    u64 start = gettime();
    wgx_stage = 3;
    diag[4]=7;
    GX_SetDrawSync((u16)(diag[0]&65535));
    completion(1);
    GX_SetZMode(GX_TRUE, GX_LEQUAL, GX_TRUE);
    GX_SetColorUpdate(GX_TRUE);
    wgx_stage = 4; diag[4]=10;
    GX_CopyDisp(xfb[cur_fb], GX_TRUE);
    wgx_stage = 5;
    completion(2);
    aa_pass_us = (u32)ticks_to_microsecs(gettime() - start);
    wgx_stage = 2; diag[4]=3;
    aa_load_pass(1);
    clear_efb(clear);
}

static u32 present_gpu_us, present_wait_us;
void wgx_present_times(u32 *out) { out[0]=present_gpu_us; out[1]=present_wait_us; }

void wgx_end_frame(void) {
    m1161_crumb(2); /* Mission 116.1: first frame submitted */
    m1161_frame_failed = m137_skip ? 1 : 0; /* Mission 137 (D3): a frame recovered mid-way is not shown */
    if (wgx_m1161_test_stall) m1161_park(); /* H7 (m1161-test-stall.txt after a restart): the frame never completes */
    wgx_sync(); /* Mission 110 (nothing is in flight here: begin_frame synced) */
    wait_flip(); /* Mission 69: this frame copies into xfb[cur_fb] */
    u64 start = gettime();
    /* Mission 110: leave the frame in flight (see ov_main). Only when this frame would not wait for the refresh
     * anyway, a game frame is shown (no console) and no VI reconfiguration is pending (that path stays synchronous). */
    if (ov_enabled && ov_thread != LWP_THREAD_NULL && async_present && !console_shown && !vi_stale && !m1161_frame_failed) {
        wgx_stage = 3;
        diag[10]=diag[0]&65535;
        diag[4]=7;
        GX_SetDrawSync((u16)diag[10]);
        GX_SetZMode(GX_TRUE, GX_LEQUAL, GX_TRUE);
        GX_SetColorUpdate(GX_TRUE);
        wgx_stage = 4; diag[4]=10;
        GX_CopyDisp(aa_copy_dest(), GX_TRUE); /* EFB copies follow the frame's draws in the GPU pipeline */
        diag[6]=2; diag[7]=0; diag[8]=0; diag[9]=finish_irqs; diag[4]=8;
        ov_snap = finish_irqs; /* Mission 116.1 */
        ov_fb = xfb[cur_fb];
        ov_issue_tb = start;
        GX_SetDrawDone(); /* queued after the copy; also flushes the write-gather pipe */
        diag[7]=2;
        gx_frames_shown++;
        xfb_stride = efb_width();
        ov_frames++;
        u32 level = IRQ_Disable();
        ov_job = 1;
        IRQ_Restore(level);
        LWP_ThreadSignal(ov_qjob);
        LWP_ThreadBroadcast(m1161_q); /* Mission 137 (D3): the flip thread may sleep on m1161_q */
        present_gpu_us = (u32)ticks_to_microsecs(gettime() - start) + aa_pass_us;
        aa_pass_us = 0;
        present_wait_us = flip_wait_us;
        flip_wait_us = 0;
        cur_fb ^= 1;
        wgx_stage = 0;
        wgx_frames_done++;
        return;
    }
    wgx_stage = 3;
    diag[10]=diag[0]&65535;
    diag[4]=7;
    GX_SetDrawSync((u16)diag[10]); /* tail token: distinguishes drain from finish IRQ */
    completion(1); /* GPU finished reading every array/texture of this frame */
    GX_SetZMode(GX_TRUE, GX_LEQUAL, GX_TRUE);
    GX_SetColorUpdate(GX_TRUE);
    wgx_stage = 4; diag[4]=10;
    GX_CopyDisp(aa_copy_dest(), GX_TRUE);
    wgx_stage = 5;
    completion(2);
    gx_frames_shown++;
    xfb_stride = efb_width();
    /* Mission 134 (D1): a frame whose GPU wait timed out (aborted; its display copy may not have run) is not shown */
    int m134_skip = m134_hold_on && m1161_frame_failed && !console_shown;
    if (m134_skip) wgx_m134_held++;
    if (!console_shown && !m134_skip) {
        /* VIDEO_Configure only fills shadow registers; VIDEO_Flush hands them to the next retrace
         * together with the framebuffer, so stride, window and image change at once. */
        if (vi_stale) {
            VIDEO_Configure(frame_active ? &game_mode : rmode);
            vi_is_game = frame_active;
            vi_stale = 0;
        }
        VIDEO_SetNextFramebuffer(xfb[cur_fb]);
        VIDEO_Flush();
        m1162_hold = 0; /* Mission 116.2: a GX frame is on the TV */
        m1161_crumb(4); /* first flip */
    }
    if (!m1161_frame_failed) wgx_m1161_ok_frames++; /* Mission 116.1: every GPU wait of this frame completed */
    present_gpu_us = (u32)ticks_to_microsecs(gettime() - start) + aa_pass_us;
    aa_pass_us = 0;
    start = gettime();
    wgx_stage = 6; diag[4]=11;
    if (m134_skip) {
        flip_pending = 0; /* nothing was flipped: the TV keeps xfb[cur_fb ^ 1]; this framebuffer is used again */
    } else if (async_present && !console_shown) {
        flip_retrace = retraces; /* after VIDEO_Flush above */
        flip_pending = 1;
    } else {
        m1161_vsync(0); /* Mission 116.1: bounded */
        flip_pending = 0;
        if (!console_shown) m1161_crumb(6); /* first frame visible (the retrace after its flip) */
    }
    present_wait_us = (u32)ticks_to_microsecs(gettime() - start) + flip_wait_us;
    flip_wait_us = 0;
    if (!m134_skip) cur_fb ^= 1;
    wgx_stage = 0;
    wgx_frames_done++;
}

void wgx_show_console(int show) {
    wgx_sync(); /* Mission 110 */
    wait_flip();
    console_shown = show ? 1 : 0;
    if (show) {
        /* Every text screen (menus, keyboard, load errors, watchdog, fatal) comes through here. */
        vi_stale = 0;
        if (vi_is_game) { VIDEO_Configure(rmode); vi_is_game = 0; }
    } else if (frame_active || xfb_stride != rmode->fbWidth) {
        /* The idle XFB may hold another width or a console copy: keep showing the console until
         * the next game frame is ready, then wgx_end_frame switches VI and image together. */
        vi_stale = 1;
        return;
    }
    {   /* Mission 116.2: during a silent restart the console is the black framebuffer; the last GX frame ends it */
        void *fb = console_shown ? con_target() : xfb[cur_fb ^ 1];
        VIDEO_SetNextFramebuffer(fb);
        VIDEO_Flush();
        if (fb != m1162_fb) m1162_hold = 0;
    }
    if (!console_shown) m1161_crumb(4);
    m1161_vsync(0); /* Mission 116.1: bounded */
    if (!console_shown) m1161_crumb(6);
}

/* Mission #11: flicker-free console redraw for the game selector.
 * The console draws straight into con_xfb, which the VI is scanning out, so a
 * page redraw (clear + rewrite) was visible mid-way. begin(): copy the current
 * console image into the idle game framebuffer xfb[0] and display that copy;
 * the caller then redraws con_xfb while it is hidden; end(): display con_xfb
 * again. Only valid while no game frame is rendered (selector); xfb[0] holds
 * no needed data then and is fully rewritten by GX_CopyDisp before display. */
static int con_redraw_active;
/* Mission 144 (B, Dolphin w2 restart_jfc_on): every caller of redraw_begin is an interactive text screen waiting for
 * the player (game list, controls prompts, key mapping, reports). After a silent restart that launches a game directly
 * (no game list, so no GX frame ends the hold), the "no saved controls" prompt waited behind the black stand-in
 * framebuffer: a visible freeze. Such a screen now reveals the console first (m144-menureveal-off.txt = M143). */
static volatile int m144_menu_reveal = 1;
void wgx_m144_set_menu_reveal(int on) { m144_menu_reveal = on ? 1 : 0; }
volatile u32 wgx_m144_menu_reveals;
void wgx_m1162_reveal(void);
void wgx_console_redraw_begin(void) {
    wgx_sync(); /* Mission 110 */
    wait_flip();
    if (m1162_hold && m144_menu_reveal) { wgx_m1162_reveal(); wgx_m144_menu_reveals++; }
    if (!console_shown || !xfb[0] || !con_xfb || m1162_hold) return; /* Mission 116.2: no console copy on the TV */
    u32 size = (u32)rmode->fbWidth * rmode->xfbHeight * VI_DISPLAY_PIX_SZ;
    void *src = MEM_K1_TO_K0(con_xfb), *dst = MEM_K1_TO_K0(xfb[0]);
    DCInvalidateRange(src, size); /* console writes go through the uncached K1 view */
    memcpy(dst, src, size);
    DCFlushRange(dst, size);
    VIDEO_SetNextFramebuffer(xfb[0]);
    VIDEO_Flush();
    m1161_vsync(0); /* VI now scans the copy (Mission 116.1: bounded) */
    con_redraw_active = 1;
}
void wgx_console_redraw_end(void) {
    wgx_sync(); /* Mission 110 */
    if (!con_redraw_active) return;
    con_redraw_active = 0;
    VIDEO_SetNextFramebuffer(con_xfb);
    VIDEO_Flush();
    m1161_vsync(0); /* Mission 116.1: bounded */
}

int wgx_console_shown(void) {
    return console_shown;
}

/* Mission 28: reads only. out: 0 tv mode, 1 widescreen, 2 EFB width, 3 EFB height, 4 XFB lines, 5 last copy's stride in pixels,
 * 6 VI width, 7 VI height, 8 VI x origin, 9 AA on, 10 AA supported, 11 frames presented. */
void wgx_capture_info(u32 out[12], u8 vfilter[7], u8 pattern[24]) {
    const GXRModeObj *m = frame_active ? &game_mode : rmode;
    /* The pair wgx_set_aa programs, so this states what the copy unit was given. */
    const GXRModeObj *f = aa_on ? &TVNtsc480ProgAa : rmode;
    out[0] = rmode->viTVMode;
    out[1] = wgx_widescreen();
    out[2] = efb_width();
    out[3] = aa_on ? WGX_AA_EFB_LINES : rmode->efbHeight;
    out[4] = rmode->xfbHeight; /* not xfb_height: see wgx_capture_frame */
    out[5] = xfb_stride;
    out[6] = m->viWidth;
    out[7] = m->viHeight;
    out[8] = m->viXOrigin;
    out[9] = aa_on;
    out[10] = wgx_aa_supported();
    out[11] = gx_frames_shown;
    memcpy(vfilter, aa_on ? aa_preset_filter() : f->vfilter, 7);
    memcpy(pattern, f->sample_pattern, 24);
}

/* Mission 28: copies the last completed frame out of the XFB. Call only on the render thread, straight after wgx_end_frame returned:
 * the GPU has finished (completion 2 waited for the display copy), the next frame has not begun, so nothing writes this buffer, and
 * the VI only reads it. With AA on, both passes are in it: pass 1 at line 0, pass 2 at line 240. The buffers are mapped uncached, so
 * no cache operation is needed. Issues no GX command and changes no state. Returns the bytes copied, or 0 if the buffer is too small or no frame exists. */
u32 wgx_capture_frame(u8 *dst, u32 capacity) {
    wgx_sync(); /* Mission 110 */
    /* Mission 29: xfb_height is GX_SetDispCopyYScale's return value, taken before GX_SetDispCopySrc. It read 120 on a real Wii in 480-line mode. Its only other use is
     * GX_SetDispCopyDst, which needs just the width, so rendering never showed it. It is left alone there; rmode->xfbHeight is what the buffers are allocated for. */
    u32 size = xfb_stride * VI_DISPLAY_PIX_SZ * rmode->xfbHeight;
    if (!dst || !size || size > capacity || !gx_frames_shown || wgx_stage != 0) return 0;
    memcpy(dst, xfb[cur_fb ^ 1], size);
    return size;
}

/* Mission 116.1 (H3): leaves the GPU and VI idle before a restart or an exit to the loader. Every wait is bounded and
 * nothing here needs the render thread, so the watchdog can call it while that thread is stuck (freeze = park the
 * render and flip threads at their next GX wait first). Order: in-flight overlap frame (<= 1.2 s), drain = DrawDone
 * that must come back (<= 200 ms), libogc's GX_AbortFrame (as its own reset handler), command processor + CP/PE
 * interrupts off with stale status cleared, VI black with two bounded retraces, GX and VI callbacks removed,
 * write-gather pipe off. out: [0] no frame left in flight, [1] drain ok, [2] total us, [3] CP status before,
 * [4] CP control before, [5] FIFO distance before, [6] retrace timeouts so far, [7] GPU timeouts so far. */
/* Mission 138 (C): set by host.c in restart-trace mode: the quiesce leaves the picture on (the TV keeps the last trace line). */
unsigned int wgx_m138_keep_video = 0;
void wgx_m1161_quiesce(u32 out[8], int freeze) {
    if (freeze) wgx_m1161_frozen = 1;
    u64 t0 = gettime();
    {
        u64 dl = t0 + millisecs_to_ticks(1200);
        u32 l = IRQ_Disable();
        while (ov_job && gettime() < dl) LWP_ThreadSleep(m1161_q); /* the 20 ms tick wakes this */
        IRQ_Restore(l);
    }
    volatile u16 *cp = (volatile u16 *)0xCC000000;
    out[0] = !ov_job;
    out[3] = cp[0]; out[4] = cp[1]; out[5] = read_cp32(24);
    u32 snap = finish_irqs;
    GX_SetDrawDone(); /* also flushes the write-gather pipe */
    out[1] = (u32)m1161_wait(&finish_irqs, snap, 200, 2);
    GX_AbortFrame();
    m1161_cp_off();
    GX_SetDrawDoneCallback(NULL);
    GX_SetDrawSyncCallback(NULL);
    if (!wgx_m138_keep_video) {
        VIDEO_SetBlack(TRUE);
        VIDEO_Flush();
    }
    m1161_vsync(2);
    m1161_vsync(2);
    if (retrace_ok) { VIDEO_SetPostRetraceCallback(NULL); retrace_ok = 0; }
    VIDEO_SetPreRetraceCallback(NULL);
    m1161_wgp_off();
    out[2] = (u32)ticks_to_microsecs(gettime() - t0);
    out[6] = wgx_m1161_vtimeouts; out[7] = wgx_m1161_timeouts;
}

/* Mission 155.1 (D2, the owner's black bar outside SWFii): what decides where the picture lies on the TV. Read only:
 * the console's display offset (SYSCONF), aspect, progressive setting, then the VI registers VTR/DCR, HTR0, HTR1, VTO, VTE,
 * HSW/HSR and the picture width SWFii asked for. */
void wgx_m1551_vi(u32 out[10]) {
    s8 off = 0;
    volatile u32 *vi = (volatile u32 *)0xCC002000;
    out[0] = CONF_GetDisplayOffsetH(&off) < 0 ? 0xffffu : (u32)(s32)off;
    out[1] = ((u32)CONF_GetAspectRatio() << 8) | ((u32)CONF_GetProgressiveScan() & 0xff);
    out[2] = vi[0]; out[3] = vi[1]; out[4] = vi[2]; out[5] = vi[3]; out[6] = vi[4];
    out[7] = vi[0x48 / 4];
    out[8] = rmode ? ((u32)rmode->viXOrigin << 16) | rmode->viWidth : 0;
    out[9] = rmode ? ((u32)rmode->viYOrigin << 16) | rmode->viHeight : 0;
}

/* Mission 155.1 (A2): a text screen when the start-up stopped before wgx_init had made any picture (host.c wf_boot_watch).
 * The main thread is stuck for good; nothing here waits for IOS (CONF_* answer at once when SYSCONF was not read). */
void wgx_m1551_bare_console(void) {
    VIDEO_Init();
    GXRModeObj *m = VIDEO_GetPreferredMode(NULL);
    void *fb = MEM_K0_TO_K1(SYS_AllocateFramebuffer(m));
    console_init(fb, 16, 16, m->fbWidth, m->xfbHeight, m->fbWidth * VI_DISPLAY_PIX_SZ);
    VIDEO_Configure(m);
    VIDEO_SetNextFramebuffer(fb);
    VIDEO_SetBlack(FALSE);
    VIDEO_Flush();
}

/* Mission 116.1 (H5): the watchdog's text screen. No GX, no waits, any thread: the console framebuffer goes to the VI
 * with the normal mode (the render thread is parked or stuck). */
void wgx_m1161_force_console(void) {
    console_shown = 1; vi_stale = 0; flip_pending = 0;
    if (vi_is_game) { VIDEO_Configure(rmode); vi_is_game = 0; }
    VIDEO_SetNextFramebuffer(con_target()); /* Mission 116.2: stays black during a silent restart (recovery step 2) */
    VIDEO_SetBlack(FALSE);
    VIDEO_Flush();
}
/* Mission 116.2 (S2): YUYV black (Y 0, Cb/Cr 128) over a whole framebuffer (uncached K1 view: no cache flush). */
static void m1162_fill_black(void *fb) {
    volatile u32 *p = (volatile u32 *)fb;
    u32 n = VIDEO_GetFrameBufferSize(rmode) / 4;
    for (u32 i = 0; i < n; i++) p[i] = 0x00800080u;
}
/* Mission 116.2 (S2): set by host.c before wgx_init after a clean restart whose hand-off has no txt=1. */
void wgx_m1162_set_silent_boot(int on) { m1162_silent_boot = on ? 1 : 0; }
/* Mission 116.2 (S2): the old process, from the return to the game list until the jump. Render thread (or main after
 * the render thread ended). The black buffer is the one on the TV (xfb[cur_fb ^ 1]: the last GX frame), never the
 * next copy target, so a GX frame drawn after this (restart refused: in-process game list) still flips normally. */
void wgx_m1162_hold(void) {
    if (!rmode || !xfb[0]) return;
    wgx_sync();
    wait_flip();
    if (m1162_hold) return;
    m1162_fb = xfb[cur_fb ^ 1];
    m1162_fill_black(m1162_fb);
    m1162_hold = 1;
    if (console_shown) {
        vi_stale = 0;
        if (vi_is_game) { VIDEO_Configure(rmode); vi_is_game = 0; }
    }
    /* Also when the last GX frame (now black) is the one on the TV: the VI reads it from RAM anyway, but handing it
     * over again makes a framebuffer swap, so an emulator that caches decoded framebuffers shows the black too. */
    VIDEO_SetNextFramebuffer(m1162_fb);
    VIDEO_Flush();
    m1161_vsync(0);
}
/* Mission 116.2 (S2): text that must be seen (FATAL/OOM, a text menu, the watchdog's message). Any thread, no waits. */
void wgx_m1162_reveal(void) {
    if (!m1162_hold) return;
    m1162_hold = 0;
    if (console_shown) {
        if (vi_is_game) { VIDEO_Configure(rmode); vi_is_game = 0; }
        VIDEO_SetNextFramebuffer(con_xfb);
        VIDEO_SetBlack(FALSE);
        VIDEO_Flush();
    }
}
int wgx_m1162_holding(void) { return m1162_hold; }
/* Park the render and flip threads at their next GX wait (they never run GX code again in this process). */
void wgx_m1161_freeze(void) { wgx_m1161_frozen = 1; }
/* Counters for the logs: [0] GPU timeouts, [1] retrace timeouts, [2] GP recoveries, [3] frames completed, [4] tick
 * count, [5] tick running, [6] last breadcrumb, [7] frozen. */
void wgx_m1161_stats(u32 out[8]) {
    out[0] = wgx_m1161_timeouts; out[1] = wgx_m1161_vtimeouts; out[2] = wgx_m1161_recovers; out[3] = wgx_m1161_ok_frames;
    out[4] = wgx_m1161_ticks; out[5] = (u32)m1161_tick_ok; out[6] = wgx_m1161_last_crumb; out[7] = wgx_m1161_frozen;
}
/* Breadcrumb times in microseconds since this process started (crumb 0, + 1 so a reached crumb is never 0; 0 = not
 * reached) and the start-up probe record. */
void wgx_m1161_crumbs(u32 us[12], u32 probe[8]) {
    u64 b = wgx_m1161_crumb[0];
    for (u32 i = 0; i < M1161_CRUMBS; i++) us[i] = (wgx_m1161_crumb[i] && b) ? (u32)ticks_to_microsecs(wgx_m1161_crumb[i] - b) + 1 : 0;
    for (u32 i = 0; i < 8; i++) probe[i] = wgx_m1161_probe[i];
}
void wgx_m1161_set_test_stall(int on) { wgx_m1161_test_stall = on ? 1 : 0; }
/* Mission 116.1: removes the 20 ms tick alarm. Called right before libogc's exit(): its SYS_ResetSystem tears down the
 * exception handlers, and a periodic decrementer alarm firing during that teardown sent the CPU to a garbage address in
 * Dolphin (H7 run, 1 of 2 exits). Later waits fall back to libogc's own (unbounded) waits; the exit paths have none. */
void wgx_m1161_stop_tick(void) {
    u32 level = IRQ_Disable();
    int was = m1161_tick_ok;
    m1161_tick_ok = 0;
    IRQ_Restore(level);
    if (was) SYS_RemoveAlarm(m1161_tick);
}
/* Microseconds since this process started (crumb 0). */
unsigned int wgx_m1161_now_us(void) { return wgx_m1161_crumb[0] ? (u32)ticks_to_microsecs(gettime() - wgx_m1161_crumb[0]) : 0; }
