/*
 * WiiFlash Wii platform runtime: libsysbase thread-specific-data (TLS key) hooks.
 *
 * WHY THIS EXISTS
 *   devkitPPC's libsysbase implements pthread_key_create/setspecific/getspecific/
 *   key_delete by calling the platform hooks declared in <sys/iosupport.h>:
 *       __syscall_tls_create / __syscall_tls_set / __syscall_tls_get / __syscall_tls_delete
 *   libogc 3.1.0 provides the thread, lock, condition-variable and clock hooks but NOT
 *   these four (verified with powerpc-eabi-nm/objdump), so on a stock Wii build every
 *   pthread_key_create() returns ENOSYS (88). The Wii Rust target has no native
 *   #[thread_local] support, so Rust std's thread_local! (and therefore std itself:
 *   thread::current, panic counting, output capture, ...) depends on these keys.
 *
 * WHAT THIS IS
 *   A real, heap-backed implementation of those documented hooks with POSIX semantics:
 *     - keys are small integers 1..WIIFLASH_TLS_KEYS-1 (0 is never handed out, which
 *       also avoids std's "key 0 is a sentinel" re-creation path);
 *     - each thread that stores a non-NULL value gets a lazily allocated slot table,
 *       identified by __syscall_thread_self() (libogc returns the current KThread
 *       control-block pointer from SPRG2);
 *     - pthread_getspecific on a thread with no table returns NULL (POSIX);
 *     - pthread_key_delete clears that key's value in every thread and does NOT run
 *       destructors (POSIX);
 *     - __wiiflash_tls_thread_exit() runs destructors (up to
 *       WIIFLASH_TLS_DESTRUCTOR_ITERATIONS rounds, as PTHREAD_DESTRUCTOR_ITERATIONS)
 *       and frees the table.
 *
 * LIMITATIONS (documented, not hidden)
 *   - libogc offers no thread-exit callback, so destructors only run for threads that
 *     call __wiiflash_tls_thread_exit() before returning. The WiiFlash Rust std overlay
 *     calls it at the end of every std::thread entry point. A C/libogc thread that uses
 *     Rust thread_local! values must call it too, or its values leak and its table may
 *     be inherited if libogc later reuses the same control-block address after join.
 *   - The main thread never exits through this path; its destructors do not run
 *     (same as many platforms when exit() is called).
 *   - Lookups take a global IRQ-disabled critical section and walk a short list.
 *     Correct, but not optimised; measure before relying on it in hot paths.
 *
 * No fake success is returned: invalid keys give EINVAL, exhaustion EAGAIN, allocation
 * failure ENOMEM.
 */
#include <errno.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/iosupport.h>
#include <ogc/irq.h>

#include "wiiflash_sysbase.h"

#define WIIFLASH_TLS_KEYS 128
#define WIIFLASH_TLS_DESTRUCTOR_ITERATIONS 4

typedef void (*tls_dtor_t)(void *);

struct tls_key {
    uint8_t in_use;
    tls_dtor_t dtor;
};

struct tls_table {
    struct __pthread_t *owner;
    struct tls_table *next;
    void *values[WIIFLASH_TLS_KEYS];
};

static struct tls_key g_keys[WIIFLASH_TLS_KEYS];
static struct tls_table *g_tables;
static volatile uint32_t g_live_tables;

static inline struct __pthread_t *current_thread(void) {
    return __syscall_thread_self();
}

/* Caller must hold the IRQ critical section. */
static struct tls_table *find_table_locked(struct __pthread_t *self) {
    for (struct tls_table *t = g_tables; t; t = t->next) {
        if (t->owner == self) return t;
    }
    return NULL;
}

int __syscall_tls_create(uint32_t *key, void (*destructor)(void *)) {
    if (!key) return EINVAL;
    u32 level = IRQ_Disable();
    for (uint32_t k = 1; k < WIIFLASH_TLS_KEYS; k++) {
        if (!g_keys[k].in_use) {
            g_keys[k].in_use = 1;
            g_keys[k].dtor = destructor;
            /* A recycled key must start NULL in every thread. */
            for (struct tls_table *t = g_tables; t; t = t->next) t->values[k] = NULL;
            IRQ_Restore(level);
            *key = k;
            return 0;
        }
    }
    IRQ_Restore(level);
    return EAGAIN;
}

