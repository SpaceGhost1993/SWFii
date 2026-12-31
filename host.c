/* WiiFlash interactive Ruffle player (experiment, Mission #4) - C host (libogc).
 * Initialises video + GX (platform/wii/gx_renderer/c/wiigx.c) with the text
 * console on its own framebuffer, the Wii Remote with IR pointer, and SD/USB
 * (libfat), then hands control to Rust: wiiflash_player_run() shows the game
 * selector for sd:/wiiflash/games/ and plays SWFs with real Ruffle.
 * Writes SharedObjects below sd:/wiiflash/saves/ and controller profiles below
 * sd:/wiiflash/config/controls/; never NAND.
 * HOME (in the selector or the in-game menu) exits to the Homebrew Channel. */
#include <gccore.h>
#include <wiiuse/wpad.h>
#include <fat.h>
#include <ogc/pad.h>
#include <math.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/stat.h>
#include <wiikeyboard/keyboard.h>
#include <wiikeyboard/usbkeyboard.h>
#include <network.h>
#include <ogc/lwp_watchdog.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "wiiflash_sysbase.h"
#include "wiigx.h"
#include <tuxedo/thread.h>
#include <tuxedo/ppc/exception.h>

extern unsigned int wiiflash_player_run(unsigned int heap_budget);

static int keyboard_ready;

int wiiflash_host_keyboard_init(void) {
    int r=KEYBOARD_Init(NULL); keyboard_ready=(r>=0); return r;
}
#ifdef SWFII_DEV_INPUT
/* Mission 135.1 - DEVELOPMENT BUILDS ONLY (link.py -DSWFII_DEV_INPUT; never defined for a release).
 * Native keyboard events from the Dolphin development bridge (SWFii Developer Companion / automated routes): Dolphin
 * cannot emulate a USB keyboard that libogc sees (libogc talks raw USB through /dev/usb/oh0; Dolphin emulates only
 * /dev/usb/kbd), so the bridge writes libogc-format keyboard events into this ring between two emulated frames and
 * they enter SWFii exactly where KEYBOARD_GetEvent's events enter (same Rust keyboard path, profiles and remapping).
 * Words (big-endian u32): [0] magic 'SWKB', [1] write count (bridge), [2] read count (SWFii), [3] connected flag
 * (bridge), then WF_DEVKB_N events of 4 words: type (0 connected, 1 disconnected, 2 pressed, 3 released), USB HID usage,
 * symbol, libogc modifier bits. A real USB keyboard keeps working; its events come after the ring's. */
#define WF_DEVKB_N 64
volatile unsigned int swfii_dev_kbd[4 + 4 * WF_DEVKB_N] __attribute__((aligned(32))) = { 0x53574b42u };
static int dev_kbd_event(unsigned int *out) {
    unsigned int w = swfii_dev_kbd[1], r = swfii_dev_kbd[2];
    if (r == w) return 0;
    if (w - r > WF_DEVKB_N) { swfii_dev_kbd[2] = w; return 0; }   /* overrun: drop (the bridge never writes that far) */
    volatile unsigned int *e = &swfii_dev_kbd[4 + 4 * (r % WF_DEVKB_N)];
    out[0] = e[0]; out[1] = e[1]; out[2] = e[2]; out[3] = e[3];
    swfii_dev_kbd[2] = r + 1;
    return 1;
}
#endif
int wiiflash_host_keyboard_connected(void) {
#ifdef SWFII_DEV_INPUT
    if (swfii_dev_kbd[3]) return 1;
#endif
    return keyboard_ready && USBKeyboard_IsConnected();
}
int wiiflash_host_keyboard_event(unsigned int *out) {
    keyboard_event e;
#ifdef SWFII_DEV_INPUT
    if (dev_kbd_event(out)) return 1;
#endif
    if (!keyboard_ready || KEYBOARD_GetEvent(&e)!=1) return 0;
    out[0]=e.type; out[1]=e.keycode; out[2]=e.symbol; out[3]=e.modifiers; return 1;
}
void wiiflash_host_keyboard_flush(void) {
#ifdef SWFII_DEV_INPUT
    swfii_dev_kbd[2] = swfii_dev_kbd[1];
#endif
    if(keyboard_ready) KEYBOARD_FlushEvents();
}

/* Mission 28, the diagnostic bridge. Facts from the installed libogc (network.h and disassembly of network_wii.o):
 *  - net_init sleeps until the chain finishes, with no time limit, so it is not used. net_init_async returns at once and its
 *    callback gives the result. It takes a 64 KiB heap from the top of MEM2 and returns an error if that is gone.
 *  - O_NONBLOCK in network.h is not the IOS's bit. net_ioctl(FIONBIO) sets the right one, so that is used.
 *  - net_send copies into that heap, so sends stay small.
 *  - Mission 29: net_sendto repeats short writes itself, and if a later IOS call returns <= 0 it returns that value and forgets what already went. So on a
 *    non-blocking socket, -EAGAIN does not mean "nothing was sent", and sending again can repeat bytes in the stream. The socket is therefore non-blocking only
 *    while connecting. Sends wait in net_poll, with a limit, and then block inside the IOS until the chunk has gone. After a failed send the position is
 *    unknown, so it is final and is never retried. The cost: if the peer dies while a chunk is half queued, this worker can wait for the IOS's own TCP time limit.
 *    Only this worker waits. The game does not.
 * Only the bridge's worker thread calls these, never an interrupt. Nothing here runs unless bridge.ini has enabled=1. */
#define WFN_POLLIN 0x0001
#define WFN_POLLOUT (0x0004 | 0x0008) /* what net_select asks for in a write set */
#define WFN_SLICE_MS 200
#define WFN_FIONBIO 0x8004667e
#define WFN_E_POSITION_UNKNOWN (-1001) /* a send failed and may have sent part of its bytes */
static volatile int wfn_cancel, wfn_active, wfn_started, wfn_result = 1;
/* Runs from the IPC interrupt: stores one word. */
static s32 wfn_done(s32 result, void *data) { (void)data; wfn_result = result; return 0; }

/* Starts the network unless it is ready or still starting. Returns immediately. */
void wiiflash_net_start(void) {
    if (wfn_started && wfn_result >= 0) return;
    wfn_started = 1;
    wfn_result = 1;
    s32 r = net_init_async(wfn_done, NULL);
    if (r < 0) wfn_result = r;
}
/* 0 ready, 1 still starting, otherwise the IOS error (negative). */
int wiiflash_net_status(void) { return wfn_result; }
void wiiflash_net_set_active(int on) { wfn_active = on; }
int wiiflash_net_cancelled(void) { return wfn_cancel; }
unsigned long long wiiflash_host_ticks(void) { return gettime(); }
/* Mission 119 (C2): free bytes on the volume holding `path` (libfat statvfs); ~0 when unknown. Called only when
   the media cache is about to write a file (libfat counts free clusters, which can take a moment). */
#include <sys/statvfs.h>
unsigned long long wiiflash_m119_free_bytes(const char *path) {
    struct statvfs s;
    if (statvfs(path, &s) != 0) return ~0ULL;
    return (unsigned long long)s.f_bavail * (unsigned long long)(s.f_frsize ? s.f_frsize : s.f_bsize);
}

static int wfn_wait(int fd, u32 events, unsigned int timeout_ms) {
    for (;;) {
        struct pollsd p = {fd, events, 0};
        if (wfn_cancel) return -ECANCELED;
        unsigned int slice = timeout_ms < WFN_SLICE_MS ? timeout_ms : WFN_SLICE_MS;
        s32 r = net_poll(&p, 1, (s32)slice);
        if (r < 0) return r;
        if (r > 0) return 1;
        if (timeout_ms <= slice) return 0;
        timeout_ms -= slice;
    }
}

/* Returns a connected non-blocking socket, or a negative error. ip is in network byte order, which is the Wii's own. */
int wiiflash_net_connect(unsigned int ip, unsigned int port, unsigned int timeout_ms) {
    int fd = net_socket(AF_INET, SOCK_STREAM, IPPROTO_IP);
    if (fd < 0) return fd;
    u32 on = 1;
    s32 r = net_ioctl(fd, WFN_FIONBIO, &on);
    if (r >= 0) {
        struct sockaddr_in a;
        memset(&a, 0, sizeof a);
        a.sin_len = 8;
        a.sin_family = AF_INET;
        a.sin_port = (u16)port;
        a.sin_addr.s_addr = ip;
        r = net_connect(fd, (struct sockaddr *)&a, sizeof a);
        /* A second connect on the same socket reports the result once the wait ends. */
        u64 start = gettime();
        while (r == -EINPROGRESS || r == -EALREADY) {
            u32 used = (u32)ticks_to_millisecs(gettime() - start);
            if (used >= timeout_ms) { r = -ETIMEDOUT; break; }
            int w = wfn_wait(fd, WFN_POLLOUT, timeout_ms - used);
            if (w < 0) { r = w; break; }
            if (w == 0) { r = -ETIMEDOUT; break; }
            r = net_connect(fd, (struct sockaddr *)&a, sizeof a);
            if (r == -EINPROGRESS || r == -EALREADY) usleep(20000); /* writable but not settled: never a busy loop */
        }
        if (r == -EISCONN) r = 0;
        if (r >= 0) {
            u32 off = 0;
            r = net_ioctl(fd, WFN_FIONBIO, &off);
        }
    }
    if (r < 0) { net_close(fd); return r; }
    return fd;
}

/* All of it or an error. The time limit covers waiting for room, chunk by chunk. A failed send is final: see the note at the top of this section. */
int wiiflash_net_send(int fd, const unsigned char *data, unsigned int len, unsigned int timeout_ms) {
    while (len) {
        int w = wfn_wait(fd, WFN_POLLOUT, timeout_ms);
        if (w < 0) return w;
        if (w == 0) return -ETIMEDOUT;
        s32 n = net_send(fd, data, len > 4096 ? 4096 : (s32)len, 0);
        if (n == 0 || n == -EAGAIN) return WFN_E_POSITION_UNKNOWN;
        if (n < 0) return n;
        data += n;
        len -= (unsigned int)n;
    }
    return 0;
}
int wiiflash_net_recv(int fd, unsigned char *data, unsigned int len, unsigned int timeout_ms) {
    u64 start = gettime();
    while (len) {
        u32 used = (u32)ticks_to_millisecs(gettime() - start);
        if (used >= timeout_ms) return -ETIMEDOUT;
        int w = wfn_wait(fd, WFN_POLLIN, timeout_ms - used);
        if (w < 0) return w;
        if (w == 0) return -ETIMEDOUT;
        s32 n = net_recv(fd, data, len, 0);
        if (n == 0) return -ECONNRESET;
        if (n == -EAGAIN) continue;
        if (n < 0) return n;
        data += n; len -= (unsigned int)n;
    }
    return 0;
}
void wiiflash_net_close(int fd) { net_close(fd); }

/* Before leaving for the loader: asks a running transfer to stop, gives it about a second, then closes the stack if it was started
 * and is idle. Leaves it alone otherwise; the loader's IOS reload closes everything. */
static void wfn_shutdown(void) {
    if (!wfn_started) return;
    wfn_cancel = 1;
    for (int i = 0; i < 60 && wfn_active; i++) wgx_vsync_bounded(); /* Mission 116.1: bounded */
    if (!wfn_active && wfn_result == 0) net_deinit();
}

static void exit_to_loader(void) {
    wfn_shutdown();
    if(keyboard_ready) { KEYBOARD_Deinit(); keyboard_ready=0; }
    wgx_show_console(1);
    printf("\n Exiting to the Homebrew Channel...\n");
    WPAD_Shutdown();
    wgx_m1161_stop_tick(); /* Mission 116.1: no periodic alarm during libogc's reset */
    exit(0);
}

/* Mission 116: clean game switching by a controlled self-relaunch (src/m116.rs explains the design). Clean-room: only
 * the documented DOL format, libogc's argv structure (gctypes.h) and libogc's public exit path are used.
 *
 * The loader runs after libogc's exit() reset path has jumped to 0x80001800 (interrupts off). r3 = plan:
 *   [0] n entries, [1] BSS address, [2] BSS size, [3] entry point, then n x (dst, src, len) word-aligned copies.
 * It uses no stack and no data (the copies overwrite .data and the BSS); it runs from .text, whose bytes src/m116.rs
 * checked to be identical in the new image. Every written cache line is stored to memory (dcbst) and its instruction
 * cache line invalidated (icbi) before the jump. */
__asm__(
"    .section .text.wf_m116_loader,\"ax\",@progbits\n"
"    .globl wf_m116_loader\n"
"    .align 5\n"
"wf_m116_loader:\n"
"    lwz   4,0(3)\n"            /* r4 = entries left */
"    addi  5,3,16\n"            /* r5 = entry */
"1:  cmpwi 4,0\n"
"    beq   5f\n"
"    lwz   6,0(5)\n"            /* dst */
"    lwz   7,4(5)\n"            /* src */
"    lwz   8,8(5)\n"            /* len */
"    srwi. 10,8,2\n"
"    beq   4f\n"
"    mtctr 10\n"
"    mr    9,6\n"
"2:  lwz   11,0(7)\n"
"    stw   11,0(9)\n"
"    addi  7,7,4\n"
"    addi  9,9,4\n"
"    bdnz  2b\n"
"    rlwinm 9,6,0,0,26\n"       /* dst & ~31 */
"    add   10,6,8\n"
"3:  dcbst 0,9\n"
"    sync\n"
"    icbi  0,9\n"
"    addi  9,9,32\n"
"    cmplw 9,10\n"
"    blt   3b\n"
"4:  addi  5,5,12\n"
"    addi  4,4,-1\n"
"    b     1b\n"
"5:  lwz   6,4(3)\n"            /* BSS */
"    lwz   8,8(3)\n"
"    srwi. 10,8,2\n"
"    beq   7f\n"
"    mtctr 10\n"
"    mr    9,6\n"
"    li    11,0\n"
"6:  stw   11,0(9)\n"
"    addi  9,9,4\n"
"    bdnz  6b\n"
"    rlwinm 9,6,0,0,26\n"
"    add   10,6,8\n"
"8:  dcbst 0,9\n"
"    addi  9,9,32\n"
"    cmplw 9,10\n"
"    blt   8b\n"
"7:  sync\n"
"    isync\n"
"    lwz   12,12(3)\n"           /* entry point */
"    mtctr 12\n"
"    li    3,0\n"
"    li    4,0\n"
"    bctr\n"
"    .previous\n");
unsigned int wiiflash_m1551_iosclose_on = 1; /* Mission 155.1: m1551-iosclose-off.txt = 0 */
extern void wf_m116_loader(const unsigned int *plan) __attribute__((noreturn));
unsigned int wiiflash_m116_plan(unsigned int *out);   /* src/m116.rs */
void wiiflash_m139_handoff_crumb(unsigned int n);    /* src/m139.rs (D4): durable hand-off breadcrumb (SD) */
#ifndef SWFII_BANNER
#error "SWFII_BANNER must come from VERSION.toml (link.py)"
#endif
#include <sdcard/wiisd_io.h>
#include <ogc/usbstorage.h>
#include <ogc/ios.h>

/* Mission 116: performs a restart prepared by src/m116.rs (the player and mixer threads have ended, the game is
 * unloaded and its saves written). Order: message, network, USB keyboard, Wii Remotes, SD/USB file systems + their
 * IOS devices, GX, video black, IOS reload, trampoline at 0x80001800 (the Homebrew Channel's stub bytes go into the
 * plan's slot and are put back by the loader), libogc exit(). Does not return. */
void wiiflash_host_audio_stop(void);
/* Mission 116.1 (H3): 1 = the GPU/VI quiesce below (m1161-gxreset-off.txt = the M116 GX_AbortFrame + VI black). Set by
 * Rust at start-up; the same switch travels in the hand-off (gxr=) so the next process knows it at wgx_init. */
