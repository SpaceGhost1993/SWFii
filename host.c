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
int wiiflash_host_keyboard_connected(void) { return keyboard_ready && USBKeyboard_IsConnected(); }
int wiiflash_host_keyboard_event(unsigned int *out) {
    keyboard_event e;
    if (!keyboard_ready || KEYBOARD_GetEvent(&e)!=1) return 0;
    out[0]=e.type; out[1]=e.keycode; out[2]=e.symbol; out[3]=e.modifiers; return 1;
}
void wiiflash_host_keyboard_flush(void) { if(keyboard_ready) KEYBOARD_FlushEvents(); }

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
extern void wf_m116_loader(const unsigned int *plan) __attribute__((noreturn));
unsigned int wiiflash_m116_plan(unsigned int *out);   /* src/m116.rs */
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
/* Mission 116.1: plan == NULL = exit to the Homebrew Channel (watchdog step 3): the same shutdown, then the HBC stub. */
static void wiiflash_m116_go(const unsigned int *plan, int from_watchdog) {
    u32 base = plan ? plan[0] : 0, total = plan ? plan[1] : 0, stub_slot = plan ? plan[2] : 0;
    if (from_watchdog) wgx_m1161_force_console(); /* the render thread is stuck: no GX, no waits */
    else wgx_show_console(1);
    printf("\x1b[2J\x1b[1;1H\n\n  SWFii: %s\n", !plan ? "exiting to the Homebrew Channel..." : from_watchdog ? "graphics did not start - restarting once more (recovery)..." : "returning to the game list (clean restart)...");
    fflush(stdout);
    wfn_shutdown();
    if (keyboard_ready) { KEYBOARD_Deinit(); keyboard_ready = 0; }
    WPAD_Shutdown();
    fatUnmount("sd:");
    fatUnmount("usb:");
    __io_wiisd.shutdown();
    __io_usbstorage.shutdown();
    wiiflash_host_audio_stop();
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
    IOS_ReloadIOS(IOS_GetVersion());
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
int wiiflash_host_input(unsigned int *down, unsigned int *held, float *ir) {
    WPAD_ScanPads();
    memset(controllers, 0, sizeof(controllers));
    u32 ext = 0;
    int connected = WPAD_Probe(0, &ext) == WPAD_ERR_NONE;
    u32 wb = connected ? WPAD_ButtonsHeld(0) : 0;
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
void *__wrap__malloc_r(struct _reent *r, size_t n) {
    __malloc_lock(r);
    wf_depth = wf_depth + 1;
    void *p = __real__malloc_r(r, n);
    wf_depth = wf_depth - 1;
    if (wf_depth == 0 && p) { wf_inuse = wf_inuse + WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; }
    __malloc_unlock(r);
    return p;
}
void __wrap__free_r(struct _reent *r, void *p) {
    if (!p) { __real__free_r(r, p); return; }
    __malloc_lock(r);
    if (wf_depth == 0) { wf_inuse = wf_inuse - WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; }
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
        if (q) { wf_inuse = wf_inuse - old + WF_CHUNK(q); wf_track_ops = wf_track_ops + 1; }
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
    if (wf_depth == 0 && p) { wf_inuse = wf_inuse + WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; }
    __malloc_unlock(r);
    return p;
}
void *__wrap__calloc_r(struct _reent *r, size_t k, size_t n) {
    __malloc_lock(r);
    wf_depth = wf_depth + 1;
    void *p = __real__calloc_r(r, k, n);
    wf_depth = wf_depth - 1;
    if (wf_depth == 0 && p) { wf_inuse = wf_inuse + WF_CHUNK(p); wf_track_ops = wf_track_ops + 1; }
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
    for (unsigned int depth = 0; depth < 24 && i < n; depth++) {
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
void *__wrap__sbrk_r(struct _reent *r, ptrdiff_t incr) {
    u32 ra[WF_RA], ctx[2];
    wiiflash_backtrace(ra, WF_RA);
    wiiflash_mem_context(ctx);
    void *ret = __real__sbrk_r(r, incr);
    u32 level = IRQ_Disable();
    u32 s = ++wf_sbrk_seq;
    if (ret == (void *)-1) wf_sbrk_fail++;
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
    out[0] = wf_sbrk_seq; out[1] = wf_sbrk_fail; out[2] = wf_thr_seq; out[3] = wf_thr_bytes;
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
    PAD_Init();
    WPAD_Init();
    WPAD_SetDataFormat(0, WPAD_FMT_BTNS_ACC_IR);
    WPAD_SetDataFormat(1, WPAD_FMT_BTNS_ACC_IR); /* Mission 89: Wii Remote 2 (Player 2), same report format as Remote 1 */
    unsigned int w, h;
    wgx_dims(&w, &h);
    WPAD_SetVRes(0, w, h);

    printf(" [M8 2] Wii Remote ready\n"); fflush(stdout);
    printf("\n " SWFII_BANNER "\n Mounting SD/USB...\n"); /* Mission 116.1 (H9): -DSWFII_BANNER from VERSION.toml (link.py) */
    if (!fatInitDefault()) {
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

void wiiflash_prof_sample(KTickTask *t) {
    (void)t;
    KThread *self = KThreadGetSelf();
    u32 n = wfp_n;
    wfp_total = wfp_total + 1;
    if (self != wfp_thread) { wfp_other = wfp_other + 1; return; }
    if (n >= wfp_cap) { wfp_dropped = wfp_dropped + 1; return; }
    u32 *b = wfp_buf;
    b[2 * n] = self->ctx.pc;
    b[2 * n + 1] = self->ctx.lr;
    wfp_n = n + 1;
}

/* Called on the player thread (the thread to sample). buf holds 2 * cap words. A run still active (a capture ended
 * without stop) is stopped first. Returns 0. */
int wiiflash_prof_start(unsigned int *buf, unsigned int cap, unsigned int period_us) {
    if (wfp_active) { KTickTaskStop(&wfp_task); wfp_active = 0; }
    u32 level = IRQ_Disable();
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