int __syscall_tls_delete(uint32_t key) {
    if (key == 0 || key >= WIIFLASH_TLS_KEYS) return EINVAL;
    u32 level = IRQ_Disable();
    if (!g_keys[key].in_use) {
        IRQ_Restore(level);
        return EINVAL;
    }
    g_keys[key].in_use = 0;
    g_keys[key].dtor = NULL;
    for (struct tls_table *t = g_tables; t; t = t->next) t->values[key] = NULL;
    IRQ_Restore(level);
    return 0;
}

void *__syscall_tls_get(uint32_t key) {
    if (key == 0 || key >= WIIFLASH_TLS_KEYS) return NULL;
    struct __pthread_t *self = current_thread();
    void *value = NULL;
    u32 level = IRQ_Disable();
    if (g_keys[key].in_use) {
        struct tls_table *t = find_table_locked(self);
        if (t) value = t->values[key];
    }
    IRQ_Restore(level);
    return value;
}

int __syscall_tls_set(uint32_t key, const void *value) {
    if (key == 0 || key >= WIIFLASH_TLS_KEYS) return EINVAL;
    struct __pthread_t *self = current_thread();

    u32 level = IRQ_Disable();
    if (!g_keys[key].in_use) {
        IRQ_Restore(level);
        return EINVAL;
    }
    struct tls_table *t = find_table_locked(self);
    if (t) {
        t->values[key] = (void *)value;
        IRQ_Restore(level);
        return 0;
    }
    IRQ_Restore(level);

    if (value == NULL) return 0; /* nothing to store; get() already yields NULL */

    /* Only this thread ever inserts its own table, so allocating outside the
       critical section cannot race with another insert for the same owner. */
    struct tls_table *fresh = calloc(1, sizeof(*fresh));
    if (!fresh) return ENOMEM;
    fresh->owner = self;

    level = IRQ_Disable();
    if (!g_keys[key].in_use) { /* deleted while we allocated */
        IRQ_Restore(level);
        free(fresh);
        return EINVAL;
    }
    fresh->values[key] = (void *)value;
    fresh->next = g_tables;
    g_tables = fresh;
    g_live_tables++;
    IRQ_Restore(level);
    return 0;
}

void __wiiflash_tls_thread_exit(void) {
    struct __pthread_t *self = current_thread();

    for (int round = 0; round < WIIFLASH_TLS_DESTRUCTOR_ITERATIONS; round++) {
        int ran_any = 0;
        for (uint32_t k = 1; k < WIIFLASH_TLS_KEYS; k++) {
            tls_dtor_t dtor = NULL;
            void *value = NULL;
            u32 level = IRQ_Disable();
            struct tls_table *t = find_table_locked(self);
            if (!t) {
                IRQ_Restore(level);
                return; /* this thread never stored a value */
            }
            if (g_keys[k].in_use && g_keys[k].dtor && t->values[k]) {
                dtor = g_keys[k].dtor;
                value = t->values[k];
                t->values[k] = NULL; /* POSIX: cleared before the destructor runs */
            }
            IRQ_Restore(level);
            if (dtor) {
                dtor(value); /* may call pthread_setspecific again */
                ran_any = 1;
            }
        }
        if (!ran_any) break;
    }

    u32 level = IRQ_Disable();
    struct tls_table **link = &g_tables;
    struct tls_table *victim = NULL;
    while (*link) {
        if ((*link)->owner == self) {
            victim = *link;
            *link = victim->next;
            g_live_tables--;
            break;
        }
        link = &(*link)->next;
    }
    IRQ_Restore(level);
    free(victim);
}

uint32_t wiiflash_tls_live_tables(void) {
    return g_live_tables;
}

uint32_t wiiflash_tls_keys_in_use(void) {
    uint32_t n = 0;
    u32 level = IRQ_Disable();
    for (uint32_t k = 1; k < WIIFLASH_TLS_KEYS; k++) n += g_keys[k].in_use;
    IRQ_Restore(level);
    return n;
}