unsigned int wiiflash_m1161_gxreset_on = 1;
static u32 m1161_q_out[8]; /* what the quiesce found/did (wiigx.c wgx_m1161_quiesce) */
/* Mission 122 (B5, hbcexit): Exit to the Homebrew Channel when SWFii was started without the Homebrew Channel's reload
 * stub, e.g. by a Wii Menu forwarder channel (technical guidance: cmyksoda; reference behaviour: GodModeWii's
 * exit_to_loader; this is an independent implementation with libogc's own WII_Initialize / WII_LaunchTitle). The
 * installed Homebrew Channel is started by title ID, newest ID first (WiiBrew: OHBC 1.1.3+, LULZ 1.1.1, 0xAF1BF516 1.0.7,
 * JODI 1.0.5, HAXX 1.0.4 and earlier), each ID once; WII_LaunchTitle does not return when it works. If none starts:
 * the Wii Menu (as before). Only installed titles are launched; nothing on the NAND is written by SWFii (libogc writes
 * the Wii Menu's NANDBOOTINFO record, as for any title launch). src/m122.rs holds the same list (unit-tested). Set to 0
 * by m122-hbcexit-off.txt / m122-off.txt (src/m122.rs); 1 by default (also if Rust never read the switches). */
#include <ogc/wiilaunch.h>
#include <ogc/es.h>
unsigned int wiiflash_m122_hbcexit_on = 1;
static const u64 HBC_TITLES[] = { 0x000100014F484243ull, 0x000100014C554C5Aull, 0x00010001AF1BF516ull, 0x000100014A4F4449ull, 0x0001000148415858ull };
#define M122_NHBC (sizeof(HBC_TITLES) / sizeof(HBC_TITLES[0]))
/* the Homebrew Channel's reload stub is in place (libogc's exit() and the M116 restarts return through it) */
static int m122_stub_present(void) {
    return memcmp((const void *)0x80001804, "STUBHAXX", 8) == 0;
}
int wiiflash_m122_stub_present(void) { return m122_stub_present(); }
/* For the diagnostics log, before the SD card is unmounted: index of the first HBC title with a ticket (installed), or
 * -1 (then *err = the last ES result). Read-only (ES ticket views). */
int wiiflash_m122_hbc_probe(int *err) {
    s32 last = 0;
    for (unsigned int i = 0; i < M122_NHBC; i++) {
        u32 n = 0;
        s32 r = ES_GetNumTicketViews(HBC_TITLES[i], &n);
        if (r >= 0 && n > 0) return (int)i;
        last = r < 0 ? r : -1;
    }
    if (err) *err = last;
    return -1;
}
/* Called with everything of SWFii stopped (network, input, storage unmounted, audio, GX/VI) and interrupts ON (IOS
 * requests need them). Never returns. Bounded: one WII_Initialize, each ID once, then the Wii Menu. */
static void m122_launch_hbc_or_menu(void) __attribute__((noreturn));
static void m122_launch_hbc_or_menu(void) {
    if (WII_Initialize() >= 0)
        for (unsigned int i = 0; i < M122_NHBC; i++)
            (void)WII_LaunchTitle(HBC_TITLES[i]);
    SYS_ResetSystem(SYS_RETURNTOMENU, 0, 0);
    for (;;) {}
}

/* Mission 116.1: plan == NULL = exit to the Homebrew Channel (watchdog step 3): the same shutdown, then the HBC stub. */
/* Mission 124 (C5): the Rust restart plan's pieces are flushed from Rust (libogc comes before the Rust library in the
 * link, so Rust cannot call DCFlushRange directly). */
void wiiflash_m124_dcflush(void *p, unsigned int len) {
    DCFlushRange(p, len);
}

/* Mission 128 (E1): make machine code the Rust JIT just wrote executable: write the data-cache lines back to memory
 * (DCFlushRange: dcbf + sync), invalidate the same instruction-cache lines (ICInvalidateRange: icbi + sync + isync),
 * then a context-synchronizing isync so no instruction fetched before this point is executed. p is 32-byte aligned,
 * len a multiple of 32 (the JIT guarantees both). */
void wiiflash_m128_codesync(void *p, unsigned int len) {
    DCFlushRange(p, len);
    ICInvalidateRange(p, len);
    __asm__ volatile("sync; isync" ::: "memory");
}

/* Mission 138 (C): m138-restart-trace.txt (src/m138.rs) = every hand-off step on the TV, the picture kept on (the GPU
 * quiesce leaves the video running), so a freeze on a real Wii leaves its last step on the screen. 0 = no output. */
unsigned int wiiflash_m138_restart_trace = 0;
extern unsigned int wgx_m138_keep_video;
static void m138_tr(const char *s) {
    if (!wiiflash_m138_restart_trace) return;
    printf("  [M138 restart] %s\n", s);
    fflush(stdout);
    VIDEO_WaitVSync(); /* the line reaches the TV before the step runs */
    VIDEO_WaitVSync();
}

/* Mission 152 (C2): supervised hand-off (m152-handoff-off.txt = beta 1.51.1: every step called directly).
 *
 * The owner's beta 1.51.1 restart ended after "Wii Remotes shut down" and before the new process's first log line. In
 * that window every step is a synchronous IOS request (libfat unmount, SD/USB close, IOS reload): if IOS never answers,
 * libogc sleeps for good, and nothing supervised it (the Mission 116.1 watchdog starts after the new SD mount). Which
 * step stopped is NOT known from that log. Now each IOS step runs on a worker thread and main waits with a deadline:
 *  - a step that does not return is abandoned (its thread suspended, so it can never run on beside the later steps) and
 *    the hand-off continues with the next step;
 *  - no step is skipped or shortened when it works, and the order is the same. The saves were written, synced and closed
 *    before the hand-off began; the unmount deadline is long, so only a card that stopped answering is abandoned;
 *  - an IOS reload that does not return cannot be continued from (the new process needs IOS): the reason is shown.
 * Audio and GX stay on main (the GX thread, Mission 137). Times go to the new process in the hand-off (" ho=": two hex
 * digits per step, 20 ms units, fd = longer, fe = left out, ff = abandoned), which logs them: nothing can be written after the unmount. */
unsigned int wiiflash_m152_handoff_on = 1;
/* Mission 155.1 (A1): the last two steps after the IOS reload. IOS_ReloadIOS leaves ES and STM open and libogc's STM event
 * request pending inside IOS. SWFii jumped into the new image like that. The new process has the same layout, so its first
 * IOS requests lie at the address of that old request; its start-up (SYS_PreMain, before main) closes every handle, IOS
 * answers the old request too, and libogc cannot tell that answer from one to the new request at the same address: from
 * then on a request can be ended by the answer to another one, or be overwritten before IOS has read it (then its caller
 * waits for good: black screen, nothing on the card). libogc's own way out (SYS_ResetSystem) closes both first. So:
 *  9 "IOS check": the reload's result, and one real file read (SYSCONF, read-only) through the new IOS; a second reload if
 *    that fails;
 * 10 "IOS close": __IOS_ShutdownSubsystems (event request released, STM and ES closed), then the IPC registers are idle. */
#define HO_STEPS 11u
#define HO_STACK (32u << 10)
/* LWP priorities count the other way round than the kernel's (LWP_CreateThread: kernel = 127 - prio, disassembly): 0x38
 * = kernel 0x47, below main (0x3f), so a step that spins cannot keep the supervisor from running. */
#define HO_PRIO 0x38
static const char *const ho_name[HO_STEPS] = { "network", "USB keyboard", "Wii Remotes", "SD unmount", "USB unmount",
    "SD device", "USB device", "GPU stop", "IOS reload", "IOS check", "IOS close" };
static const unsigned short ho_limit_ms[HO_STEPS] = { 6000, 6000, 8000, 15000, 15000, 8000, 8000, 0, 15000, 6000, 4000 };
static u8 ho_res[HO_STEPS];
static volatile u32 ho_want, ho_done;   /* step number + 1 */
static lwp_t ho_thread = LWP_THREAD_NULL;
static volatile s32 ho_ios_result = 1;  /* IOS_ReloadIOS: < 0 = failed */
static volatile s32 ho_probe_result;    /* 0 = a file was read through the new IOS */
extern s32 __IOS_ShutdownSubsystems(void); /* libogc (used by its SYS_ResetSystem) */
/* One read-only file request of each kind (open, read, close) through the present IOS: SYSCONF, the first file libogc
 * reads in the new process. The buffer is only looked at for its magic. */
static void ho_probe(void) {
    static u8 buf[64] __attribute__((aligned(32)));
    ho_probe_result = -1;
    for (int i = 0; i < 20; i++) {
        s32 fd = IOS_Open("/shared2/sys/SYSCONF", 1);
        if (fd >= 0) {
            memset(buf, 0, 4);
            s32 n = IOS_Read(fd, buf, 64);
            IOS_Close(fd);
            if (n == 64 && !memcmp(buf, "SCv0", 4)) { ho_probe_result = 0; return; }
        }
        usleep(50000);
    }
}
/* Mission 153 (E3): the stacks of every worker the hand-off may need, all taken before the first step. An abandoned worker
 * may have been suspended while it held the C heap's lock: a malloc by main after that would wait for good, unsupervised. */
#define HO_WORKERS 4u
static void *ho_stack[HO_WORKERS];
static u32 ho_stacks, ho_used, ho_asked;
/* Mission 153 (E3): 1 = a worker that may still have a request on this device was abandoned (0 = SD, 1 = USB): nothing
 * more is done to that device here; the IOS reload ends its requests and closes it. */
static u8 ho_dev_lost[2];
#ifdef SWFII_DEV_INPUT
static unsigned int wiiflash_m152_test_hang = 0; /* development builds only: step number + 1 that never returns */
#endif
void wiiflash_m152_set_test_hang(unsigned int step) {
#ifdef SWFII_DEV_INPUT
    wiiflash_m152_test_hang = step;
#else
    (void)step; /* tester and public builds: no fault injection */
#endif
}
static void ho_call(unsigned int k) {
#ifdef SWFII_DEV_INPUT
    if (wiiflash_m152_test_hang == k + 1) for (;;) usleep(1000000);
#endif
    switch (k) {
    case 0: wfn_shutdown(); break;
    case 1: if (keyboard_ready) { KEYBOARD_Deinit(); keyboard_ready = 0; } break;
    case 2: WPAD_Shutdown(); break;
    case 3: fatUnmount("sd:"); break;
    case 4: fatUnmount("usb:"); break;
    case 5: __io_wiisd.shutdown(); break;
    case 6: __io_usbstorage.shutdown(); break;
    case 8: ho_ios_result = IOS_ReloadIOS(IOS_GetVersion()); break;
    case 9: ho_probe(); break;
    case 10: __IOS_ShutdownSubsystems(); break;
    case 23: case 24: case 25: case 26: wiiflash_m139_handoff_crumb(k - 20); break; /* Mission 153 (E3): SD log lines, supervised too */
    default: break;
    }
}
static void *ho_main(void *arg) {
    (void)arg;
    for (;;) {
        u32 w = ho_want;
        if (w != ho_done) { ho_call(w - 1); ho_done = w; }
        else usleep(2000);
    }
    return NULL;
}
static void ho_note(unsigned int k, u64 t0, int ok) {
    u32 u = (u32)(ticks_to_millisecs(gettime() - t0) / 20);
    if (k < HO_STEPS) ho_res[k] = !ok ? 0xff : u > 0xfd ? 0xfd : (u8)u; /* 0xfe = left out (Mission 153) */
}
static u32 ho_lost; /* abandoned workers */
/* One step with its deadline. 1 = it returned. */
static int ho_run(unsigned int k) {
    u64 t0 = gettime();
    int dev = k == 3 || k == 5 || k >= 20 ? 0 : k == 4 || k == 6 ? 1 : -1; /* the storage device this step uses */
    if (dev >= 0 && ho_dev_lost[dev]) { if (k < HO_STEPS) ho_res[k] = 0xfe; return 0; }
    if (wiiflash_m152_handoff_on && ho_thread == LWP_THREAD_NULL) {
        /* the game is unloaded: 4 x 32 KiB are there; none at all only means that the steps run unsupervised */
        if (!ho_asked) {
            ho_asked = 1;
            while (ho_stacks < HO_WORKERS && (ho_stack[ho_stacks] = memalign(32, HO_STACK))) ho_stacks++;
        }
        void *st = ho_used < ho_stacks ? ho_stack[ho_used++] : NULL;
        ho_want = ho_done = 0;
        if (st && LWP_CreateThread(&ho_thread, ho_main, NULL, st, HO_STACK, HO_PRIO) < 0) ho_thread = LWP_THREAD_NULL;
    }
    /* steps were abandoned and no worker is left: only the IOS reload is still done */
    if (ho_thread == LWP_THREAD_NULL && ho_lost && (k < 8 || k >= 20)) { if (k < HO_STEPS) ho_res[k] = 0xfe; return 0; }
    if (ho_thread == LWP_THREAD_NULL) { ho_call(k); ho_note(k, t0, 1); return 1; }
    u64 limit = millisecs_to_ticks((u64)(k < HO_STEPS ? ho_limit_ms[k] : 4000));
    ho_want = k + 1;
    while (ho_done != k + 1 && gettime() - t0 < limit) usleep(1000);
    int ok = ho_done == k + 1;
    if (!ok) {
        LWP_SuspendThread(ho_thread);
        if (ho_done == k + 1) { LWP_ResumeThread(ho_thread); ok = 1; } /* it returned at the last moment */
        else {
            /* never resumed: it cannot run on beside the later steps; the next step gets a new worker */
            ho_thread = LWP_THREAD_NULL;
            ho_lost++;
            if (dev >= 0) ho_dev_lost[dev] = 1;
        }
    }
    ho_note(k, t0, ok);
    return ok;
}
/* The results into the hand-off text (argv[1] of the new process), over the digits src/m116.rs reserved. */
static void ho_store(char *cmd, u32 len) {
    static const char hx[] = "0123456789abcdef";
    for (u32 i = 0; i + 4 + 2 * HO_STEPS <= len; i++)
        if (!memcmp(cmd + i, " ho=", 4)) {
            for (u32 k = 0; k < HO_STEPS; k++) { cmd[i + 4 + 2 * k] = hx[ho_res[k] >> 4]; cmd[i + 5 + 2 * k] = hx[ho_res[k] & 15]; }
            return;
        }
}
/* IOS did not come back: no restart is possible. A readable screen (no GX, no IOS) instead of a silent black one. */
static void ho_failed(void) __attribute__((noreturn));
static void ho_failed(void) {
    wgx_m1162_reveal();
    wgx_m1161_force_console();
    printf("\x1b[2J\x1b[1;1H\n\n\n  SWFii could not restart: the console's IOS did not answer (IOS reload).\n"
           "  Your saves were written before the restart.\n\n"
           "  Hold the Wii's POWER button for 4 seconds to switch it off.\n\n  Steps:");
    for (u32 k = 0; k < HO_STEPS; k++) printf(" %s %02x%s", ho_name[k], ho_res[k], k + 1 < HO_STEPS ? "," : "\n");
    fflush(stdout);
    for (;;) usleep(1000000);
}

/* Mission 155.1 (A1): what libogc's SYS_ResetSystem also does before it leaves, with interrupts off: audio DMA and DSP
 * stopped and reset (each wait bounded), the old system's words in low memory cleared (debugger and thread pointers,
 * exception callbacks; not the console type, clocks, memory sizes or IOS version). */
static void m1551_like_reset(void) {
    volatile u16 *dsp = (volatile u16 *)0xCC005000;
#define M1551_WAIT(cond) do { u64 t0_ = gettime(); while ((cond) && gettime() - t0_ < millisecs_to_ticks(10)) {} } while (0)
    dsp[5] = 0x0804;                       /* DSP halted, its interrupts off */
    dsp[0x36 / 2] &= 0x7fff;               /* audio DMA off */
    M1551_WAIT(dsp[5] & 0x400);
    M1551_WAIT(dsp[5] & 0x200);
    dsp[5] = 0x08AC;
    dsp[0] = 0;
    M1551_WAIT(dsp[2] & 0x8000);
    { u64 t = gettime(); while (gettime() - t < microsecs_to_ticks(2)) {} }
    dsp[5] |= 1;
    M1551_WAIT(dsp[5] & 1);
#undef M1551_WAIT
    u8 *lo = (u8 *)0x80000000;
    memset(lo + 0x40, 0, 0x8C);
    static const u16 w[] = { 0xD4, 0xD8, 0xDC, 0xE0, 0xE4, 0xF4, 0x30C8, 0x30CC, 0x30D0 };
    for (u32 i = 0; i < sizeof w / sizeof w[0]; i++) *(u32 *)(lo + w[i]) = 0;
    memset(lo + 0x3000, 0, 0xC0);
    lo[0x30E2] = 0;
    DCFlushRange(lo + 0x40, 0xC0);
    DCFlushRange(lo + 0x3000, 0x100);
}

