//! Wii newlib ABI subset for compile-time diagnostics, not a complete OS port.
//! Layouts checked against installed devkitPPC r50 headers; no syscalls added.
use crate::prelude::*;

pub type clock_t = c_ulong;
pub type wchar_t = c_long;
#[repr(C)]
#[derive(Copy, Clone)]
pub struct __pthread_t { _private: [u8; 0] }
pub type pthread_t = *mut __pthread_t;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct sched_param { pub sched_priority: c_int }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_attr_t {
    pub stackaddr: *mut c_void,
    pub stacksize: c_int,
    pub schedparam: sched_param,
    pub detachstate: c_int,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct __wii_recursive_lock { pub lock: u32, pub counter: u32 }
#[repr(C)]
#[derive(Copy, Clone)]
pub union __wii_mutex_lock { pub normal: u32, pub recursive: __wii_recursive_lock }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_mutex_t { pub type_: c_int, pub lock: __wii_mutex_lock }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_mutexattr_t { pub type_: c_int }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_cond_t { pub clock_id: crate::clockid_t, pub cond: u32 }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_condattr_t { pub clock_id: crate::clockid_t }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_rwlock_t {
    pub lock: u32, pub cond_r: u32, pub cond_w: u32,
    // Opaque backing word for C bitfields. Never interpret/change it in Rust.
    counts: u32,
}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_rwlockattr_t {}
#[repr(C)]
#[derive(Copy, Clone)]
pub struct pthread_once_t { pub status: c_int }
#[repr(C)]
#[derive(Copy, Clone)]
pub struct dirent {
    pub d_ino: crate::ino_t,
    pub d_stat: crate::stat,
    pub d_type: c_uchar,
    pub d_name: [c_char; 256],
}
pub const PTHREAD_MUTEX_INITIALIZER: pthread_mutex_t = pthread_mutex_t {
    type_: 0, lock: __wii_mutex_lock { recursive: __wii_recursive_lock { lock: 0, counter: 0 } },
};
pub const PTHREAD_COND_INITIALIZER: pthread_cond_t = pthread_cond_t { clock_id: 1, cond: 0 };
pub const PTHREAD_RWLOCK_INITIALIZER: pthread_rwlock_t = pthread_rwlock_t { lock: 0, cond_r: 0, cond_w: 0, counts: 0 };
pub const PTHREAD_ONCE_INIT: pthread_once_t = pthread_once_t { status: 0 };
pub const PTHREAD_MUTEX_DEFAULT: c_int = 3;

const _: () = {
    use core::mem::{size_of, align_of};
    assert!(size_of::<pthread_t>() == 4);
    assert!(size_of::<pthread_attr_t>() == 16 && align_of::<pthread_attr_t>() == 4);
    assert!(core::mem::offset_of!(pthread_attr_t, stacksize) == 4 && core::mem::offset_of!(pthread_attr_t, schedparam) == 8);
    assert!(core::mem::offset_of!(pthread_attr_t, detachstate) == 12);
    assert!(size_of::<pthread_mutex_t>() == 12 && align_of::<pthread_mutex_t>() == 4);
    assert!(core::mem::offset_of!(pthread_mutex_t, lock) == 4);
    assert!(size_of::<pthread_cond_t>() == 8 && align_of::<pthread_cond_t>() == 4);
    assert!(core::mem::offset_of!(pthread_cond_t, cond) == 4);
    assert!(size_of::<pthread_rwlock_t>() == 16 && align_of::<pthread_rwlock_t>() == 4);
    assert!(core::mem::offset_of!(pthread_rwlock_t, counts) == 12);
    assert!(size_of::<pthread_rwlockattr_t>() == 0 && align_of::<pthread_rwlockattr_t>() == 1);
    assert!(size_of::<pthread_mutexattr_t>() == 4 && size_of::<pthread_condattr_t>() == 4);
    assert!(size_of::<pthread_once_t>() == 4);
    assert!(size_of::<crate::uid_t>() == 2 && size_of::<crate::gid_t>() == 2);
    assert!(size_of::<crate::time_t>() == 8 && size_of::<crate::timespec>() == 16);
    assert!(core::mem::offset_of!(crate::timespec, tv_nsec) == 8);
    assert!(size_of::<crate::stat>() == 96 && align_of::<crate::stat>() == 8);
    assert!(core::mem::offset_of!(crate::stat, st_size) == 24 && core::mem::offset_of!(crate::stat, st_atim) == 32);
    assert!(core::mem::offset_of!(crate::stat, st_mtim) == 48 && core::mem::offset_of!(crate::stat, st_ctim) == 64);
    assert!(size_of::<dirent>() == 368 && align_of::<dirent>() == 8);
    assert!(core::mem::offset_of!(dirent, d_stat) == 8 && core::mem::offset_of!(dirent, d_type) == 104 && core::mem::offset_of!(dirent, d_name) == 105);
};

// Prototypes checked against devkitPPC powerpc-eabi/include/pthread.h:
//   int pthread_create(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *);
//   int pthread_condattr_getclock(const pthread_condattr_t *restrict, clockid_t *restrict);
//   int pthread_condattr_setclock(pthread_condattr_t *, clockid_t);
// Implemented in devkitPPC libsysbase.a (pthread.o); thread creation dispatches to
// libogc's __syscall_thread_create. Their presence does not imply TLS-key support:
// pthread_key_* need __syscall_tls_* hooks that libogc 3.1.0 does not provide.
extern "C" {
    pub fn pthread_create(
        native: *mut pthread_t,
        attr: *const pthread_attr_t,
        f: extern "C" fn(_: *mut c_void) -> *mut c_void,
        value: *mut c_void,
    ) -> c_int;
    pub fn pthread_condattr_getclock(
        attr: *const pthread_condattr_t,
        clock_id: *mut crate::clockid_t,
    ) -> c_int;
    pub fn pthread_condattr_setclock(
        attr: *mut pthread_condattr_t,
        clock_id: crate::clockid_t,
    ) -> c_int;
}
