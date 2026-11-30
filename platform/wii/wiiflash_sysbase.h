/* WiiFlash Wii platform runtime (see wiiflash_sysbase.c for the full rationale). */
#ifndef WIIFLASH_SYSBASE_H
#define WIIFLASH_SYSBASE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Run pthread-key destructors for the calling thread and free its TLS table.
   Called automatically at the end of every Rust std::thread. Any other thread that
   used Rust thread_local! values must call this before it exits. */
void __wiiflash_tls_thread_exit(void);

/* Diagnostics: number of threads that currently own a TLS table / keys in use. */
uint32_t wiiflash_tls_live_tables(void);
uint32_t wiiflash_tls_keys_in_use(void);

#ifdef __cplusplus
}
#endif

#endif