static void wiiflash_m116_go(const unsigned int *plan, int from_watchdog) {
    u32 base = plan ? plan[0] : 0, total = plan ? plan[1] : 0, stub_slot = plan ? plan[2] : 0;
    if (wiiflash_m138_restart_trace && !from_watchdog) wgx_m138_keep_video = 1;
    if (from_watchdog) wgx_m1161_force_console(); /* the render thread is stuck: no GX, no waits */
    else wgx_show_console(1);
    printf("\x1b[2J\x1b[1;1H\n\n  SWFii: %s\n", !plan ? "exiting to the Homebrew Channel..." : from_watchdog ? "graphics did not start - restarting once more (recovery)..." : "returning to the game list (clean restart)...");
    fflush(stdout);
    /* Mission 152: audio first (it was after the storage steps; normally the DMA is off already): whatever stops below, no
     * sound block can repeat. */
    wiiflash_host_audio_stop();
    m138_tr("1 network shutdown");
    ho_run(0);
    if (plan && !from_watchdog) ho_run(23); /* Mission 139 (D4): before the SD card is unmounted */
    m138_tr("2 USB keyboard");
    ho_run(1);
    if (plan && !from_watchdog) ho_run(24);
    m138_tr("3 Wii Remotes (WPAD_Shutdown)");
    ho_run(2);
    if (plan && !from_watchdog) ho_run(25);
    m138_tr("4 GPU quiesce");
    /* Mission 155.1: before the SD card is unmounted (it was after), so that its end is on the card too */
    u64 ho_t = gettime();
    if (wiiflash_m1161_gxreset_on || from_watchdog) {
        /* Mission 116.1 (H3): GPU drained (bounded) then aborted, command processor and CP/PE interrupts off, GX and VI
         * callbacks removed, VI black after two bounded retraces, write-gather pipe off (crates/gx_renderer/c/wiigx.c). */
        wgx_m1161_quiesce(m1161_q_out, from_watchdog);
    } else {
        GX_AbortFrame();
        VIDEO_SetBlack(TRUE);
        VIDEO_Flush();
        VIDEO_WaitVSync();
        VIDEO_WaitVSync();
    }
    ho_note(7, ho_t, 1);
    if (plan && !from_watchdog) ho_run(26);
    m138_tr("5 unmount SD/USB");
    ho_run(3);
    ho_run(4);
    m138_tr("6 SD/USB devices off");
    ho_run(5);
    ho_run(6);
    /* Mission 122 (hbcexit): no HBC stub (forwarder start): launch the Homebrew Channel while interrupts are still on */
    if (!plan && wiiflash_m122_hbcexit_on && !m122_stub_present()) m122_launch_hbc_or_menu();
    m138_tr("8 IOS reload");
    ho_ios_result = 1;
    if (!ho_run(8)) ho_failed();
    if (wiiflash_m1551_iosclose_on && (plan || m122_stub_present())) { /* (without a stub libogc still needs ES to leave) */
        m138_tr("8b IOS check");
        if (!ho_run(9) || ho_probe_result != 0) {
            /* the new IOS does not answer a plain file request: the new process could not start either. Once more. */
            if (!ho_run(8) || !ho_run(9) || ho_probe_result != 0) ho_failed();
        }
        m138_tr("8c IOS close");
        ho_run(10); /* not fatal: at worst the request stays open, as before Mission 155.1 */
        /* nothing is on its way any more: no answer waiting in the IPC registers (1 request taken, 2 answer there) */
        for (int i = 0; i < 50 && (*(volatile u32 *)0xCD000004 & 6); i++) usleep(1000);
    }
    if (plan) ho_store((char *)plan[3], base + total - plan[3]);
    m138_tr("9 interrupts off, loader (next lines: the new process)");
    u32 level = IRQ_Disable();
    if (wiiflash_m1161_gxreset_on || from_watchdog) {
        /* Mission 116.1 (H3): no interrupt source of this process reaches the CPU any more (PI interrupt mask); the new
         * process's libogc start-up enables each source again as it initialises it. */
        *(volatile u32 *)0xCC003004 = 0;
    }
    /* The low-memory stub area (0x80001800, the Homebrew Channel's reload stub) is saved; the loader's last copy puts
       it back unchanged, so an "Exit to HBC" after any number of restarts still finds it. */
    if (!plan) {
        /* Mission 116.1 (H5 step 3): exit to the Homebrew Channel from the watchdog thread. libogc's exit() from a
           thread other than main (SYS_ResetSystem with the other threads still scheduled) sent the CPU to a garbage
           address in Dolphin in 2 of 5 runs; this path (everything stopped, IOS reloaded, interrupts off) is the one
           the recovery restart uses and never failed. Then, like libogc's exit: the HBC reload stub at 0x80001800
           when its signature "STUBHAXX" is at 0x80001804, else the Wii Menu. */
        LCDisable();
        if (*(volatile u32 *)0x80001804 == 0x53545542 && *(volatile u32 *)0x80001808 == 0x48415858)
            ((void (*)(void))0x80001800)();
        IRQ_Restore(level);
        SYS_ResetSystem(SYS_RETURNTOMENU, 0, 0);
        for (;;) {}
    }
    memcpy((void *)stub_slot, (const void *)0x80001800, 0x1800);
    DCFlushRange((void *)base, total);       /* plan, command line, stub slot, image */
    /* Not exit() / SYS_ResetSystem(SYS_SHUTDOWN): in Dolphin that path rebooted the whole console before the loader
       ran (traced with breakpoints). Everything that can raise an interrupt or DMA is already stopped (network, input,
       storage, audio DMA, GX, video) and the IOS reload closed every IOS handle; interrupts stay off from here, so no
       callback or thread of this process runs again. The new process's start-up programs every device from scratch
       (as it does after the Homebrew Channel's loader). The loader runs from this program's own .text, which the new
       image overwrites with identical bytes (checked by src/m116.rs before anything is shut down). */
    (void)level;
    if (wiiflash_m1551_iosclose_on) m1551_like_reset();
    LCDisable();
    wf_m116_loader((const unsigned int *)base);   /* the plan buffer: [n, bss, bss size, entry, copies...] */
    for (;;) {}
}

/* Mission 116.1 (H5): recovery step 2, called by the watchdog thread (src/m1161.rs) after it prepared a restart plan
 * while the render thread is stuck. Does not return when a plan is ready; returns 0 otherwise. */
int wiiflash_m1161_restart_now(void) {
    unsigned int plan[4];
    if (!wiiflash_m116_plan(plan)) return 0;
    wiiflash_m116_go(plan, 1);
    return 0;
}
/* Mission 121 (B1): 1 while the player thread is inside wiiflash_host_input (its own WPAD/PAD reads). The watchdog
 * (higher priority) never reads the controllers then; once it has started reading, the player thread cannot run until
 * it is done (single core, the reads never block), so the two never use libogc's controller state at the same time. */
static volatile int m121_input_busy;
/* Mission 121 (B1): the escape buttons are held: HOME on a Wii Remote (1 or 2) or its Classic Controller, or START on
 * any GameCube controller. -1 = the player thread is reading the controllers right now (ask again later). Called by the
 * watchdog only while the player thread is stalled ("STILL LOADING"). Held state only: the player thread computes
 * button presses from held state itself (menu_previous), so these reads take nothing away from it. */
int wiiflash_m121_escape_held(void) {
    if (m121_input_busy) return -1;
    WPAD_ScanPads();
    u32 w = WPAD_ButtonsHeld(0) | WPAD_ButtonsHeld(1);
    int held = (w & (WPAD_BUTTON_HOME | WPAD_CLASSIC_BUTTON_HOME)) != 0;
    PADStatus pads[4];
    memset(pads, 0, sizeof(pads));
    PAD_Read(pads);
    for (int i = 0; i < 4; i++)
        if (pads[i].err == PAD_ERR_NONE && (pads[i].button & PAD_BUTTON_START)) held = 1;
    return held;
}
/* Mission 121 (B1): the escape's restart, called by the PLAYER thread (src/m121.rs) after it stopped the audio mixer
 * and prepared a plan: the same shutdown as a normal return to the game list (silent: src/m1162.rs hold). Does not
 * return when a plan is ready; returns 0 otherwise. */
int wiiflash_m121_escape_go(void) {
    unsigned int plan[4];
    if (!wiiflash_m116_plan(plan)) return 0;
    wiiflash_m116_go(plan, 0);
    return 0;
}
/* Mission 116.1 (H5): recovery step 3. 1 when HOME is pressed on a Wii Remote (or its Classic Controller) or Start on
 * a GameCube controller. Any thread (the render thread is parked). */
int wiiflash_m1161_home_pressed(void) {
    WPAD_ScanPads();
    PAD_ScanPads();
    u32 w = WPAD_ButtonsDown(0) | WPAD_ButtonsDown(1);
    return (w & (WPAD_BUTTON_HOME | WPAD_CLASSIC_BUTTON_HOME)) || (PAD_ButtonsDown(0) & PAD_BUTTON_START);
}
/* Mission 116.1 (H5): exit to the Homebrew Channel without the render thread and without any unbounded GX/VI wait:
 * the recovery restart's shutdown (network, keyboard, Wii Remotes, storage, audio, GPU/VI quiesce, IOS reload,
 * interrupts off), then the HBC stub (wiiflash_m116_go with no plan). */
void wiiflash_m1161_exit_hbc(void) {
    wiiflash_m116_go(NULL, 1);
}

void wiiflash_host_puts(const char *s) {
    fputs(s, stdout);
    fflush(stdout);
}

/* Mission 70: Broadway performance monitor (750CL MMCR0/MMCR1, supervisor SPRs; libogc code runs in supervisor
 * mode). No PM interrupt is enabled (PMXE/ENINT stay 0), counters are never frozen (FC/FCS/FCP/FCM stay 0).
 * PMC1 = processor cycles (event 1), PMC2 = instructions completed (event 2), PMC3 = L1 data-cache misses
 * (event 5), PMC4 = processor cycles (event 1) as a self-check. 32-bit counters: callers use wrapping deltas. */
void wiiflash_pmc_start(void) {
    unsigned int z = 0, m0 = (1u << 6) | 2u, m1 = (5u << 27) | (1u << 22);
    __asm__ volatile("mtspr 952,%0" :: "r"(z));
    __asm__ volatile("mtspr 953,%0\n\tmtspr 954,%0\n\tmtspr 957,%0\n\tmtspr 958,%0" :: "r"(z));
    __asm__ volatile("mtspr 956,%0" :: "r"(m1));
    __asm__ volatile("mtspr 952,%0" :: "r"(m0));
}
void wiiflash_pmc_read(unsigned int out[4]) {
    unsigned int a, b, c, d;
    __asm__ volatile("mfspr %0,953\n\tmfspr %1,954\n\tmfspr %2,957\n\tmfspr %3,958" : "=r"(a), "=r"(b), "=r"(c), "=r"(d));
    out[0] = a; out[1] = b; out[2] = c; out[3] = d;
}

void wiiflash_host_vsync(void) {
    wgx_vsync_bounded(); /* Mission 116.1: bounded (100 ms) */
}

void wiiflash_host_set_vres(unsigned int w, unsigned int h) {
    WPAD_SetVRes(0, w, h);
}

/* Bits (see src/controls.rs): 0 HOME, 1 A, 2 B, 3 PLUS, 4 MINUS, 5 ONE, 6 TWO,
 * 7 UP, 8 DOWN, 9 LEFT, 10 RIGHT (Wii Remote held upright, pointing at the TV). */
static unsigned int map_buttons(u32 b) {
    unsigned int r = 0;
    if (b & WPAD_BUTTON_HOME) r |= 1u << 0;
    if (b & WPAD_BUTTON_A) r |= 1u << 1;
    if (b & WPAD_BUTTON_B) r |= 1u << 2;
    if (b & WPAD_BUTTON_PLUS) r |= 1u << 3;
    if (b & WPAD_BUTTON_MINUS) r |= 1u << 4;
    if (b & WPAD_BUTTON_1) r |= 1u << 5;
    if (b & WPAD_BUTTON_2) r |= 1u << 6;
    if (b & WPAD_BUTTON_UP) r |= 1u << 7;
    if (b & WPAD_BUTTON_DOWN) r |= 1u << 8;
    if (b & WPAD_BUTTON_LEFT) r |= 1u << 9;
    if (b & WPAD_BUTTON_RIGHT) r |= 1u << 10;
    return r;
}

/* Mission15: fixed ABI, snapshot[0]=connected,[1]=held,[2..5]=axes -1000..1000.
 * PAD_Read supplies explicit per-port errors; unavailable GC ports stay absent.
 * No Rust callback and no controller work in interrupts. */
/* Mission 89: 9 slots. 0 Wii Remote 1 (+Nunchuk), 1-4 GameCube ports, 5 Classic on Wii Remote 1, 6 USB keyboard (as in
 * M15-M88), 7 Wii Remote 2 (+Nunchuk), 8 Classic on Wii Remote 2 (Player 2 only; never part of the menu buttons). */
static int controllers[9][6];
static unsigned int menu_previous;
/* Mission 89: slots (bit = slot) whose buttons and pointer do not drive SWFii's menus: Player 2's controller while
 * Player 2 is active. Bit 0 also hides Wii Remote 1's IR pointer. 0 = M88 behaviour. Set from the player thread only. */
static unsigned int menu_exclude;
/* Mission 89: per slot, its system button is held (Wii Remote HOME, Classic HOME, GameCube Start+Z). */
static unsigned int system_held;
void wiiflash_host_set_menu_exclude(unsigned int mask) { menu_exclude = mask; }
unsigned int wiiflash_host_system_buttons(void) { return system_held; }
static int joy_axis(const joystick_t *j, int axis) {
    float v = (axis == 0 ? sinf(j->ang * 0.01745329252f) : cosf(j->ang * 0.01745329252f)) * j->mag;
    if (!isfinite(v))
        return 0;
    if (v > 1)
        v = 1;
    if (v < -1)
        v = -1;
    return (int)(v * 1000);
}
static unsigned int classic_buttons(u32 b) {
    const u32 masks[14] = {
        WPAD_CLASSIC_BUTTON_A,      WPAD_CLASSIC_BUTTON_B,      WPAD_CLASSIC_BUTTON_X,
        WPAD_CLASSIC_BUTTON_Y,      WPAD_CLASSIC_BUTTON_PLUS,   WPAD_CLASSIC_BUTTON_MINUS,
        WPAD_CLASSIC_BUTTON_FULL_L, WPAD_CLASSIC_BUTTON_FULL_R, WPAD_CLASSIC_BUTTON_ZL,
        WPAD_CLASSIC_BUTTON_ZR,     WPAD_CLASSIC_BUTTON_UP,     WPAD_CLASSIC_BUTTON_DOWN,
        WPAD_CLASSIC_BUTTON_LEFT,   WPAD_CLASSIC_BUTTON_RIGHT};
    unsigned int r = 0;
    for (int i = 0; i < 14; i++)
        if (b & masks[i])
            r |= 1u << i;
    return r;
}
static unsigned int nav(unsigned int b) {
    unsigned int r = 0;
    if (b & 1)
        r |= 1u << 1;
    if (b & 2)
        r |= 1u << 2;
    if (b & (1u << 2))
        r |= 1u << 6;
    if (b & (1u << 3))
        r |= 1u << 11; /* Y: menu CPU profiling */
    if (b & (1u << 6))
        r |= 1u << 12; /* L: menu mute */
    if (b & (1u << 7))
        r |= 1u << 13; /* R: menu stereo order */
    if (b & (1u << 4))
        r |= 1u << 3;
    if (b & (1u << 5))
        r |= 1u << 4;
    if (b & (1u << 10))
        r |= 1u << 7;
    if (b & (1u << 11))
        r |= 1u << 8;
    if (b & (1u << 12))
        r |= 1u << 9;
    if (b & (1u << 13))
        r |= 1u << 10;
    return r;
}
void wiiflash_host_controller(unsigned int index, int *out) {
    if (index < 9)
        memcpy(out, controllers[index], sizeof(controllers[0]));
    else
        memset(out, 0, sizeof(controllers[0]));
}
/* Mission 125 (J): HOME latch. libogc queues about 16 reports per Wii Remote and drops the newer ones when that queue
 * is full, so in a long main loop (Run 3 level start ~0.6 s) a short HOME press made late in the loop never reached
 * WPAD_ButtonsHeld. With the latch on, each remote gets a 64-report event buffer (WPAD_SetEventBufs, installed once on
 * the first read) and every queued report is seen (WPAD_ReadPending = WPAD_ScanPads with a per-report callback): HOME
 * held in ANY report since the last read counts as held in this read. A press is reported once (the next read sees it
 * released: one pause). Only HOME (Remote and Classic) is latched; every other button is the newest state, as before.
 * Off (m125-input-off.txt, Rust sets it after mounting the card) = WPAD_ScanPads as in Mission 124. */
#define M125_EVBUF 64
static WPADData m125_evbuf[2][M125_EVBUF];
static int m125_latch_on;
static int m125_bufs_set;
static u32 m125_home_seen[2];
static unsigned int m125_latched;
void wiiflash_m125_input(int on) { m125_latch_on = on; }
unsigned int wiiflash_m125_latched(void) { return m125_latched; }
static void m125_cb(s32 chan, const WPADData *d) {
    if (chan >= 0 && chan < 2 && d)
        m125_home_seen[chan] |= d->btns_h & (WPAD_BUTTON_HOME | WPAD_CLASSIC_BUTTON_HOME);
}
static void m125_scan(void) {
    if (!m125_latch_on) {
        WPAD_ScanPads();
        return;
    }
    if (!m125_bufs_set) {
        WPAD_SetEventBufs(0, m125_evbuf[0], M125_EVBUF);
        WPAD_SetEventBufs(1, m125_evbuf[1], M125_EVBUF);
        m125_bufs_set = 1;
    }
    m125_home_seen[0] = m125_home_seen[1] = 0;
    WPAD_ReadPending(WPAD_CHAN_ALL, m125_cb);
}
int wiiflash_host_input(unsigned int *down, unsigned int *held, float *ir) {
    m121_input_busy = 1; /* Mission 121 (B1) */
    m125_scan(); /* Mission 125 (J): WPAD_ScanPads, or with the HOME latch */
    memset(controllers, 0, sizeof(controllers));
    u32 ext = 0;
    int connected = WPAD_Probe(0, &ext) == WPAD_ERR_NONE;
    u32 wb = connected ? WPAD_ButtonsHeld(0) : 0;
    /* Mission 125 (J): HOME held in a report since the last read (released again before this read) counts as held */
    if (connected && (m125_home_seen[0] & ~wb)) {
        wb |= m125_home_seen[0];
        m125_latched++;
    }
    unsigned int remote = map_buttons(wb), menu = (menu_exclude & 1u) ? 0 : remote;
    unsigned int sys = (wb & WPAD_BUTTON_HOME) ? 1u : 0u;
    controllers[0][0] = connected;
    if (connected) {
        unsigned int r = 0;
        if (wb & WPAD_BUTTON_A)
            r |= 1u << 0;
        if (wb & WPAD_BUTTON_B)
            r |= 1u << 1;
        if (wb & WPAD_BUTTON_PLUS)
            r |= 1u << 4;
        if (wb & WPAD_BUTTON_MINUS)
            r |= 1u << 5;
        if (wb & WPAD_BUTTON_UP)
            r |= 1u << 10;
        if (wb & WPAD_BUTTON_DOWN)
            r |= 1u << 11;
        if (wb & WPAD_BUTTON_LEFT)
            r |= 1u << 12;
        if (wb & WPAD_BUTTON_RIGHT)
            r |= 1u << 13;
        /* Unmapped Remote1 is diagnostics; a custom binding can use it. */
        if (wb & WPAD_BUTTON_1)
            r |= 1u << 14;
        if (wb & WPAD_BUTTON_2)
            r |= 1u << 15;
        struct expansion_t e;
        memset(&e, 0, sizeof(e));
        WPAD_Expansion(0, &e);
        if (e.type == WPAD_EXP_NUNCHUK) {
            controllers[0][0] |= 2;
            if (wb & WPAD_NUNCHUK_BUTTON_C)
                r |= 1u << 16;
            if (wb & WPAD_NUNCHUK_BUTTON_Z)
                r |= 1u << 17;
            controllers[0][2] = joy_axis(&e.nunchuk.js, 0);
            controllers[0][3] = joy_axis(&e.nunchuk.js, 1);
        }
        controllers[0][1] = r;
        if (e.type == WPAD_EXP_CLASSIC) {
            controllers[5][0] = 3;
            controllers[5][1] = classic_buttons(wb);
            controllers[5][2] = joy_axis(&e.classic.ljs, 0);
            controllers[5][3] = joy_axis(&e.classic.ljs, 1);
            controllers[5][4] = joy_axis(&e.classic.rjs, 0);
            controllers[5][5] = joy_axis(&e.classic.rjs, 1);
            if (e.classic.l_shoulder > 0.6f)
                controllers[5][1] |= 1u << 6;
            if (e.classic.r_shoulder > 0.6f)
                controllers[5][1] |= 1u << 7;
            if (!(menu_exclude & (1u << 5))) {
                menu |= nav(controllers[5][1]);
                if (wb & WPAD_CLASSIC_BUTTON_HOME)
                    menu |= 1u << 0;
            }
            if (wb & WPAD_CLASSIC_BUTTON_HOME)
                sys |= 1u << 5;
        }
    }
    /* Mission 89: Wii Remote 2 for Player 2 (same bit layout as slot 0 / slot 5). It never drives SWFii's menus. */
    u32 ext2 = 0;
    if (WPAD_Probe(1, &ext2) == WPAD_ERR_NONE) {
        u32 b2 = WPAD_ButtonsHeld(1);
        if (m125_home_seen[1] & ~b2) { /* Mission 125 (J): as Remote 1 */
            b2 |= m125_home_seen[1];
            m125_latched++;
        }
        unsigned int r2 = 0;
        const u32 rm[10] = {WPAD_BUTTON_A, WPAD_BUTTON_B, 0, 0, WPAD_BUTTON_PLUS, WPAD_BUTTON_MINUS, 0, 0, 0, 0};
        for (int j = 0; j < 10; j++)
            if (rm[j] && (b2 & rm[j]))
                r2 |= 1u << j;
        if (b2 & WPAD_BUTTON_UP) r2 |= 1u << 10;
        if (b2 & WPAD_BUTTON_DOWN) r2 |= 1u << 11;
        if (b2 & WPAD_BUTTON_LEFT) r2 |= 1u << 12;
        if (b2 & WPAD_BUTTON_RIGHT) r2 |= 1u << 13;
        if (b2 & WPAD_BUTTON_1) r2 |= 1u << 14;
        if (b2 & WPAD_BUTTON_2) r2 |= 1u << 15;
        if (b2 & WPAD_BUTTON_HOME) sys |= 1u << 7;
        controllers[7][0] = 1;
        struct expansion_t e2;
        memset(&e2, 0, sizeof(e2));
        WPAD_Expansion(1, &e2);
        if (e2.type == WPAD_EXP_NUNCHUK) {
            controllers[7][0] |= 2;
            if (b2 & WPAD_NUNCHUK_BUTTON_C) r2 |= 1u << 16;
            if (b2 & WPAD_NUNCHUK_BUTTON_Z) r2 |= 1u << 17;
            controllers[7][2] = joy_axis(&e2.nunchuk.js, 0);
            controllers[7][3] = joy_axis(&e2.nunchuk.js, 1);
        }
        controllers[7][1] = r2;
        if (e2.type == WPAD_EXP_CLASSIC) {
            controllers[8][0] = 3;
            controllers[8][1] = classic_buttons(b2);
            controllers[8][2] = joy_axis(&e2.classic.ljs, 0);
            controllers[8][3] = joy_axis(&e2.classic.ljs, 1);
            controllers[8][4] = joy_axis(&e2.classic.rjs, 0);
            controllers[8][5] = joy_axis(&e2.classic.rjs, 1);
            if (e2.classic.l_shoulder > 0.6f) controllers[8][1] |= 1u << 6;
            if (e2.classic.r_shoulder > 0.6f) controllers[8][1] |= 1u << 7;
            if (b2 & WPAD_CLASSIC_BUTTON_HOME) sys |= 1u << 8;
        }
    }
    PADStatus pads[4];
    memset(pads, 0, sizeof(pads));
    PAD_Read(pads);
    /* Match installed PAD_ScanPads reconnect policy, verified in pad.o. */
    u32 reset = 0;
    for (int i = 0; i < 4; i++)
        if (pads[i].err == PAD_ERR_NO_CONTROLLER)
            reset |= PAD_CHAN0_BIT >> i;
    if (reset)
        PAD_Reset(reset);
    const u16 masks[14] = {PAD_BUTTON_A,     PAD_BUTTON_B,
                           PAD_BUTTON_X,     PAD_BUTTON_Y,
                           PAD_BUTTON_START, 0,
                           PAD_TRIGGER_L,    PAD_TRIGGER_R,
                           PAD_TRIGGER_Z,    0,
                           PAD_BUTTON_UP,    PAD_BUTTON_DOWN,
                           PAD_BUTTON_LEFT,  PAD_BUTTON_RIGHT};
    for (int i = 0; i < 4; i++)
        if (pads[i].err == PAD_ERR_NONE) {
            controllers[i + 1][0] = 3;
            unsigned int r = 0;
            for (int j = 0; j < 14; j++)
                if (pads[i].button & masks[j])
                    r |= 1u << j;
            if (pads[i].triggerL >= 160)
                r |= 1u << 6;
            if (pads[i].triggerR >= 160)
                r |= 1u << 7;
            controllers[i + 1][1] = r;
            controllers[i + 1][2] = (int)pads[i].stickX * 1000 / 128;
            controllers[i + 1][3] = (int)pads[i].stickY * 1000 / 128;
            controllers[i + 1][4] = (int)pads[i].substickX * 1000 / 128;
            controllers[i + 1][5] = (int)pads[i].substickY * 1000 / 128;
            if ((r & ((1u << 4) | (1u << 8))) == ((1u << 4) | (1u << 8)))
                sys |= 1u << (i + 1);
            if (menu_exclude & (1u << (i + 1)))
                continue; /* Mission 89: Player 2's GameCube port plays only */
            if ((r & ((1u << 4) | (1u << 8))) == ((1u << 4) | (1u << 8)))
                menu |= 1u << 0;
            else
                menu |= nav(r);
        }
    controllers[6][0] = wiiflash_host_keyboard_connected();
    system_held = sys;
    *down = menu & ~menu_previous;
    *held = menu;
    menu_previous = menu;
    ir_t p;
    WPAD_IR(0, &p);
    ir[0] = p.x;
    ir[1] = p.y;
    ir[2] = connected && p.valid && !(menu_exclude & 1u) ? 1.0f : 0.0f;
    m121_input_busy = 0; /* Mission 121 (B1) */
    return 0;
}

/* ---------------------------------------------------------------- audio (Mission #5)
 * libogc audio interface (AI) DMA, 48 kHz, 16-bit big-endian stereo, fed from
 * the Rust ring buffer (src/audio.rs). Facts verified from the installed
 * libogc (ogc/audio.h + disassembly of libogc.a audio.o):
 *  - the DMA callback runs inside the AI interrupt (__AIDHandler), on the
 *    stack given to AUDIO_Init (used as the stack top) or, with NULL, on the
 *    kernel IRQ stack (PPCExcptIrqHandler switches stacks before dispatch);
 *    use NULL to avoid the broken libogc 3.1.0 dedicated-stack dispatch;
 *  - AUDIO_InitDMA masks the address itself (cached virtual MEM1/MEM2
 *    addresses are fine); buffers must be 32-byte aligned, lengths a multiple
 *    of 32 bytes; it only programs the NEXT block, the current one keeps playing.
 * Two blocks alternate: when the interrupt fires the block programmed last
 * time has started playing, so the other one is refilled and programmed.
 * The CPU writes the block through the data cache, so it is flushed to RAM
 * before the DMA can read it. AESND is not used: with no AESND voices active
 * it hands its callback a single shared mute buffer (both "current" and
 * "next"), which would be overwritten while playing. */
#define WFA_DMA_FRAMES 256u                 /* = audio::DMA_FRAMES, 5.33 ms */
#define WFA_DMA_BYTES (WFA_DMA_FRAMES * 4u) /* 1024 bytes, multiple of 32 */
static u8 wfa_dma[2][WFA_DMA_BYTES] ATTRIBUTE_ALIGN(32);
static volatile unsigned int wfa_cur;
static volatile int wfa_running;
extern void wiiflash_audio_fill(u8 *out, unsigned int frames); /* src/audio.rs, interrupt-safe */

/* Mission 27: DMA interrupt timing, in timebase ticks. Each block lasts 324000 ticks at 60.75 MHz. An interrupt later than one
 * more whole block means the AI restarted the block it last had, so that block played twice. Inferred from time, not observed:
 * the AI has no status for it. mftb only: no calls, no floating point, so link.py's interrupt check still holds. */
#define WFA_BLOCK_TICKS 324000u
static volatile u32 wfa_irqs, wfa_late, wfa_repeat, wfa_worst, wfa_last;
void wiiflash_host_audio_stats(u32 out[4]) {
    out[0] = wfa_irqs; out[1] = wfa_late; out[2] = wfa_repeat; out[3] = wfa_worst;
}

static void wfa_dma_callback(void) {
    u32 now;
    __asm__ volatile ("mftb %0" : "=r" (now));
    if (wfa_irqs) {
        u32 gap = now - wfa_last;
        if (gap > wfa_worst) wfa_worst = gap;
        if (gap > WFA_BLOCK_TICKS + WFA_BLOCK_TICKS / 4) wfa_late++;
        if (gap > WFA_BLOCK_TICKS + WFA_BLOCK_TICKS / 2 + WFA_BLOCK_TICKS / 4) wfa_repeat++;
    }
    wfa_last = now;
    wfa_irqs++;
    unsigned int next = wfa_cur ^ 1u;
    wfa_cur = next;
    wiiflash_audio_fill(wfa_dma[next], WFA_DMA_FRAMES);
    DCFlushRange(wfa_dma[next], WFA_DMA_BYTES);
    AUDIO_InitDMA((u32)wfa_dma[next], WFA_DMA_BYTES);
}

int wiiflash_host_audio_start(void) {
    if (wfa_running) return 0;
    memset(wfa_dma, 0, sizeof wfa_dma);
    DCFlushRange(wfa_dma, sizeof wfa_dma);
    /* libogc 3.1.0 __AIDHandler's non-NULL stack path branches to r3
     * (IRQ 0x19), not the callback in r9. NULL selects its correct mtctr r9
     * path on the kernel IRQ stack. Keep the callback integer-only/bounded. */
    AUDIO_Init(NULL);
    AUDIO_StopDMA();
    AUDIO_SetDSPSampleRate(AI_SAMPLERATE_48KHZ);
    wfa_cur = 0;
    AUDIO_RegisterDMACallback(wfa_dma_callback);
    AUDIO_InitDMA((u32)wfa_dma[0], WFA_DMA_BYTES);
    printf(" [M8 4] Audio DMA: NULL-stack dispatch selected\n"); fflush(stdout);
    AUDIO_StartDMA();
    wfa_running = 1;
    return 0;
}

void wiiflash_host_audio_stop(void) {
    if (!wfa_running) return;
    AUDIO_StopDMA();
    AUDIO_RegisterDMACallback(NULL);
    wfa_running = 0;
}

/* The mixer thread runs above the Ruffle thread so a slow game frame does not
 * starve the audio queue (it sleeps ~4 ms between top-ups). Verified from the
 * installed libogc ("tuxedo" kernel, tuxedo/thread.h + libogc.a disassembly):
 * priorities run 0 (highest) .. 0x7f (lowest), main = 0x3f; std/pthread
 * threads (the Ruffle thread) are created at 0x7f; LWP_SetThreadPriority
 * ignores LWP_THREAD_NULL. So the kernel call is used directly. */
void wiiflash_host_audio_thread_prio(void) {
    KThreadSetPrio(KThreadGetSelf(), 0x30);
}

/* Mission #11: diagnostic watchdog runs above audio (0x30) and Ruffle (0x7f) so
 * it can report a stalled Ruffle thread. It only sleeps, reads counters and prints. */
void wiiflash_host_watchdog_prio(void) {
    KThreadSetPrio(KThreadGetSelf(), 0x20);
}

/* Mission 18: performance report file. Creates a NEW file only (never overwrites),
 * and returns 0 only after every byte was written and close() succeeded; libfat
 * writes its cache to the card in fsync/close. A failed write leaves no partial
 * file behind. Otherwise returns errno. Runs on the player thread after a capture. */
#ifndef O_BINARY
#define O_BINARY 0
#endif
int wiiflash_host_write_new_file(const char *path, const void *data, unsigned int len) {
    const char *p = (const char *)data;
    unsigned int left = len;
    errno = 0;
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_BINARY, 0666);
    if (fd < 0)
        return errno ? errno : EIO;
    while (left) {
        int n = write(fd, p, left);
        if (n <= 0) {
            int e = (n < 0 && errno) ? errno : ENOSPC;
            close(fd);
            unlink(path);
            return e;
        }
        p += n;
        left -= (unsigned int)n;
    }
    /* Tolerated if the device has no fsync: close() below still flushes and reports. */
    (void)fsync(fd);
    errno = 0;
    if (close(fd) != 0) {
        int e = errno ? errno : EIO;
        unlink(path);
        return e;
    }
    struct stat st;
    if (stat(path, &st) != 0 || (unsigned int)st.st_size != len) {
        unlink(path);
        return EIO;
    }
    return 0;
}

/* Called by Rust on panic / allocation failure after printing the reason. Never returns. */
void wiiflash_host_fatal(void) {
    wgx_m1162_reveal(); /* Mission 116.2: FATAL/OOM screens are always visible, also during a silent restart */
    wgx_show_console(1);
    printf("\n FATAL ERROR - note the lines above. Press HOME to exit.\n");
    for (;;) {
        WPAD_ScanPads();
        if (WPAD_ButtonsDown(0) & WPAD_BUTTON_HOME) exit_to_loader();
        wgx_vsync_bounded();
    }
}

/* Mission 31: newlib's mallinfo().arena is NOT the memory malloc holds. libogc's sbrk fills MEM1 first and then
 * moves to MEM2 (0x90...), and newlib's malloc counts the address gap between the end of its MEM1 heap and the
 * start of MEM2 as if it had been allocated (about 230 MiB). uordblks ("in use") includes the same gap. So the
 * real heap is measured from the arena pointers instead: what malloc held when main() started, plus how far
 * sbrk has since moved the low end of each arena (MEM2's moves back down when free() trims the heap). */
static u32 mem_base_arena, mem_base_a1lo, mem_base_a2lo;
static int mem_bases_set;
static void mem_bases(void) {
    if (mem_bases_set) return;
    struct mallinfo mi = mallinfo();
    mem_base_arena = (u32)mi.arena;
    mem_base_a1lo = (u32)SYS_GetArena1Lo();
    mem_base_a2lo = (u32)SYS_GetArena2Lo();
    mem_bases_set = 1;
}
static u32 mem_heap_obtained(void) {
    mem_bases();
    return mem_base_arena + ((u32)SYS_GetArena1Lo() - mem_base_a1lo) + ((u32)SYS_GetArena2Lo() - mem_base_a2lo);
}

/* out[0]=heap malloc really holds (Mission 31: no longer newlib's arena figure, see above), out[1]=bytes in use
 * (heap minus free), out[2]=free inside the heap (all pieces together, not one block),
 * out[3]=MEM1 arena not yet handed out, out[4]=MEM2 arena not yet handed out. Once malloc's heap has moved to
 * MEM2, MEM1's remainder is never used by malloc again. */
void wiiflash_host_mem(unsigned int *out) {
    struct mallinfo mi = mallinfo();
    u32 heap = mem_heap_obtained();
    out[0] = (unsigned int)heap;
    out[2] = (unsigned int)mi.fordblks;
    out[1] = heap > (u32)mi.fordblks ? (unsigned int)(heap - (u32)mi.fordblks) : 0;
    out[3] = (unsigned int)((u32)SYS_GetArena1Hi() - (u32)SYS_GetArena1Lo());
    out[4] = (unsigned int)((u32)SYS_GetArena2Hi() - (u32)SYS_GetArena2Lo());
}

/* Mission 108: the O(1) part of wiiflash_host_mem (no mallinfo): out[0] = unused MEM2 arena (= out[4] above). */
void wiiflash_host_mem_fast(unsigned int *out) {
    out[0] = (unsigned int)((u32)SYS_GetArena2Hi() - (u32)SYS_GetArena2Lo());
}

/* Mission 115 (O2.b): newlib's bytes in use, kept in O(1) by link-time wraps of the five reentrant allocator entry
 * points (link.py: --wrap=_malloc_r,_free_r,_realloc_r,_memalign_r,_calloc_r). newlib's objects call each other
 * (_malloc_r frees the old top, _realloc_r/_memalign_r/_calloc_r call _malloc_r/_free_r), so each wrapper takes
 * newlib's own recursive malloc lock around the real call and counts only at nesting depth 0 (the depth is touched
 * only by the lock holder). Counted: the chunk size in the header before the block (newlib 2.6 malloc: size | flags
 * in the word before the pointer; no mmap on the Wii). Free inside the heap = heap obtained (O(1), M31) - in use,
 * minus a few fencepost / alignment bytes the walk would also not count (the reader subtracts a slack). Anything
 * ambiguous (realloc(p, 0)) sets wf_track_bad and the reader stops using the figure. */
extern void __malloc_lock(struct _reent *r);
extern void __malloc_unlock(struct _reent *r);
void *__real__malloc_r(struct _reent *r, size_t n);
void __real__free_r(struct _reent *r, void *p);
void *__real__realloc_r(struct _reent *r, void *p, size_t n);
void *__real__memalign_r(struct _reent *r, size_t a, size_t n);
void *__real__calloc_r(struct _reent *r, size_t k, size_t n);
static volatile u32 wf_inuse, wf_depth, wf_track_bad, wf_track_ops;
#define WF_CHUNK(p) ((((const u32 *)(p))[-1]) & ~7u)
#ifdef WF_SITES /* Mission 155.1 (B1), development builds only: callers of the live newlib blocks of 1 to 16 KiB */
#define WF_NS 2048
static u32 wf_sites[WF_NS][8];
static void wf_site_add(void *p, size_t n) {
    if (!p || n < 1024 || n >= 16384) return;
    for (int i = 0; i < WF_NS; i++) if (!wf_sites[i][0]) {
        u32 *sp = __builtin_frame_address(0);
        wf_sites[i][1] = n;
        for (int k = 0; k < 6; k++) {
            sp = (u32 *)*sp;
            if ((u32)sp < 0x80004000 || (u32)sp >= 0x94000000 || ((u32)sp & 3)) { for (; k < 6; k++) wf_sites[i][2 + k] = 0; break; }
            wf_sites[i][2 + k] = sp[1];
        }
        wf_sites[i][0] = (u32)p;
        return;
    }
}
static void wf_site_del(void *p) { for (int i = 0; i < WF_NS; i++) if (wf_sites[i][0] == (u32)p) { wf_sites[i][0] = 0; return; } }
int wiiflash_c_site(int i, u32 out[8]) { if (i >= WF_NS) return -1; memcpy(out, wf_sites[i], 32); return wf_sites[i][0] != 0; }
#else
#define wf_site_add(p, n)
#define wf_site_del(p)
int wiiflash_c_site(int i, u32 out[8]) { (void)i; (void)out; return -1; }
#endif
void *__wrap__malloc_r(struct _reent *r, size_t n) {
    __malloc_lock(r);
    wf_depth = wf_depth + 1;
    void *p = __real__malloc_r(r, n);
    wf_depth = wf_depth - 1;
    if (wf_depth == 0 && p) { wf_inuse = wf_inuse + WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; wf_site_add(p, n); }
    __malloc_unlock(r);
    return p;
}
void __wrap__free_r(struct _reent *r, void *p) {
    if (!p) { __real__free_r(r, p); return; }
    __malloc_lock(r);
    if (wf_depth == 0) { wf_inuse = wf_inuse - WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; wf_site_del(p); }
    wf_depth = wf_depth + 1;
    __real__free_r(r, p);
    wf_depth = wf_depth - 1;
    __malloc_unlock(r);
}
void *__wrap__realloc_r(struct _reent *r, void *p, size_t n) {
    __malloc_lock(r);
    u32 old = p ? WF_CHUNK(p) : 0;
    wf_depth = wf_depth + 1;
    void *q = __real__realloc_r(r, p, n);
    wf_depth = wf_depth - 1;
    if (wf_depth == 0) {
        if (q) { wf_inuse = wf_inuse - old + WF_CHUNK(q); wf_track_ops = wf_track_ops + 1; wf_site_del(p); wf_site_add(q, n); }
        else if (p && n == 0) wf_track_bad = 1; /* freed or not depends on newlib's build: stop trusting the count */
    }
    __malloc_unlock(r);
    return q;
}
void *__wrap__memalign_r(struct _reent *r, size_t a, size_t n) {
    __malloc_lock(r);
    wf_depth = wf_depth + 1;
    void *p = __real__memalign_r(r, a, n);
    wf_depth = wf_depth - 1;
    if (wf_depth == 0 && p) { wf_site_add(p, n); wf_inuse = wf_inuse + WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; }
    __malloc_unlock(r);
    return p;
}
void *__wrap__calloc_r(struct _reent *r, size_t k, size_t n) {
    __malloc_lock(r);
    wf_depth = wf_depth + 1;
    void *p = __real__calloc_r(r, k, n);
    wf_depth = wf_depth - 1;
    if (wf_depth == 0 && p) { wf_site_add(p, k * n); wf_inuse = wf_inuse + WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; }
    __malloc_unlock(r);
    return p;
}
/* out[0] = heap malloc holds (M31, O(1)), out[1] = bytes in use (tracked), out[2] = 1 if the count is not to be
 * trusted, out[3] = counted operations since boot. No mallinfo, no allocation. */
void wiiflash_host_mem_tracked(unsigned int *out) {
    out[0] = (unsigned int)mem_heap_obtained();
    out[1] = (unsigned int)wf_inuse;
    out[2] = (unsigned int)wf_track_bad;
    out[3] = (unsigned int)wf_track_ops;
}

/* out[0]=newlib's raw mallinfo().arena (what M30 showed as "malloc arena"), out[1]=the address gap that figure
 * includes, out[2]=1 once malloc's heap has moved to MEM2. */
void wiiflash_host_mem_raw(unsigned int *out) {
    struct mallinfo mi = mallinfo();
    u32 heap = mem_heap_obtained();
    u32 gap = (u32)mi.arena > heap ? (u32)mi.arena - heap : 0;
    out[0] = (unsigned int)mi.arena;
    out[1] = (unsigned int)gap;
    out[2] = (gap > (8u << 20) || (u32)SYS_GetArena2Lo() != mem_base_a2lo) ? 1 : 0;
}

/* Mission 31: the largest single block malloc can give right now, found by asking malloc for blocks and freeing
 * each at once (binary search, 16 KiB steps, about 12 tries). Free memory in pieces is not one block, and a big
 * load needs one block. Uses only malloc/free, so it measures newlib's real behaviour, fragmentation included.
 * While the heap is still in MEM1 a request bigger than MEM1's remainder would make libogc's sbrk move the heap
 * to MEM2 for good, so tries stay inside MEM1's remainder there, and MEM2's unused arena (one untouched block)
 * is reported if larger. Not called every frame: only on load screens and failure screens. */
static unsigned int largest_block_trials(void);
static unsigned int largest_block_walked(int *ok);
/* Mission 46: from the heap walk when it succeeds (no malloc/free trials, so measuring changes nothing in the
 * allocator); the Mission 31 trials otherwise. */
unsigned int wiiflash_host_largest_block(void) {
    int ok = 0;
    unsigned int b = largest_block_walked(&ok);
    return ok ? b : largest_block_trials();
}
static unsigned int largest_block_trials(void) {
    unsigned int raw[3];
    wiiflash_host_mem_raw(raw);
    struct mallinfo mi = mallinfo();
    u32 a1 = (u32)SYS_GetArena1Hi() - (u32)SYS_GetArena1Lo();
    u32 a2 = (u32)SYS_GetArena2Hi() - (u32)SYS_GetArena2Lo();
    u32 slack = 64u << 10;
    u32 hi = raw[2] ? (u32)mi.fordblks + a2 : (a1 > slack ? a1 - slack : 0);
    u32 lo = 0;
    while (hi - lo > (16u << 10)) {
        u32 mid = (lo + (hi - lo) / 2) & ~15u;
        void *p = malloc(mid);
        if (p) {
            free(p);
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if (!raw[2] && a2 > slack && a2 - slack > lo) lo = a2 - slack;
    return (unsigned int)lo;
}

/* ------------------------------------------------------------------ Mission 46: newlib heap walk (C side)
 * The walk itself is Rust (src/heapwalk.rs: same code as the PC unit tests; wii.rs exports wiiflash_heap_walk). C
 * gives it newlib's lock and the heap's boundaries. newlib here is dlmalloc 2.6 (mallocr.c); libogc's sbrk fills MEM1
 * first and moves to MEM2 for good when one request does not fit MEM1's remainder. */
extern void *__malloc_av_[];
extern char *__malloc_sbrk_base;
extern void __malloc_lock(struct _reent *);
extern void __malloc_unlock(struct _reent *);
void wiiflash_malloc_lock(void) { __malloc_lock(_REENT); }
void wiiflash_malloc_unlock(void) { __malloc_unlock(_REENT); }
/* out[0] top chunk, out[1] sbrk base (0xffffffff if malloc never ran), out[2] end of the MEM1 region once the heap is
 * in MEM2 (MEM1's arena low end), out[3] start of the MEM2 region: MEM2's arena low end when main() began (nothing
 * else takes memory from the low end of MEM2 after startup: checked in libogc, libfat, libwiiuse, libbte and
 * libwiikeyboard for Mission 46; the walk verifies it by reaching top exactly). Call with the lock held. */
void wiiflash_heap_bounds(unsigned int *out) {
    mem_bases();
    out[0] = (unsigned int)(uintptr_t)__malloc_av_[2];
    out[1] = (unsigned int)(uintptr_t)__malloc_sbrk_base;
    out[2] = (unsigned int)(uintptr_t)SYS_GetArena1Lo();
    out[3] = mem_base_a2lo;
}

#define WF_CLASSES 24
typedef struct { /* same layout as heapwalk::WfWalk (repr(C)) */
    u32 ok, regions, used, used_n, free_b, free_n, top, big_free, r1, r2;
    u32 cls_b[WF_CLASSES], cls_n[WF_CLASSES], largest[6];
    u32 p_size, p_next, p_next_size, p_prev_free;
    u32 free_hn[5], free_hb[5]; /* Mission 56 */
    u32 big_at, big_next, free4[4], top_at; /* Mission 96 */
    u32 pins[4], pin_sz[4], pin_n; /* Mission 98 */
} wf_walk;
extern void wiiflash_heap_walk(wf_walk *w, void *probe_ptr);

/* Mission 46: libogc's sbrk never returns to MEM1 once malloc's heap has moved to MEM2, so whatever MEM1 still had
 * at that moment was lost for the session (6,096 KiB on the user's Wii in Mission 45). At startup, before any large
 * allocation, MEM1's remainder is handed to malloc once (one malloc, then free), with trimming turned off so free()
 * does not give it straight back. When malloc later moves to MEM2, newlib frees its old MEM1 top chunk into its
 * free lists, where it stays usable. Standard calls only (mallopt, malloc, free). Returns the bytes claimed. */
/* Mission 47: in M46 GCC removed the malloc/free pair below as dead code (allowed for a malloc whose result is only
 * freed; verified in the M46 DOL: main() calls mallopt and never malloc), so nothing was claimed ("MEM1 claim 0 KiB").
 * The pointer now goes through a volatile global, which the compiler must keep; verified in the M47 DOL. */
static u32 mem1_claimed;
static void *volatile mem1_sink;
static u32 mem1_claim(void) {
    u32 a1 = (u32)SYS_GetArena1Hi() - (u32)SYS_GetArena1Lo();
    u32 margin = 64u << 10; /* newlib asks sbrk for the request rounded up to a 4 KiB page (no top pad) */
    if (a1 <= 2 * margin) return 0;
    if (!mallopt(M_TRIM_THRESHOLD, 0x7fffffff)) return 0;
    mem1_sink = malloc(a1 - margin); /* stays inside MEM1: the sbrk request is below MEM1's remainder */
    void *p = mem1_sink;
    if (!p) return 0;
    free(p);
    mem1_sink = NULL;
    return a1 - ((u32)SYS_GetArena1Hi() - (u32)SYS_GetArena1Lo());
}

/* ------------------------------------------------------------------ Mission 47: heap growth and thread trace
 * Linked with -Wl,--wrap=_sbrk_r,--wrap=__syscall_thread_create (link.py): every sbrk newlib makes (it is called with
 * newlib's malloc lock held) and every thread libogc creates for pthread_create (std::thread) pass through here and
 * are recorded in fixed rings: no allocation, no printing, IRQs off only for the few stores. Each record keeps the
 * return addresses of the first frames above it (back-chain walk, every pointer range-checked), the thread, and the
 * play loop / stage (read from Rust atomics by wiiflash_mem_context, which allocates nothing). */
extern void wiiflash_mem_context(u32 *out); /* [loops since boot, stage] */
void *__real__sbrk_r(struct _reent *r, ptrdiff_t incr);
int __real___syscall_thread_create(void *thread, void *(*entry)(void *), void *arg, void *stack_base, size_t stack_size);

#define WF_RA 5
static int wf_ram(u32 a) { return (a >= 0x80000000u && a < 0x81800000u) || (a >= 0x90000000u && a < 0x94000000u); }
/* Return addresses of the callers above the caller of this function's caller, outermost last; 0-filled. */
__attribute__((noinline)) unsigned int wiiflash_backtrace(u32 *out, unsigned int n) {
    u32 *f = (u32 *)__builtin_frame_address(0);
    unsigned int i = 0;
    for (unsigned int k = 0; k < n; k++) out[k] = 0;
    for (unsigned int depth = 0; depth < 40 && i < n; depth++) { /* M150 (D1): 40 (was 24) for 24 return addresses */
        u32 next = f[0];
        if (!wf_ram(next) || (next & 7) || next <= (u32)f || next - (u32)f > (1u << 20)) break;
        f = (u32 *)next;
        u32 ra = f[1];
        if (ra < 0x80003000u || ra >= 0x81800000u || (ra & 3)) break;
        if (depth >= 1) out[i++] = ra; /* depth 0 is the wrapper's own caller frame link */
    }
    return i;
}

#define WF_SBRK_N 48
typedef struct { u32 seq, incr, ret, a1lo, a2lo, thread, loop, stage, ra[WF_RA]; } wf_sbrk_ev;
static wf_sbrk_ev wf_sbrk[WF_SBRK_N];
static u32 wf_sbrk_seq, wf_sbrk_fail;
/* Mission 156 (K): growth that must fail again. libogc's sbrk decides from the request and the arena limits only once
 * the heap is in MEM2 (a success has returned a MEM2 address: it never goes back). While the four limits are the ones
 * of the last refusal, a request at least as big is refused the same way: answered here without the call, the stack walk
 * and the trace entry (physical beta 1.55.2, Run 3 level 10: 93,424 of 94,425 attempts were refused). Any change of a
 * limit (trim, GX region, a smaller request) takes the full path again. */
static u32 wf_sb_in2, wf_sb_no[5], wf_sb_quick;
unsigned int wiiflash_m156_sbrk_quick(void) { return wf_sb_quick; }
void *__wrap__sbrk_r(struct _reent *r, ptrdiff_t incr) {
    if (incr > 0 && wf_sb_in2 && wf_sb_no[0] && (u32)incr >= wf_sb_no[0]) {
        u32 lv = IRQ_Disable();
        int same = wf_sb_no[1] == (u32)SYS_GetArena1Lo() && wf_sb_no[2] == (u32)SYS_GetArena1Hi()
            && wf_sb_no[3] == (u32)SYS_GetArena2Lo() && wf_sb_no[4] == (u32)SYS_GetArena2Hi();
        if (same) { wf_sbrk_fail++; wf_sb_quick++; } /* not in the ring: its sequence numbers stay without gaps */
        IRQ_Restore(lv);
        if (same) { r->_errno = ENOMEM; return (void *)-1; }
    }
    u32 ra[WF_RA], ctx[2];
    wiiflash_backtrace(ra, WF_RA);
    wiiflash_mem_context(ctx);
    void *ret = __real__sbrk_r(r, incr);
    u32 level = IRQ_Disable();
    u32 s = ++wf_sbrk_seq;
    if (ret == (void *)-1) {
        wf_sbrk_fail++;
        wf_sb_no[0] = incr > 0 ? (u32)incr : 0;
        wf_sb_no[1] = (u32)SYS_GetArena1Lo(); wf_sb_no[2] = (u32)SYS_GetArena1Hi();
        wf_sb_no[3] = (u32)SYS_GetArena2Lo(); wf_sb_no[4] = (u32)SYS_GetArena2Hi();
    } else if (incr > 0 && (u32)(uintptr_t)ret >= 0x90000000u) wf_sb_in2 = 1;
    wf_sbrk_ev *e = &wf_sbrk[s % WF_SBRK_N];
    e->seq = s; e->incr = (u32)incr; e->ret = (u32)(uintptr_t)ret;
    e->a1lo = (u32)SYS_GetArena1Lo(); e->a2lo = (u32)SYS_GetArena2Lo();
    e->thread = (u32)(uintptr_t)KThreadGetSelf(); e->loop = ctx[0]; e->stage = ctx[1];
    for (int k = 0; k < WF_RA; k++) e->ra[k] = ra[k];
    IRQ_Restore(level);
    return ret;
}

/* Mission 98: stack high-water marks. A thread created through pthread (std::thread) starts in wf_stk_entry, which
 * fills its own stack below the current frame with a pattern (plain stores, no calls, no allocation) and then runs the
 * real entry. wiiflash_m98_stacks scans from the low end for the first overwritten word: everything below it was
 * never used. The top part of the stack (frames above the fill, about 1 KiB) and a 4 KiB margin at the low end are not
 * filled, so the reported use is an upper bound. Read-only scans; one fixed table of 8 slots. Off with
 * sd:/wiiflash/m98-stack-off.txt or m98-off.txt (wiiflash_m98_stack_paint(0) before the threads start). */
#define WF_STK_N 8
#define WF_STK_PAT 0x5753544Bu
typedef struct { void *(*entry)(void *); void *arg; u32 size, lo, hi, live, done_free, entry_addr; } wf_stk;
static wf_stk wf_stk_tab[WF_STK_N];
static u32 wf_stk_on = 1, wf_stk_seq;
void wiiflash_m98_stack_paint(unsigned int on) { wf_stk_on = on; }
static u32 wf_stk_untouched(const wf_stk *s) {
    const volatile u32 *p = (const volatile u32 *)s->lo, *e = (const volatile u32 *)s->hi;
    while (p < e && *p == WF_STK_PAT) p++;
    return (u32)p - s->lo;
}
__attribute__((noinline)) static void *wf_stk_entry(void *a) {
    wf_stk *s = (wf_stk *)a;
    u32 sp = (u32)__builtin_frame_address(0);
    /* the thread's stack is [top - size, top) with top a little above sp */
    u32 hi = (sp - 1024) & ~7u, lo = (sp - s->size + 4096 + 7) & ~7u;
    if (s->size > 16384 && lo < hi) {
        for (volatile u32 *p = (volatile u32 *)lo; p < (volatile u32 *)hi; p++) *p = WF_STK_PAT;
        s->lo = lo; s->hi = hi;
    }
    void *r = s->entry(s->arg);
    if (s->hi) s->done_free = wf_stk_untouched(s);
    s->live = 0;
    return r;
}
/* Per slot, oldest first: [stack size, bytes never used (upper part excluded), 1 = thread still running, entry]. */
unsigned int wiiflash_m98_stacks(u32 *out, unsigned int n) {
    unsigned int k = 0;
    for (u32 i = 0; i < WF_STK_N && k < n; i++) {
        wf_stk *s = &wf_stk_tab[i];
        if (!s->size || !s->hi) continue;
        out[k * 4] = s->size;
        out[k * 4 + 1] = s->live ? wf_stk_untouched(s) : s->done_free;
        out[k * 4 + 2] = s->live;
        out[k * 4 + 3] = s->entry_addr;
        k++;
    }
    return k;
}

#define WF_THR_N 24
typedef struct { u32 seq, stack, ok, thread, loop, stage, ra[WF_RA]; } wf_thr_ev;
static wf_thr_ev wf_thr[WF_THR_N];
static u32 wf_thr_seq, wf_thr_bytes;
int __wrap___syscall_thread_create(void *thread, void *(*entry)(void *), void *arg, void *stack_base, size_t stack_size) {
    u32 ra[WF_RA], ctx[2];
    wiiflash_backtrace(ra, WF_RA);
    wiiflash_mem_context(ctx);
    /* Mission 98: start the thread in wf_stk_entry (stack fill) when a slot is free */
    wf_stk *slot = 0;
    if (wf_stk_on && stack_size > 16384) {
        u32 lv = IRQ_Disable();
        for (u32 i = 0; i < WF_STK_N; i++) {
            wf_stk *s = &wf_stk_tab[(wf_stk_seq + i) % WF_STK_N];
            if (!s->live) { slot = s; wf_stk_seq += i + 1; break; }
        }
        if (slot) {
            slot->entry = entry; slot->arg = arg; slot->size = (u32)stack_size; slot->lo = slot->hi = 0;
            slot->live = 1; slot->done_free = 0; slot->entry_addr = (u32)(uintptr_t)entry;
        }
        IRQ_Restore(lv);
    }
    int rc = slot ? __real___syscall_thread_create(thread, wf_stk_entry, slot, stack_base, stack_size)
                  : __real___syscall_thread_create(thread, entry, arg, stack_base, stack_size);
    if (slot && rc != 0) slot->live = 0, slot->size = 0;
    u32 level = IRQ_Disable();
    u32 s = ++wf_thr_seq;
    if (rc == 0 && !stack_base) wf_thr_bytes += (u32)stack_size + 1256; /* libogc: one malloc of stack + 1256 */
    wf_thr_ev *e = &wf_thr[s % WF_THR_N];
    e->seq = s; e->stack = (u32)stack_size; e->ok = rc == 0; e->thread = (u32)(uintptr_t)KThreadGetSelf();
    e->loop = ctx[0]; e->stage = ctx[1];
    for (int k = 0; k < WF_RA; k++) e->ra[k] = ra[k];
    IRQ_Restore(level);
    return rc;
}
/* Copies for Rust (sizes in u32 words): totals [sbrk calls, sbrk failures, threads created, thread malloc bytes],
 * then the rings in order (oldest first). Returns the number of events copied. */
void wiiflash_trace_totals(u32 *out) {
    u32 level = IRQ_Disable();
    out[0] = wf_sbrk_seq + wf_sb_quick; out[1] = wf_sbrk_fail; out[2] = wf_thr_seq; out[3] = wf_thr_bytes;
    IRQ_Restore(level);
}
unsigned int wiiflash_trace_sbrk(u32 *out, unsigned int max) { /* 13 words per event */
    u32 level = IRQ_Disable();
    u32 last = wf_sbrk_seq, n = 0;
    u32 first = last > WF_SBRK_N ? last - WF_SBRK_N + 1 : 1;
    if (last - first + 1 > max) first = last - max + 1;
    for (u32 s = first; s <= last && last; s++, n++) memcpy(out + 13 * n, &wf_sbrk[s % WF_SBRK_N], 13 * 4);
    IRQ_Restore(level);
    return n;
}
unsigned int wiiflash_trace_threads(u32 *out, unsigned int max) { /* 11 words per event */
    u32 level = IRQ_Disable();
    u32 last = wf_thr_seq, n = 0;
    u32 first = last > WF_THR_N ? last - WF_THR_N + 1 : 1;
    if (last - first + 1 > max) first = last - max + 1;
    for (u32 s = first; s <= last && last; s++, n++) memcpy(out + 11 * n, &wf_thr[s % WF_THR_N], 11 * 4);
    IRQ_Restore(level);
    return n;
}
unsigned int wiiflash_host_mem1_claimed(void) { return mem1_claimed; }

/* Largest single malloc possible now, from the walk: the biggest free chunk, top, or what one sbrk can still give in
 * top's arena; while the heap is still in MEM1, a request larger than that gets a fresh block in MEM2 instead.
 * Minus newlib's 8 bytes of chunk overhead and alignment. */
static unsigned int largest_block_walked(int *ok) {
    static wf_walk w; /* static: not on the (possibly small) caller's stack; callers are serialised by the UI */
    wiiflash_heap_walk(&w, NULL);
    *ok = w.ok == 1;
    if (!*ok) return 0;
    u32 a1 = (u32)SYS_GetArena1Hi() - (u32)SYS_GetArena1Lo();
    u32 a2 = (u32)SYS_GetArena2Hi() - (u32)SYS_GetArena2Lo();
    /* Mission 52: not top + room. newlib's malloc_extend_top asks sbrk for the WHOLE request (nb + MINSIZE, rounded
     * up to a 4 KiB page), so one sbrk can give at most the room's whole pages - 16; before M52 the Stick Madness 2
     * FATAL screen showed "largest 1410" (top 807 + MEM2 603 KiB) where the real limit was an 847 KiB free chunk.
     * Same formula as heapwalk.rs largest_from (unit-tested there). */
    u32 b = w.big_free;
    if (w.top > b) b = w.top;
    u32 room = w.regions == 2 ? a2 : a1;
    u32 s = (room & ~4095u) > 16 ? (room & ~4095u) - 16 : 0;
    if (s > b) b = s;
    if (w.regions == 1) {
        u32 s2 = (a2 & ~4095u) > 16 ? (a2 & ~4095u) - 16 : 0;
        if (s2 > b) b = s2;
    }
    return b > 16 ? (b - 16) & ~7u : 0;
}
unsigned int wiiflash_host_thread(void) { return (unsigned int)(uintptr_t)KThreadGetSelf(); }

/* Mission 100: exception report that survives a broken stack chain.
 * The owner's M99 LTO "DSI" screen was a SECOND fault inside libogc's own reporter (__libogc_panic's stack walk,
 * PC 8085b3a4 lwz r4,4(r31)): the faulting thread's back chain held 0x43300000 at depth 6, the walk dereferenced
 * it, and the nested report replaced the first one, so the original PC, LR, DAR and DSISR were lost.
 * wf_panic runs first (libogc's PPCExcptCurPanicFn hook, called by PPCExcptDefaultHandler with the saved context;
 * no heap, no files, no locks): it records the original values, follows the chain only through words that point
 * into RAM, upward, word-aligned and fewer than 32 frames, and at the first bad link writes the address of two
 * static marker frames there (LR 0xdead00nn = the chain broke at depth nn, then LR = the bad value itself, then the
 * terminator), so libogc's unchanged report completes: registers, the original PC/DAR/DSISR, the valid frames, the
 * markers, the code dump. The thread is dead at this point; its stack is only read by the report. */
static PPCExcptPanicFn wf_prev_panic;
volatile u32 wf_excpt_info[8]; /* exid, pc, lr, r1, dar, dsisr, depth broken (0 = intact), bad value */
static u32 wf_mark[4] __attribute__((aligned(8)));
static int wf_xram(u32 a) {
    return (a >= 0x80000000u && a < 0x81800000u) || (a >= 0x90000000u && a < 0x94000000u);
}
static void wf_panic(unsigned exid, PPCContext *ctx) {
    u32 dar, dsisr;
    __asm__ volatile("mfdar %0" : "=r"(dar));
    __asm__ volatile("mfdsisr %0" : "=r"(dsisr));
    wf_excpt_info[0] = exid; wf_excpt_info[1] = ctx->pc; wf_excpt_info[2] = ctx->lr; wf_excpt_info[3] = ctx->gpr[1];
    wf_excpt_info[4] = dar; wf_excpt_info[5] = dsisr; wf_excpt_info[6] = 0; wf_excpt_info[7] = 0;
    u32 p = ctx->gpr[1];
    if (wf_xram(p) && !(p & 3)) {
        for (u32 d = 1; d < 32; d++) {
            u32 next = *(volatile u32 *)p;
            if (next == 0 || next == 0xffffffffu) break; /* properly terminated */
            if (!wf_xram(next) || (next & 3) || next <= p || !wf_xram(next + 4)) {
                wf_excpt_info[6] = d; wf_excpt_info[7] = next;
                wf_mark[0] = (u32)&wf_mark[2]; wf_mark[1] = 0xdead0000u | d;
                wf_mark[2] = 0xffffffffu; wf_mark[3] = next;
                *(volatile u32 *)p = (u32)&wf_mark[0];
                break;
            }
            p = next;
        }
    }
    if (wf_prev_panic) wf_prev_panic(exid, ctx);
    for (;;) ;
}

/* Mission 111: the loader's argv[0] (the Homebrew Channel passes sd:/apps/<folder>/boot.dol), copied once at start-up
 * (bounded) so SWFii finds its own app folder (themes/, browser/, mapping/) whatever the folder is called. */
static char wf_argv0[256];
const char *wiiflash_host_argv0(void) { return wf_argv0; }
/* Mission 116: argv[1] (the self-relaunch hand-off, src/m116.rs), copied once at start-up (bounded). */
static char wf_argv1[512];
const char *wiiflash_host_argv1(void) { return wf_argv1; }
/* Mission 152 (C2): start-up after a clean restart, before the SD card is mounted (the Mission 116.1 watchdog and the log
 * begin only after it): a step that does not finish is named on the TV instead of a silent black screen. Display only:
 * nothing is aborted, and the start-up goes on if the step returns after all. */
static volatile unsigned int wf_boot_step; /* 1 IOS (before main), 2 video/GX, 3 GameCube pads, 4 Wii Remotes, 5 SD/USB, 6 done */
/* Mission 155.1 (A2): the watch now begins before libogc's first IOS request (__wrap_SYS_PreMain), and a start-up that
 * stays stuck ends by itself: after the text, SWFii goes back to the loader it came from. Only after a clean restart. */
static lwp_t wf_boot_watcher = LWP_THREAD_NULL;
static u8 wf_boot_stack[16u << 10] __attribute__((aligned(32)));
static const u8 wf_boot_text_s[6] = { 0, 10, 10, 20, 20, 45 }; /* text after; the way out WF_BOOT_LEAVE_S later */
#define WF_BOOT_LEAVE_S 15
static void wf_boot_leave(void) {
    if (*(volatile u32 *)0x80001804 != 0x53545542 || *(volatile u32 *)0x80001808 != 0x48415858) return; /* no loader to go to */
    IRQ_Disable();
    *(volatile u32 *)0xCC003004 = 0;
    LCDisable();
    ((void (*)(void))0x80001800)();
}
static void *wf_boot_watch(void *arg) {
    static const char *const names[6] = { "", "console software (IOS)", "video", "GameCube controllers", "Wii Remotes", "SD card / USB drive" };
    (void)arg;
    unsigned int seen = 0;
    u64 t = gettime();
    int told = 0;
    for (;;) {
        unsigned int k = wf_boot_step;
        if (k >= 6) return NULL;
        if (k != seen) { seen = k; t = gettime(); told = 0; }
        u64 el = gettime() - t;
        if (!told && k && el > secs_to_ticks(wf_boot_text_s[k])) {
            told = 1;
            int stub = *(volatile u32 *)0x80001804 == 0x53545542 && *(volatile u32 *)0x80001808 == 0x48415858;
            if (k <= 2) wgx_m1551_bare_console(); /* no picture exists yet, and the main thread will not make one */
            else { wgx_m1162_reveal(); wgx_m1161_force_console(); }
            printf("\n\n  SWFii restarted, but this start-up step does not finish:\n  %s\n"
                   "  Your saves were written before the restart.\n"
                   "  %s\n", names[k], stub ? "Going back to the Homebrew Channel in 15 seconds..." : "Hold the Wii's POWER button for 4 seconds to switch it off.");
            fflush(stdout);
        }
        if (told && el > secs_to_ticks(wf_boot_text_s[k] + WF_BOOT_LEAVE_S)) wf_boot_leave();
        usleep(20000);
    }
}
extern void __real_SYS_PreMain(void);
void __wrap_SYS_PreMain(void) {
    const struct __argv *a = __system_argv;
    if (a && a->argvMagic == ARGV_MAGIC && a->argc > 1 && a->argv && a->argv[1] && !strncmp(a->argv[1], "swfii-m116 ", 11) && !strstr(a->argv[1], " h52=0")) {
        wf_boot_step = 1;
        if (LWP_CreateThread(&wf_boot_watcher, wf_boot_watch, NULL, wf_boot_stack, sizeof wf_boot_stack, 0x60) < 0) wf_boot_watcher = LWP_THREAD_NULL;
    }
#ifdef SWFII_DEV_INPUT
    if (wf_boot_step && strstr(a->argv[1], " tb=1")) for (;;) usleep(1000000); /* development builds: a start that hangs here */
#endif
    __real_SYS_PreMain();
    if (wf_boot_step) wf_boot_step = 2;
}
static int wf_restart; /* Mission 117: started by a Mission 116 clean restart */

int main(int argc, char **argv) {
    if (argc > 0 && argv && argv[0]) {
        unsigned int i = 0;
        for (; i + 1 < sizeof(wf_argv0) && argv[0][i]; i++) wf_argv0[i] = argv[0][i];
        wf_argv0[i] = 0;
    }
    if (argc > 1 && argv && argv[1]) {
        unsigned int i = 0;
        for (; i + 1 < sizeof(wf_argv1) && argv[1][i]; i++) wf_argv1[i] = argv[1][i];
        wf_argv1[i] = 0;
    }
    mem_bases(); /* Mission 31: before any of WiiFlash's own allocations */
    {   /* Mission 116.1 (H4): started by a clean restart (hand-off in argv[1])? Its switches (gxr=0: no start-up GP reset,
         * gxw=0: libogc's unbounded waits) apply from wgx_init on, before the SD card is mounted. */
        int restart = strncmp(wf_argv1, "swfii-m116 ", 11) == 0;
        wgx_m1161_set_restart(restart, !(restart && strstr(wf_argv1, " gxr=0")));
        if (restart && strstr(wf_argv1, " gxw=0")) wgx_m1161_set_bounded(0);
        /* Mission 116.2 (S2): black until the first game-list frame, unless the old process had
         * m1162-show-restart-text.txt or m1162-off.txt (txt=1).
         * Mission 117 (B1): a first boot from the loader is black too, until the first game-list frame; its switches
         * are read once the SD card is mounted (below) and then show the text written so far. */
        wf_restart = restart;
        wgx_m1162_set_silent_boot(restart ? !strstr(wf_argv1, " txt=1") : 1);
    }
    if (PPCExcptCurPanicFn != wf_panic) { wf_prev_panic = PPCExcptCurPanicFn; PPCExcptCurPanicFn = wf_panic; } /* Mission 100 */
    if (wgx_init() != 0) {
        wgx_m1162_reveal(); /* Mission 116.2: an error screen is always visible */
        printf(" FAIL: GX FIFO allocation failed\n");
        for (;;) wgx_vsync_bounded();
    }
    printf(" [M8 1] GX/video ready\n"); fflush(stdout);
    wf_boot_step = 3; /* the watch runs since __wrap_SYS_PreMain (Mission 155.1) */
    PAD_Init();
    wf_boot_step = 4;
    printf(" [M138 start] GameCube pads ready; Wii Remotes (WPAD_Init)...\n"); fflush(stdout); /* Mission 138 (C) */
    WPAD_Init();
    WPAD_SetDataFormat(0, WPAD_FMT_BTNS_ACC_IR);
    WPAD_SetDataFormat(1, WPAD_FMT_BTNS_ACC_IR); /* Mission 89: Wii Remote 2 (Player 2), same report format as Remote 1 */
    unsigned int w, h;
    wgx_dims(&w, &h);
    WPAD_SetVRes(0, w, h);

    printf(" [M8 2] Wii Remote ready\n"); fflush(stdout);
    printf("\n " SWFII_BANNER "\n Mounting SD/USB...\n"); fflush(stdout); /* M138 (C): visible before a hang in the mount */ /* Mission 116.1 (H9): -DSWFII_BANNER from VERSION.toml (link.py) */
    wf_boot_step = 5;
    int storage = fatInitDefault();
    wf_boot_step = 6;
    if (wf_boot_watcher != LWP_THREAD_NULL) LWP_JoinThread(wf_boot_watcher, NULL); /* ends within 20 ms */
    if (!storage) {
        printf(" FAIL: no SD card or USB drive could be mounted (stage: 0 startup)\n");
        wiiflash_host_fatal(); /* shows the text (Mission 116.2 reveal) */
    }
    if (!wf_restart) {
        /* Mission 117 (B3): m117-show-boot-text.txt (or m117-silent-boot-off.txt / m117-off.txt) = the start-up text is
         * visible as before Mission 117; every line printed so far is on the console already. */
        struct stat st;
        if (stat("sd:/wiiflash/m117-show-boot-text.txt", &st) == 0 || stat("sd:/wiiflash/m117-silent-boot-off.txt", &st) == 0
            || stat("sd:/wiiflash/m117-off.txt", &st) == 0)
            wgx_m1162_reveal();
    }

    /* Mission 46: give MEM1's remainder to malloc now, so it is not lost when the heap moves to MEM2. */
    mem1_claimed = mem1_claim();
    printf(" [M47] MEM1 remainder handed to malloc: %u KiB\n", mem1_claimed / 1024); fflush(stdout);
    {
        /* Mission 46 self-check: the heap walk must cover exactly the heap measured from the arena pointers. */
        static wf_walk w;
        unsigned int hm[5];
        wiiflash_heap_walk(&w, NULL);
        wiiflash_host_mem(hm);
        printf(" [M47] heap walk %s: regions %u, walked %u KiB of %u KiB heap; in use %u KiB (mallinfo %u), free %u KiB + top %u\n",
               w.ok == 1 ? "ok" : "FAILED", w.regions, (w.r1 + w.r2) / 1024, hm[0] / 1024, w.used / 1024, hm[1] / 1024,
               w.free_b / 1024, w.top / 1024);
        fflush(stdout);
    }

    /* Explicit Rust heap budget: everything still available to malloc, minus a
     * 4 MiB reserve for libogc/libfat/WPAD and C-side allocations. */
    unsigned int m[5];
    wiiflash_host_mem(m);
    unsigned int avail = m[2] + m[3] + m[4];
    unsigned int reserve = 4u << 20;
    unsigned int budget = avail > reserve ? avail - reserve : 0;

    printf(" [M8 3] Storage ready; entering Rust runtime\n"); fflush(stdout);
    unsigned int failed = wiiflash_player_run(budget);
    {
        /* Mission 116: a clean restart prepared by the player thread (src/m116.rs) */
        unsigned int plan[4];
        if (!failed && wiiflash_m116_plan(plan)) wiiflash_m116_go(plan, 0);
    }

    if (failed) wgx_m1162_reveal(); /* Mission 117 (B2): an error end is visible, also before the first list frame */
    wgx_show_console(1);
    printf("\x1b[2J\x1b[1;1H");
    printf(" TLS tables live=%u keys in use=%u\n",
           (unsigned)wiiflash_tls_live_tables(), (unsigned)wiiflash_tls_keys_in_use());
    printf(" SWFii finished (%s). Returning to the Homebrew Channel.\n", failed ? "with errors" : "OK");
    if (failed) {
        printf(" Press HOME to exit.\n");
        for (;;) {
            WPAD_ScanPads();
            if (WPAD_ButtonsDown(0) & WPAD_BUTTON_HOME) break;
            wgx_vsync_bounded();
        }
    }
    /* Mission 122 (hbcexit): started without the Homebrew Channel's stub (a forwarder channel): libogc's exit() would go
       to the Wii Menu. The full shutdown (storage unmounted, audio, GX) and then the Homebrew Channel by title ID. With
       the stub, the exit below is unchanged. */
    if (wiiflash_m122_hbcexit_on && !m122_stub_present()) wiiflash_m116_go(NULL, 0);
    wfn_shutdown();
    WPAD_Shutdown();
    wgx_m1161_stop_tick(); /* Mission 116.1: no periodic alarm during libogc's reset (exit after main returns) */
    return 0;
}

/* Mission 57: hooks for the Rust GX DMA region (src/dmaregion.rs). The region grows down from the top of the MEM2
 * arena by lowering Arena2Hi, which libogc's sbrk respects, and raises it again when its lowest block is freed. Every
 * call happens between wiiflash_m57_irq_off and wiiflash_m57_irq_restore, like sbrk's own arena updates. libogc moves
 * Arena2Hi elsewhere only at init (Bluetooth physbusif_init, USBStorage_Initialize) and once in NetCreateHeap (bridge),
 * each time downward with interrupts off; the region notices that and stops growing (falls back to malloc). */
unsigned int wiiflash_m57_a2lo(void) { return (u32)SYS_GetArena2Lo(); }
unsigned int wiiflash_m57_a2hi(void) { return (u32)SYS_GetArena2Hi(); }
void wiiflash_m57_set_a2hi(unsigned int v) { SYS_SetArena2Hi((void *)v); }
unsigned int wiiflash_m57_irq_off(void) { return IRQ_Disable(); }
void wiiflash_m57_irq_restore(unsigned int level) { IRQ_Restore(level); }

/* Mission 98: newlib's own malloc_trim after a game's unload and before a load (src/m98.rs). WiiFlash turned the
 * automatic trim off at startup (M46 mem1_claim), so the top chunk a game grew in MEM2 was never given back, and newlib
 * cannot serve one request from top and the MEM2 room together (it asks sbrk for the whole request). malloc_trim
 * releases top's whole pages beyond pad with sbrk(-n) (libogc lowers Arena2Lo; it refuses to go below MEM2's start)
 * under newlib's lock. Only while the heap is in MEM2 (in MEM1 the claim of M46 must stay in the bins). Returns the
 * bytes MEM2's arena got back. */
unsigned int wiiflash_m98_trim(unsigned int pad) {
    if ((u32)(uintptr_t)__malloc_av_[2] < 0x90000000u) return 0;
    u32 before = (u32)SYS_GetArena2Lo();
    malloc_trim(pad);
    u32 after = (u32)SYS_GetArena2Lo();
    return before > after ? before - after : 0;
}

/* Mission 104: sampling profiler for Record Performance (src/wprof.rs; OFF unless SD:/wiiflash/m104-profiler.txt
 * exists). A libogc tick task (decrementer interrupt, KTickTaskRun) records the interrupted program counter and link
 * register of the player thread. When the interrupt is taken, the kernel's IRQ entry has already saved the interrupted
 * thread's pc (SRR0) and lr into its KThread context (SPRG2 = that thread). The sample function runs in interrupt
 * context: integer-only, no calls, no allocation, no locks, bounded (link.py checks the instructions). The buffer is
 * given by Rust once and never freed (so no sample can land in freed memory); when it is full, samples are counted as
 * dropped. Other threads (mixer, idle, bridge) are counted, not stored. */
#include <tuxedo/tick.h>
static KTickTask wfp_task;
static u32 *volatile wfp_buf;
static volatile u32 wfp_cap, wfp_n, wfp_total, wfp_other, wfp_dropped, wfp_active;
static KThread *volatile wfp_thread;
/* Mission 123 (B3): words per sample. 2 = pc, lr (M104). More = pc, lr, then the return addresses of up to
 * (stride - 2) stack frames from the interrupted thread's back chain (r1), for inclusive (caller) attribution. Every
 * frame pointer is checked before it is read: 8-byte aligned, inside MEM1 or MEM2, above the previous one and less
 * than 1 MiB above it (a stack); the walk stops at the first one that fails and the rest of the sample is zeroed. */
static volatile u32 wfp_stride = 2;
#define WFP_OK(a) ((((a) & 7u) == 0) && (((a) >= 0x80000000u && (a) < 0x817FFFF0u) || ((a) >= 0x90000000u && (a) < 0x93FFFFF0u)))

void wiiflash_prof_sample(KTickTask *t) {
    (void)t;
    KThread *self = KThreadGetSelf();
    u32 n = wfp_n;
    wfp_total = wfp_total + 1;
    if (self != wfp_thread) { wfp_other = wfp_other + 1; return; }
    if (n >= wfp_cap) { wfp_dropped = wfp_dropped + 1; return; }
    u32 st = wfp_stride;
    volatile u32 *b = wfp_buf + n * st; /* volatile: no memset/memcpy calls from the compiler (interrupt context) */
    b[0] = self->ctx.pc;
    b[1] = self->ctx.lr;
    u32 k = 2;
    u32 sp = self->ctx.gpr[1];
    if (WFP_OK(sp)) {
        while (k < st) {
            u32 next = *(volatile u32 *)sp;
            if (!WFP_OK(next) || next <= sp || next - sp > 0x100000u) break;
            b[k] = *(volatile u32 *)(next + 4);
            k = k + 1;
            sp = next;
        }
    }
    while (k < st) { b[k] = 0; k = k + 1; }
    wfp_n = n + 1;
}

/* Mission 123: words per sample for the NEXT start (2..16; anything else = 2). Takes effect inside
 * wiiflash_prof_start, after any active run is stopped and with interrupts off, so a running sampler never sees a
 * stride that does not match its cap. */
static volatile u32 wfp_stride_next = 2;
void wiiflash_prof_set_stride(unsigned int s) { wfp_stride_next = (s >= 2 && s <= 16) ? s : 2; }

/* Called on the player thread (the thread to sample). buf holds 2 * cap words. A run still active (a capture ended
 * without stop) is stopped first. Returns 0. */
int wiiflash_prof_start(unsigned int *buf, unsigned int cap, unsigned int period_us) {
    if (wfp_active) { KTickTaskStop(&wfp_task); wfp_active = 0; }
    u32 level = IRQ_Disable();
    wfp_stride = wfp_stride_next;
    wfp_buf = buf; wfp_cap = cap; wfp_n = 0; wfp_total = 0; wfp_other = 0; wfp_dropped = 0;
    wfp_thread = KThreadGetSelf();
    IRQ_Restore(level);
    u64 ticks = PPCUsToTicks(period_us ? period_us : 1000);
    wfp_active = 1;
    KTickTaskStart(&wfp_task, wiiflash_prof_sample, ticks, ticks);
    return 0;
}

/* Stops sampling (no-op when not running). out: samples stored, ticks seen, other-thread ticks, dropped (full). */
void wiiflash_prof_stop(unsigned int *out) {
    if (wfp_active) { KTickTaskStop(&wfp_task); wfp_active = 0; }
    u32 level = IRQ_Disable();
    out[0] = wfp_n; out[1] = wfp_total; out[2] = wfp_other; out[3] = wfp_dropped;
    IRQ_Restore(level);
}

/* Mission 105: the PowerPC time base (libogc gettime is inline): the Record Performance profile-scope clock
 * (ruffle_core::wiiflash_profile::scope_now_ns; 60.75 MHz ticks, no division). Callable from any thread, no IRQ use. */
u64 wiiflash_m105_timebase(void) { return gettime(); }

/* Mission 146 (K): CLOCK_MONOTONIC (Rust std::time::Instant) without 64-bit division. libogc converts the timebase to
 * seconds + nanoseconds with two libgcc 64-bit divisions (__udivdi3 + __umoddi3: about 0.5 % of SM63/JFC samples on the
 * Wii, from Instant::now in the renderer, the 2000-action timeout check, tick, preload). Here: seconds = floor(t / D)
 * through an exact 64x64 multiply-high by floor(2^64 / D) and one correction step (the estimate is q or q - 1), then
 * nanoseconds = floor(r * 4000 / 243) (D = 60,750,000 ticks per second: 1e9 / D = 4000 / 243) with 32-bit hardware
 * divides only (r = a * 243 + b). Exact floor values (startup self-test against the 64-bit divisions, counted).
 * Other clocks: libogc unchanged. Switch: wiiflash_m146_clock_set(0) = libogc for every clock (m146-clock-off.txt). */
#include <time.h>
int __real___syscall_clock_gettime(clockid_t clock_id, struct timespec *tp);
static int m146_clock_on = 1;
static u32 m146_clock_stats[6]; /* calls, self-test values, self-test mismatches, other clocks, base checks, base mismatches */
static int m146_clock_fixed; /* an Instant was read (or the switch applied): see wiiflash_m146_clock_set */
#define M146_TB 60750000u
static inline u64 m146_mulhi64(u64 a, u64 b) {
    u32 a0 = (u32)a, a1 = (u32)(a >> 32), b0 = (u32)b, b1 = (u32)(b >> 32);
    u64 p00 = (u64)a0 * b0, p01 = (u64)a0 * b1, p10 = (u64)a1 * b0, p11 = (u64)a1 * b1;
    u64 mid = (p00 >> 32) + (u32)p01 + (u32)p10;
    return p11 + (p01 >> 32) + (p10 >> 32) + (mid >> 32);
}
static inline void m146_ticks_to_ts(u64 t, u32 *sec_hi, u32 *sec_lo, u32 *nsec) {
    /* floor(2^64 / D) = 303,650,108,209 (2^64 = D * 303650108209 + 12,801,616) */
    u64 q = m146_mulhi64(t, 303650108209ull);
    u64 r = t - q * M146_TB;
    while (r >= M146_TB) { q++; r -= M146_TB; }
    u32 rr = (u32)r, a = rr / 243u, b = rr % 243u;
    *sec_hi = (u32)(q >> 32); *sec_lo = (u32)q;
    *nsec = a * 4000u + (b * 4000u) / 243u;
}
/* Applied when no Instant was read yet, or when the self-test found libogc's base equal to ours (then switching cannot
 * make Instant jump); otherwise the first choice stays. */
void wiiflash_m146_clock_set(int on) {
    if (!m146_clock_fixed || (m146_clock_stats[4] > 0 && m146_clock_stats[5] == 0)) m146_clock_on = on != 0;
    m146_clock_fixed = 1;
}
void wiiflash_m146_clock_stats(u32 out[6]) { for (int i = 0; i < 6; i++) out[i] = m146_clock_stats[i]; }
/* Self-test: the conversion against plain 64-bit division for edge and spread values (counted, never fatal). */
void wiiflash_m146_clock_selftest(void) {
    static const u64 fixed[] = {0, 1, M146_TB - 1, M146_TB, M146_TB + 1, 242, 243, 244, 0xffffffffull, 0x100000000ull,
                                0xffffffffffffffffull, 0xfffffffffffffffeull, 0x8000000000000000ull, 123456789012345ull};
    u32 n = 0, bad = 0;
    u64 x = 0x9E3779B97F4A7C15ull;
    for (u32 i = 0; i < 14 + 2000; i++) {
        u64 t;
        if (i < 14) t = fixed[i];
        else { x ^= x << 13; x ^= x >> 7; x ^= x << 17; t = (i & 1) ? x : (x >> (i % 40)); }
        u32 sh, sl, ns;
        m146_ticks_to_ts(t, &sh, &sl, &ns);
        u64 s = t / M146_TB, rem = t % M146_TB;
        u32 ns_ref = (u32)((rem * 4000ull) / 243ull);
        n++;
        if ((((u64)sh << 32) | sl) != s || ns != ns_ref) bad++;
    }
    m146_clock_stats[1] = n;
    m146_clock_stats[2] = bad;
    /* Same base as libogc's CLOCK_MONOTONIC: libogc before <= ours <= libogc after (nanoseconds). */
    for (int k = 0; k < 8; k++) {
        struct timespec a, b;
        u32 sh, sl, ns;
        __real___syscall_clock_gettime(CLOCK_MONOTONIC, &a);
        m146_ticks_to_ts(gettime(), &sh, &sl, &ns);
        __real___syscall_clock_gettime(CLOCK_MONOTONIC, &b);
        u64 ta = (u64)a.tv_sec * 1000000000ull + (u64)a.tv_nsec, tb = (u64)b.tv_sec * 1000000000ull + (u64)b.tv_nsec;
        u64 to = ((((u64)sh << 32) | sl)) * 1000000000ull + ns;
        m146_clock_stats[4]++;
        if (to < ta || to > tb) m146_clock_stats[5]++;
    }
}
int __wrap___syscall_clock_gettime(clockid_t clock_id, struct timespec *tp) {
    m146_clock_fixed = 1;
    if (m146_clock_on && clock_id == CLOCK_MONOTONIC && tp) {
        m146_clock_stats[0]++;
        u32 sh, sl, ns;
        m146_ticks_to_ts(gettime(), &sh, &sl, &ns);
        tp->tv_sec = (time_t)(((u64)sh << 32) | sl);
        tp->tv_nsec = (long)ns;
        return 0;
    }
    m146_clock_stats[3]++;
    return __real___syscall_clock_gettime(clock_id, tp);
}

/* Mission 130 (A2, census builds only): return addresses of the calling chain from the PowerPC SysV back chain
 * (every non-leaf function stores its LR at 4(caller frame) and links frames at 0(r1)). out[k] = return address into
 * the k-th caller above the caller of this function. Stops at a null, misaligned, non-increasing or out-of-RAM link.
 * Reads only; no allocation. */
int wiiflash_m130_bt(unsigned int *out, int n) {
    unsigned int *fp = (unsigned int *)__builtin_frame_address(0);
    int k = 0;
    fp = (unsigned int *)fp[0];
    while (k < n) {
        unsigned int a = (unsigned int)fp;
        if (!a || (a & 3) || !((a >= 0x80000000u && a < 0x81800000u) || (a >= 0x90000000u && a < 0x94000000u))) break;
        unsigned int *next = (unsigned int *)fp[0];
        unsigned int b = (unsigned int)next;
        if (b <= a || (b & 3) || !((b >= 0x80000000u && b < 0x81800000u) || (b >= 0x90000000u && b < 0x94000000u))) break;
        out[k++] = next[1];
        fp = next;
    }
    return k;
}

/* Mission 154: square roots with Broadway's frsqrte estimate. Broadway has no square-root instruction; the library
 * versions find the result bit by bit (25 rounds for f32, 53 for f64). Here: estimate (error below 1/32), Newton steps
 * with fused multiply-add, one residual correction (two for f64). The results are the correctly rounded ones, bit for
 * bit the same as before (research-sqrt/t.rs: every f32 mantissa, 306 million f64 values, with a worst-case estimate).
 * Zero, negative, subnormal, very large/small, infinite and NaN inputs take the library version. The start-up self-test
 * compares with the library on the console itself; any difference turns this off. m154-off.txt / m154-sqrt-off.txt. */
float __real_sqrtf(float x);
double __real_sqrt(double x);
static int m154_sqrt_on = 0; /* set by wiiflash_m154_sqrt_set after the self-test */
static u32 m154_sqrt_stats[2]; /* self-test values, differences */
static inline double m154_rsqrte(double x) { double y; __asm__("frsqrte %0,%1" : "=d"(y) : "d"(x)); return y; }
static inline double m154_fma(double a, double c, double b) { double r; __asm__("fmadd %0,%1,%2,%3" : "=d"(r) : "d"(a), "d"(c), "d"(b)); return r; }
static inline double m154_fnms(double a, double c, double b) { double r; __asm__("fnmsub %0,%1,%2,%3" : "=d"(r) : "d"(a), "d"(c), "d"(b)); return r; } /* b - a*c */
static inline double m154_step(double d, double y) { return m154_fma(m154_fnms(d * y, y, 1.0), 0.5 * y, y); }
static inline float m154_sqrtf(float x) {
    double d = x, y = m154_rsqrte(d);
    y = m154_step(d, y); y = m154_step(d, y); y = m154_step(d, y);
    double s = d * y;
    return (float)m154_fma(0.5 * y, m154_fnms(s, s, d), s);
}
static inline double m154_sqrtd(double d) {
    double y = m154_rsqrte(d);
    y = m154_step(d, y); y = m154_step(d, y); y = m154_step(d, y); y = m154_step(d, y);
    double s = d * y, h = 0.5 * y;
    s = m154_fma(h, m154_fnms(s, s, d), s);
    return m154_fma(h, m154_fnms(s, s, d), s);
}
float __wrap_sqrtf(float x) {
    if (m154_sqrt_on && x >= 1.17549435e-38f && x <= 3.40282347e+38f) return m154_sqrtf(x);
    return __real_sqrtf(x);
}
double __wrap_sqrt(double x) {
    if (m154_sqrt_on && x >= 1e-270 && x <= 1e300) return m154_sqrtd(x);
    return __real_sqrt(x);
}
void wiiflash_m154_sqrt_set(int on) {
    union { u32 u; float f; } a, b, c;
    union { u64 u; double d; } p, q, r;
    u64 x = 0x9E3779B97F4A7C15ull;
    u32 n = 0, bad = 0;
    for (u32 i = 0; i < 1500; i++) {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        a.u = (1u + (u32)(x >> 40) % 254u) << 23 | ((u32)x & 0x7FFFFFu);
        p.u = (u64)(200u + (u32)(x >> 33) % 1600u) << 52 | (x & 0xFFFFFFFFFFFFFull);
        if (i & 1) { q.u = (1023ull << 52) | (x & 0xFFFFFFFFFFFFFull); p.d = q.d * q.d; p.u += (i >> 1) % 5; p.u -= 2; }
        b.f = m154_sqrtf(a.f); c.f = __real_sqrtf(a.f);
        q.d = m154_sqrtd(p.d); r.d = __real_sqrt(p.d);
        n += 2; bad += (b.u != c.u) + (q.u != r.u);
    }
    m154_sqrt_stats[0] = n; m154_sqrt_stats[1] = bad;
    m154_sqrt_on = on && !bad;
}
void wiiflash_m154_sqrt_stats(u32 *o) { o[0] = m154_sqrt_stats[0]; o[1] = m154_sqrt_stats[1]; o[2] = (u32)m154_sqrt_on; }

/* ------------------------------------------------------------------ Mission 156 (L): crash report writer
 * Called on the short-lived writer thread of the FATAL screen only. No allocation here; `step` tells the waiting screen
 * how far it got (1 open, 2 write, 3 close). Returns 0 or the error code (1000 + bytes written when cut short). */
/* Mission 156 (L): the crash-report writer on a given stack (nothing is allocated for it here) */
int wiiflash_m156_start(void *(*entry)(void *), void *arg, void *stack, unsigned int bytes) {
    static lwp_t t = LWP_THREAD_NULL;
    return LWP_CreateThread(&t, entry, arg, stack, bytes, 0x40);
}
unsigned int wiiflash_m156_thread(void) { return (u32)(uintptr_t)KThreadGetSelf(); }
void wiiflash_m156_park(void) { for (;;) usleep(1000000); }
unsigned int wiiflash_m156_crash_write(const char *path, const unsigned char *text, unsigned int len, volatile u32 *step) {
    *step = 1;
    int f = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (f < 0 && errno == ENOENT) { /* the folder is missing: a new card */
        mkdir("sd:/wiiflash", 0777);
        mkdir("sd:/wiiflash/diagnostics", 0777);
        f = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    }
    if (f < 0) return errno ? (u32)errno : 999;
    *step = 2;
    int n = write(f, text, len), e = errno;
    *step = 3;
    int c = close(f);
    if (n != (int)len) return n < 0 ? (e ? (u32)e : 998) : 1000u + (u32)n;
    return c ? (errno ? (u32)errno : 997) : 0;
}
