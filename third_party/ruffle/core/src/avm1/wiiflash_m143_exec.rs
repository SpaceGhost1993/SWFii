//! WiiFlash Mission 143 (A2/A3): executor of predecoded action streams (data structures, decoder and exactness rules:
//! `avm1/wiiflash_m143.rs`). A child module of `activation`: every native op calls the same handler or M70/M71 fast
//! path the byte interpreter's fast dispatch calls for that opcode, so the two paths cannot drift apart.

use super::*;
use crate::avm1::wiiflash_m143::{self as p, Item, Op, Stream};

/// WiiFlash Mission 145 (B): what one stream op did: the next op index, or the block's result.
pub(crate) enum M145Step<'gc> {
    Next(usize),
    Done(Result<ReturnType<'gc>, Error<'gc>>),
}


use crate::avm1::wiiflash_m145_native as nat;

/// WiiFlash Mission 145 (B): what the helper trampoline needs (one per native run, on the Rust stack).
struct M145Frame<'a, 'gc> {
    act: *mut Activation<'a, 'gc>,
    code: *const SwfSlice,
    s: *const Stream,
    code_end: usize,
    done: Option<Result<ReturnType<'gc>, Error<'gc>>>,
    #[cfg(not(target_os = "rvl-ios"))]
    stage: nat::pc::Stage,
}

impl<'a, 'gc> Activation<'a, 'gc> {
    fn wiiflash_m145_assume(&self) -> nat::Assume {
        nat::Assume {
            local_regs: self.local_registers.len().min(u16::MAX as usize) as u16,
            player_le10: self.context.player_version <= 10,
            m70: crate::wiiflash_profile::m70_fast(),
            m71: crate::wiiflash_profile::m71_on(3),
            fuse: p::fuse_on() && crate::wiiflash_m109::fuse_on(),
            eq: p::m144_eq_on(),
            swf_v: self.swf_version(),
        }
    }

    /// Stream entry: counts runs, compiles hot streams, runs native code. None = interpreter from op 0.
    #[inline(always)]
    fn wiiflash_m145_enter(&mut self, code: &SwfSlice, s: &Stream, code_end: usize) -> Option<Result<usize, Result<ReturnType<'gc>, Error<'gc>>>> {
        if !nat::ON.load(std::sync::atomic::Ordering::Relaxed) || s.native.never.get() {
            return None;
        }
        let r = s.native.runs.get().wrapping_add(1);
        s.native.runs.set(r);
        if r < nat::HOT.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        self.wiiflash_m145_native(code, s, code_end)
    }

    #[inline(never)]
    fn wiiflash_m145_native(&mut self, code: &SwfSlice, s: &Stream, code_end: usize) -> Option<Result<usize, Result<ReturnType<'gc>, Error<'gc>>>> {
        nat::flush_pending();
        let a = self.wiiflash_m145_assume();
        let ready = s.native.code.borrow().as_ref().is_some_and(|c| c.code_gen == nat::generation());
        if !ready && !self.wiiflash_m145_compile(s, a) {
            return None;
        }
        let cb = s.native.code.borrow();
        let c = cb.as_ref()?;
        if c.assume != a {
            nat::ENTRY_GUARD.add(1);
            return None;
        }
        nat::ENTRIES.add(1);
        // room for inline pushes (the generic path handles growth; this only avoids needless slow exits)
        {
            let (_, len, cap, _) = self.context.avm1.wiiflash_m145_raw();
            if cap - len < 16 {
                self.context.avm1.wiiflash_m145_reserve(32);
            }
        }
        let mut frame = M145Frame::<'a, 'gc> {
            act: self as *mut Self,
            code: code as *const SwfSlice,
            s: s as *const Stream,
            code_end,
            done: None,
            #[cfg(not(target_os = "rvl-ios"))]
            stage: nat::pc::Stage { stack: vec![[0u8; 16]; nat::pc::STAGE], pool: vec![[0u8; 16]; 2048] },
        };
        let mut ctx = nat::Ctx {
            base: 0, len: 0, cap: 0, cnt: 0, pool: 0, pool_len: 0, lregs: 0, gregs: 0, lits: 0, helper: 0, spare: [0; 2],
            frame: &mut frame as *mut M145Frame<'a, 'gc> as *mut (),
            call: Self::wiiflash_m145_call,
        };
        // SAFETY: the frame/ctx live until the run ends; `self` is used only through frame.act meanwhile.
        unsafe { Self::wiiflash_m145_to_native(&mut ctx) };
        nat::enter_active();
        #[cfg(target_os = "rvl-ios")]
        let exit = {
            ctx.helper = nat::helper as usize as u32;
            nat::run(c, &mut ctx)
        };
        #[cfg(not(target_os = "rvl-ios"))]
        let exit = {
            let ctxp: *mut nat::Ctx = &mut ctx;
            let lregs = (self.local_registers.as_ptr() as *mut u8, self.local_registers.len());
            let (_, _, _, gregs) = self.context.avm1.wiiflash_m145_raw();
            let stage: *mut nat::pc::Stage = &mut frame.stage;
            let mut h = |pc: u32| -> u32 {
                // SAFETY: ctxp is the running context (the interpreter only reads/writes it through its window)
                nat::helper(ctxp, pc)
            };
            nat::pc::run(c, ctxp, stage, lregs, gregs as *mut u8, &mut h)
        };
        nat::leave_active();
        // SAFETY: as above; native code has returned.
        unsafe { Self::wiiflash_m145_from_native(&mut ctx) };
        drop(cb);
        if exit == nat::DONE {
            nat::DONE_EXITS.add(1);
            return Some(Err(frame.done.take().unwrap_or(Ok(ReturnType::Implicit))));
        }
        nat::EXIT_OTHER.add(1);
        Some(Ok(exit as usize))
    }

    #[cold]
    #[inline(never)]
    fn wiiflash_m145_compile(&mut self, s: &Stream, a: nat::Assume) -> bool {
        let Ok(mut slot) = s.native.code.try_borrow_mut() else { return false };
        if s.native.budget_gen.get() == nat::generation() {
            return false;
        }
        nat::CONSIDERED.add(1);
        if s.native.compiles.get() >= nat::MAX_COMPILES {
            s.native.never.set(true);
            nat::reject("never");
            return false;
        }
        if nat::layout_state() == 0 {
            self.wiiflash_m145_probe();
        }
        if let Some(mut l) = nat::layout()
            && l.t_obj == 0xff
            && let Some(mc) = self.target_clip().and_then(|c| c.object1()).and_then(|o| MovieClipReference::try_from_stage_object(self, o))
        {
            // the MovieClip-reference tag (7 kinds, 0..=4 verified): 6 => 5 is Object
            let mut b = [0u8; 16];
            // SAFETY: Value is 16 bytes (checked by the probe); written into a zeroed buffer of that size
            unsafe { std::ptr::write_unaligned(b.as_mut_ptr() as *mut Value<'gc>, Value::MovieClip(mc)) };
            l.t_obj = if b[0] == 6 { 5 } else { 0xfe };
            nat::set_layout(Some(l));
        }
        let Some(lay) = nat::layout() else {
            s.native.never.set(true);
            nat::reject("layout");
            return false;
        };
        let t0 = Instant::now();
        match nat::compile(&s.ops, &s.items, lay, a) {
            Err(why) => {
                s.native.never.set(true);
                nat::reject(why);
                false
            }
            Ok((words, lit_words, entry, inl, gen_ops)) => {
                s.native.compiles.set(s.native.compiles.get() + 1);
                let placed = nat::place(words, lit_words, entry, a);
                nat::COMPILE_US.add(t0.elapsed().as_micros() as u32);
                match placed {
                    None => {
                        // full: no flush (that would recompile every hot stream); this stream waits for a flush
                        // (memory pressure or a scene change: many refusals in one generation)
                        nat::reject("budget");
                        s.native.budget_gen.set(nat::generation());
                        nat::budget_refused();
                        *slot = None;
                        false
                    }
                    Some(c) => {
                        nat::COMPILED.add(1);
                        nat::INLINE_OPS.add(inl);
                        nat::GENERIC_OPS.add(gen_ops);
                        *slot = Some(c);
                        true
                    }
                }
            }
        }
    }

    /// Learns the value layout from real values (once).
    #[cold]
    fn wiiflash_m145_probe(&mut self) {
        fn bytes(v: Value<'_>) -> Option<[u8; 16]> {
            if std::mem::size_of::<Value<'_>>() != 16 {
                return None;
            }
            let mut b = [0u8; 16];
            // SAFETY: Value is 16 bytes (checked); written into a zeroed buffer of that size.
            unsafe { std::ptr::write_unaligned(b.as_mut_ptr() as *mut Value<'_>, v) };
            Some(b)
        }
        let num = -1234.5678f64;
        let sv: Value<'gc> = istr!(self, "").into();
        let l = (|| {
            nat::probe(&bytes(Value::Undefined)?, &bytes(Value::Null)?, &bytes(Value::Bool(true))?, &bytes(Value::Bool(false))?,
                &bytes(Value::Number(num))?, num, Some(&bytes(sv)?))
        })();
        let l = l.filter(|_| std::mem::align_of::<Value<'gc>>() >= 8 && std::mem::size_of::<std::cell::Cell<Value<'gc>>>() == 16);
        nat::set_layout(l);
    }

    /// Fills the context from interpreter state (stack, counter, pool; registers at the start).
    unsafe fn wiiflash_m145_to_native(ctx: &mut nat::Ctx) {
        let f = unsafe { &mut *(ctx.frame as *mut M145Frame<'a, 'gc>) };
        let act = unsafe { &mut *f.act };
        let (base, len, cap, gregs) = act.context.avm1.wiiflash_m145_raw();
        let pool = act.constant_pool();
        ctx.cnt = *act.context.actions_since_timeout_check;
        #[cfg(target_os = "rvl-ios")]
        {
            ctx.base = base as usize as u32;
            ctx.len = len as u32;
            ctx.cap = cap as u32;
            ctx.pool = pool.as_ptr() as usize as u32;
            ctx.pool_len = pool.len().min(2040) as u32;
            ctx.lregs = act.local_registers.as_ptr() as usize as u32;
            ctx.gregs = gregs as usize as u32;
        }
        #[cfg(not(target_os = "rvl-ios"))]
        {
            let st = &mut f.stage;
            // SAFETY: the first `len` values are initialized; the stage holds STAGE values (len <= cap checked)
            let n = len.min(nat::pc::STAGE);
            assert!(len <= nat::pc::STAGE, "M145 PC stage: stack deeper than {}", nat::pc::STAGE);
            unsafe { std::ptr::copy_nonoverlapping(base as *const u8, st.stack.as_mut_ptr() as *mut u8, n * 16) };
            let pn = pool.len().min(st.pool.len());
            unsafe { std::ptr::copy_nonoverlapping(pool.as_ptr() as *const u8, st.pool.as_mut_ptr() as *mut u8, pn * 16) };
            ctx.base = nat::pc::W_STACK;
            ctx.len = len as u32;
            ctx.cap = cap.min(nat::pc::STAGE) as u32;
            ctx.pool = nat::pc::W_POOL;
            ctx.pool_len = pn.min(2040) as u32;
            ctx.lregs = nat::pc::W_LREG;
            ctx.gregs = nat::pc::W_GREG;
            let _ = gregs;
        }
    }

    /// Writes native state back (stack length and contents on the PC, the timeout counter).
    unsafe fn wiiflash_m145_from_native(ctx: &mut nat::Ctx) {
        let f = unsafe { &mut *(ctx.frame as *mut M145Frame<'a, 'gc>) };
        let act = unsafe { &mut *f.act };
        let len = ctx.len as usize;
        #[cfg(not(target_os = "rvl-ios"))]
        {
            let (_, cur, _, _) = act.context.avm1.wiiflash_m145_raw();
            if len > cur {
                act.context.avm1.wiiflash_m145_reserve(len - cur);
            }
            let (base, _, _, _) = act.context.avm1.wiiflash_m145_raw();
            // SAFETY: capacity >= len (reserved); the stage's first len values are whole values
            unsafe { std::ptr::copy_nonoverlapping(f.stage.stack.as_ptr() as *const u8, base as *mut u8, len * 16) };
        }
        // SAFETY: len <= capacity (native pushes check ctx.cap; the PC reserved above)
        unsafe { act.context.avm1.wiiflash_m145_set_len(len) };
        *act.context.actions_since_timeout_check = ctx.cnt;
    }

    /// The generic-op trampoline (native code -> executor arm -> native code).
    unsafe fn wiiflash_m145_call(ctx: *mut nat::Ctx, pc: u32) -> u32 {
        let c = unsafe { &mut *ctx };
        unsafe { Self::wiiflash_m145_from_native(c) };
        let f = unsafe { &mut *(c.frame as *mut M145Frame<'a, 'gc>) };
        let act = unsafe { &mut *f.act };
        if pc & nat::TICK != 0 {
            // the executor loop's check at the 2000th action (the native code did not count this op)
            let since = &mut *act.context.actions_since_timeout_check;
            *since = 0;
            crate::wiiflash_m121::point();
            if act.context.update_start.elapsed() >= act.context.max_execution_duration {
                f.done = Some(Err(Error::ExecutionTimeout));
                return nat::DONE;
            }
            unsafe { Self::wiiflash_m145_to_native(c) };
            return pc & !nat::TICK;
        }
        let is_slow = pc & nat::SLOW != 0;
        if pc & nat::SLOW == 0 {
            // a generic op: the executor loop's count and check (inline ops and their guard failures were counted)
            let since = &mut *act.context.actions_since_timeout_check;
            *since += 1;
            if *since >= 2000 {
                *since = 0;
                crate::wiiflash_m121::point();
                if act.context.update_start.elapsed() >= act.context.max_execution_duration {
                    f.done = Some(Err(Error::ExecutionTimeout));
                    return nat::DONE;
                }
            }
        }
        let pc = pc & !nat::SLOW;
        if let Some(op) = unsafe { &*f.s }.ops.get(pc as usize) {
            if is_slow { nat::FAIL_K[op.k as usize].add(1) } else { nat::GEN_K[op.k as usize].add(1) }
        }
        let r = act.wiiflash_m145_step(unsafe { &*f.code }, unsafe { &*f.s }, f.code_end, pc as usize);
        let out = match r {
            M145Step::Next(n) => n as u32,
            M145Step::Done(res) => {
                f.done = Some(res);
                nat::DONE
            }
        };
        unsafe { Self::wiiflash_m145_to_native(c) };
        out
    }
}

impl<'gc> Activation<'_, 'gc> {
    /// Runs `code` through its predecoded stream `s` (see the module documentation for the exactness rules).
    pub(super) fn wiiflash_m143_run(&mut self, code: &SwfSlice, s: &Stream, code_end: usize) -> Result<ReturnType<'gc>, Error<'gc>> {
        p::count(p::C_RUNS);
        if s.sites != 0 && crate::wiiflash_m146::site_on() {
            s.hint_admit();
        }
        let n = s.ops.len();
        let mut pc = 0usize;
        // WiiFlash Mission 145 (B): a compiled (native PowerPC) version of this stream runs from op 0; it returns the op
        // where the interpreter continues (a timeout boundary, an op it does not handle) or the block's result.
        if let Some(r) = self.wiiflash_m145_enter(code, s, code_end) {
            match r {
                Ok(next) => pc = next,
                Err(done) => return done,
            }
        }
        #[cfg(not(target_os = "rvl-ios"))]
        let stats = p::STATS.load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(target_os = "rvl-ios"))]
        let mut prev_k = 0xffu8;
        loop {
            // The 2000-action timeout check, counted like `do_action` (the end-of-block test counts too).
            {
                let since = &mut *self.context.actions_since_timeout_check;
                *since += 1;
                if *since >= 2000 {
                    *since = 0;
                    crate::wiiflash_m121::point();
                    if self.context.update_start.elapsed() >= self.context.max_execution_duration {
                        return Err(Error::ExecutionTimeout);
                    }
                }
            }
            if pc >= n {
                return Ok(ReturnType::Implicit);
            }
            #[cfg(not(target_os = "rvl-ios"))]
            if stats {
                let k = s.ops[pc].k;
                p::stat_pair(prev_k, k);
                prev_k = k;
            }
            match self.wiiflash_m145_step(code, s, code_end, pc) {
                M145Step::Next(next) => pc = next,
                M145Step::Done(r) => return r,
            }
        }
    }

    /// WiiFlash Mission 145 (B): one op of a predecoded stream (the M143 executor's arm for `ops[pc0]`), after the
    /// timeout test. Shared by the stream loop and the native code's generic-op helper, so both run the same code.
    #[inline(always)]
    pub(super) fn wiiflash_m145_step(&mut self, code: &SwfSlice, s: &Stream, code_end: usize, pc0: usize) -> M145Step<'gc> {
        let entire = code.entire_data();
        let ops: &[Op] = &s.ops;
        let items: &[Item] = &s.items;
        let n = ops.len();
        let swf_v = self.swf_version();
        let m70 = crate::wiiflash_profile::m70_fast();
        let m71 = crate::wiiflash_profile::m71_on(3);
        let fuse = p::fuse_on() && crate::wiiflash_m109::fuse_on();
        let lt = |x: f64, y: f64| -> Option<Value<'gc>> {
            Some(x.partial_cmp(&y).map_or(Value::Undefined, |o| Value::Bool(o == std::cmp::Ordering::Less)))
        };
        let op = ops[pc0];
        let mut pc = pc0 + 1;
        #[cfg(not(target_os = "rvl-ios"))]
        if crate::avm1::wiiflash_m146_census::on() {
            crate::avm1::wiiflash_m146_census::enter(s as *const Stream as usize, pc0 as u32, op.k);
        }
        {
            macro_rules! fast {
                ($try:expr, $handler:ident) => {{
                    if m70 && $try {
                        return M145Step::Next(pc);
                    }
                    self.$handler()
                }};
            }
            let result = match op.k {
                p::K_PUSH => {
                    self.wiiflash_m143_push(entire, &items[op.x as usize..op.x as usize + op.b as usize]);
                    return M145Step::Next(pc);
                }
                p::K_PUSH_GM => {
                    if fuse && let Some(r) = self.wiiflash_m143_fused_member(entire, &items[op.x as usize..op.x as usize + op.b as usize], s.hint(pc0 + 1)) {
                        pc += 1;
                        r
                    } else {
                        if fuse {
                            p::count(p::C_FUSE_REFUSED);
                        }
                        self.wiiflash_m143_push(entire, &items[op.x as usize..op.x as usize + op.b as usize]);
                        return M145Step::Next(pc);
                    }
                }
                p::K_PUSH_GV => {
                    let own = &items[op.x as usize..op.x as usize + op.b as usize];
                    if fuse && let Some(skip_ok) = self.wiiflash_m143_fused_variable(entire, own, s.hint(pc0 + 1)) {
                        match skip_ok {
                            Err(e) => return M145Step::Done(Err(e)),
                            Ok(value) => {
                                // `Push c` + GetMember on the result (M109 chain), when the head was marked for it.
                                if op.a == 1
                                    && *self.context.actions_since_timeout_check + 2 < 2000
                                    && let Some(&Op { x: cx, .. }) = ops.get(pc + 1)
                                    && let Item::Const(ci) = items[cx as usize]
                                    && let Some(&Value::String(name)) = self.constant_pool().get(ci as usize)
                                    && let Some(object) = self.wiiflash_m109_member_object(value)
                                {
                                    *self.context.actions_since_timeout_check += 2;
                                    p::count(p::C_FUSED_CHAIN);
                                    crate::wiiflash_m109::count(crate::wiiflash_m109::FUSED_CHAIN);
                                    pc += 3;
                                    self.wiiflash_m146_get_member_site(object, name, s.hint(pc0 + 3))
                                } else {
                                    self.stack_push(value);
                                    pc += 1;
                                    return M145Step::Next(pc);
                                }
                            }
                        }
                    } else {
                        if fuse {
                            p::count(p::C_FUSE_REFUSED);
                        }
                        self.wiiflash_m143_push(entire, own);
                        return M145Step::Next(pc);
                    }
                }
                p::K_NOT_IF => {
                    // Not then If: Not is pure (as_bool has no effects) and If pops its Bool result.
                    if fuse && *self.context.actions_since_timeout_check + 1 < 2000 {
                        let v = self.context.avm1.pop();
                        *self.context.actions_since_timeout_check += 1;
                        p::count(p::C_FUSED_NOTIF);
                        pc = if !v.as_bool(swf_v) { op.x as usize } else { pc + 1 };
                        return M145Step::Next(pc);
                    }
                    fast!(self.context.avm1.wiiflash_m70_unary(|v| match v {
                        Value::Bool(_) | Value::Number(_) | Value::Undefined | Value::Null => Some(Value::Bool(!v.as_bool(swf_v))),
                        _ => None,
                    }), action_not)
                }
                p::K_STOREREG_POP => {
                    // StoreRegister (value stays, register gets it) then Pop: the popped value goes to the register.
                    if fuse && *self.context.actions_since_timeout_check + 1 < 2000 && self.context.avm1.wiiflash_m73_len() > 0 {
                        let v = self.context.avm1.pop();
                        self.set_current_register(op.a, v);
                        *self.context.actions_since_timeout_check += 1;
                        p::count(p::C_FUSED_SRPOP);
                        pc += 1;
                        return M145Step::Next(pc);
                    }
                    if m71 && let Some(top) = self.context.avm1.wiiflash_m71_top() {
                        self.set_current_register(op.a, top);
                        return M145Step::Next(pc);
                    }
                    self.action_store_register(StoreRegister { register: op.a })
                }
                p::K_PUSH_ARITH => {
                    // Push n + a number operator: the M70 path when the top and n are numbers (n is not pushed).
                    let it = items[op.x as usize];
                    if fuse && m70 && *self.context.actions_since_timeout_check + 1 < 2000 {
                        let a = match it {
                            Item::Num(a) => Some(a),
                            Item::Reg(r) => match self.current_register(r) {
                                Value::Number(a) => Some(a),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(a) = a
                            && self.context.avm1.wiiflash_m70_unary(|top| match top {
                                Value::Number(b) => match op.a {
                                    0x0b => Some(Value::Number(b - a)),
                                    0x0c => Some(Value::Number(b * a)),
                                    0x0d => (a != 0.0 || swf_v >= 5).then(|| Value::Number(b / a)),
                                    0x47 => Some(Value::Number(b + a)),
                                    0x48 => lt(b, a),
                                    0x49 => Some(Value::Bool(b == a || (b.is_nan() && a.is_nan()))), // Mission 144 (H5)
                                    _ => lt(a, b), // 0x67 Greater
                                },
                                _ => None,
                            })
                        {
                            *self.context.actions_since_timeout_check += 1;
                            p::count(p::C_FUSED_ARITH);
                            pc += 1;
                            return M145Step::Next(pc);
                        }
                    }
                    self.wiiflash_m143_push(entire, &items[op.x as usize..op.x as usize + 1]);
                    return M145Step::Next(pc);
                }
                p::K_PUSH_GM2 => {
                    // Push v1..v(n-1), c + GetMember: GetMember on (the value below c, c) without pushing c.
                    let own = &items[op.x as usize..op.x as usize + op.b as usize];
                    let k = own.len();
                    if fuse
                        && *self.context.actions_since_timeout_check + 1 < 2000
                        && let Item::Const(ci) = own[k - 1]
                        && let Some(&name_val @ Value::String(_)) = self.constant_pool().get(ci as usize)
                        && self.wiiflash_m143_consts_ok(&own[..k - 1])
                    {
                        self.wiiflash_m143_push(entire, &own[..k - 1]);
                        let object_val = self.context.avm1.pop();
                        *self.context.actions_since_timeout_check += 1;
                        p::count(p::C_FUSED_GM2);
                        pc += 1;
                        self.wiiflash_m146_get_member_vals_site(name_val, object_val, s.hint(pc0 + 1))
                    } else {
                        self.wiiflash_m143_push(entire, own);
                        return M145Step::Next(pc);
                    }
                }
                p::K_JUMP => {
                    pc = op.x as usize;
                    return M145Step::Next(pc);
                }
                p::K_IF => {
                    let cond = if m71 && let Some(cond) = self.context.avm1.wiiflash_m71_pop_cond() {
                        cond
                    } else {
                        self.context.avm1.pop().as_bool(swf_v)
                    };
                    if cond {
                        pc = op.x as usize;
                    }
                    return M145Step::Next(pc);
                }
                p::K_STOREREG => {
                    if m71 && let Some(top) = self.context.avm1.wiiflash_m71_top() {
                        self.set_current_register(op.a, top);
                        return M145Step::Next(pc);
                    }
                    self.action_store_register(StoreRegister { register: op.a })
                }
                p::K_BYTES => {
                    // One action through the byte interpreter's own step, at its byte offset.
                    p::count(p::C_BYTES_OPS);
                    let at = s.offs[pc - 1] as usize;
                    let mut reader = Reader::new(&entire[at..], swf_v);
                    let mut out: Result<ReturnType<'gc>, Error<'gc>> = Ok(ReturnType::Implicit);
                    if !self.wiiflash_m143_step(code, &mut reader, &mut out) {
                        return M145Step::Done(out);
                    }
                    let ptr = reader.get_ref().as_ptr() as usize;
                    if ptr >= code_end {
                        pc = n;
                    } else {
                        let pos = ptr - entire.as_ptr() as usize;
                        if !(pc < n && s.offs[pc] as usize == pos) {
                            match s.op_at(pos) {
                                Some(i) => pc = i,
                                None => {
                                    p::count(p::C_EXITS);
                                    return M145Step::Done(self.wiiflash_m143_bytes_from(code, reader, code_end));
                                }
                            }
                        }
                    }
                    return M145Step::Next(pc);
                }
                0x00 => self.action_end(),
                0x04 => self.action_next_frame(),
                0x05 => self.action_prev_frame(),
                0x06 => self.action_play(),
                0x07 => self.action_stop(),
                0x08 => self.action_toggle_quality(),
                0x09 => self.action_stop_sounds(),
                0x0a => self.action_add(),
                0x0b => fast!(self.context.avm1.wiiflash_m70_num2(|b, a| Some(Value::Number(b - a))), action_subtract),
                0x0c => fast!(self.context.avm1.wiiflash_m70_num2(|b, a| Some(Value::Number(b * a))), action_multiply),
                0x0d => fast!(self.context.avm1.wiiflash_m70_num2(|b, a| (a != 0.0 || swf_v >= 5).then(|| Value::Number(b / a))), action_divide),
                0x0e => self.action_equals(),
                0x0f => self.action_less(),
                0x10 => self.action_and(),
                0x11 => self.action_or(),
                0x12 => fast!(self.context.avm1.wiiflash_m70_unary(|v| match v {
                    Value::Bool(_) | Value::Number(_) | Value::Undefined | Value::Null => Some(Value::Bool(!v.as_bool(swf_v))),
                    _ => None,
                }), action_not),
                0x13 => self.action_string_equals(),
                0x14 => self.action_string_length(),
                0x15 => self.action_string_extract(),
                0x17 => fast!(self.context.avm1.wiiflash_m70_pop(), action_pop),
                0x18 => self.action_to_integer(),
                0x1c => self.wiiflash_m146_action_get_variable_site(s.hint(pc0)),
                0x1d => self.action_set_variable(),
                0x20 => self.action_set_target_2(),
                0x21 => self.action_string_add(),
                0x22 => self.action_get_property(),
                0x23 => self.action_set_property(),
                0x24 => self.action_clone_sprite(),
                0x25 => self.action_remove_sprite(),
                0x26 => self.action_trace(),
                0x27 => self.action_start_drag(),
                0x28 => self.action_end_drag(),
                0x29 => self.action_string_less(),
                0x2a => self.action_throw(),
                0x2b => self.action_cast_op(),
                0x2c => self.action_implements_op(),
                0x30 => self.action_random_number(),
                0x31 => self.action_mb_string_length(),
                0x32 => self.action_char_to_ascii(),
                0x33 => self.action_ascii_to_char(),
                0x34 => self.action_get_time(),
                0x35 => self.action_mb_string_extract(),
                0x36 => self.action_mb_char_to_ascii(),
                0x37 => self.action_mb_ascii_to_char(),
                0x3a => self.action_delete(),
                0x3b => self.action_delete_2(),
                0x3c => self.action_define_local(),
                0x3d => self.action_call_function(),
                0x3e => self.action_return(),
                0x3f => self.action_modulo(),
                0x40 => self.action_new_object(),
                0x41 => self.action_define_local_2(),
                0x42 => self.action_init_array(),
                0x43 => self.action_init_object(),
                0x44 => self.action_type_of(),
                0x45 => self.action_target_path(),
                0x46 => self.action_enumerate(),
                0x47 => fast!(self.context.avm1.wiiflash_m70_num2(|b, a| Some(Value::Number(b + a))), action_add_2),
                0x48 => fast!(self.context.avm1.wiiflash_m70_num2(|b, a| lt(b, a)), action_less_2),
                0x49 => fast!(crate::wiiflash_m143_pcode::m144_eq_on() && self.context.avm1.wiiflash_m70_num2(|b, a| Some(Value::Bool(a == b || (a.is_nan() && b.is_nan())))), action_equals_2), // Mission 144 (H5)
                0x4a => self.action_to_number(),
                0x4b => self.action_to_string(),
                0x4c => fast!(self.context.avm1.wiiflash_m70_dup(), action_push_duplicate),
                0x4d => self.action_stack_swap(),
                0x4e => {
                    let name_val = self.context.avm1.pop();
                    let object_val = self.context.avm1.pop();
                    self.wiiflash_m146_get_member_vals_site(name_val, object_val, s.hint(pc0))
                }
                0x4f => self.wiiflash_m146_action_set_member_site(s.hint(pc0)),
                0x50 => fast!(self.context.avm1.wiiflash_m70_unary(|v| match v { Value::Number(n) => Some(Value::Number(n + 1.0)), _ => None }), action_increment),
                0x51 => fast!(self.context.avm1.wiiflash_m70_unary(|v| match v { Value::Number(n) => Some(Value::Number(n - 1.0)), _ => None }), action_decrement),
                0x52 => self.action_call_method(),
                0x53 => self.action_new_method(),
                0x54 => self.action_instance_of(),
                0x55 => self.action_enumerate_2(),
                0x60 => self.action_bit_and(),
                0x61 => self.action_bit_or(),
                0x62 => self.action_bit_xor(),
                0x63 => self.action_bit_lshift(),
                0x64 => self.action_bit_rshift(),
                0x65 => self.action_bit_urshift(),
                0x66 => self.action_strict_equals(),
                0x67 => fast!(self.context.avm1.wiiflash_m70_num2(|b, a| lt(a, b)), action_greater),
                0x68 => self.action_string_greater(),
                0x69 => self.action_extends(),
                // Never built (the decoder makes K_BYTES for every other byte).
                _ => unreachable!(),
            };
            match result {
                Ok(FrameControl::Continue) => M145Step::Next(pc),
                Ok(FrameControl::Return(rt)) => M145Step::Done(Ok(rt)),
                Err(e) => M145Step::Done(Err(e)),
            }
        }
    }

    /// One action of the byte interpreter after its timeout and end-of-code tests (the stream loop did those).
    #[inline(never)]
    fn wiiflash_m143_step<'b>(&mut self, data: &'b SwfSlice, reader: &mut Reader<'b>, out: &mut Result<ReturnType<'gc>, Error<'gc>>) -> bool {
        self.wiiflash_m74_dispatch(data, reader, true, out)
    }

    /// Push values exactly as the M73 push pushes them (registers and constant-pool entries through `stack_push`).
    #[inline(always)]
    fn wiiflash_m143_push(&mut self, entire: &[u8], values: &[Item]) {
        for &it in values {
            match it {
                Item::Num(v) => self.context.avm1.wiiflash_m73_push(Value::Number(v)),
                Item::Const(i) => {
                    let v = match self.constant_pool().get(i as usize) {
                        Some(&v) => v,
                        None => self.wiiflash_m143_bad_const(i),
                    };
                    self.stack_push(v);
                }
                Item::Reg(r) => {
                    let v = self.current_register(r);
                    self.stack_push(v);
                }
                Item::Str(o, l) => {
                    crate::wiiflash_profile::string_source(0);
                    let v: Value<'gc> = self.wiiflash_m100_push_str(&entire[o as usize..(o + l) as usize]).into();
                    self.context.avm1.wiiflash_m73_push(v);
                }
                Item::Bool(b) => self.context.avm1.wiiflash_m73_push(Value::Bool(b)),
                Item::Null => self.context.avm1.wiiflash_m73_push(Value::Null),
                Item::Undef => self.context.avm1.wiiflash_m73_push(Value::Undefined),
            }
        }
    }

    /// An out-of-range constant-pool index: warned and pushed as undefined, as the M66 Push body does.
    #[cold]
    #[inline(never)]
    fn wiiflash_m143_bad_const(&mut self, i: u16) -> Value<'gc> {
        avm_warn!(self, "ActionPush: Constant pool index {} out of range (len = {})", i, self.constant_pool().len());
        Value::Undefined
    }

    /// True when every constant-pool index among `values` is in range (M109 refuses otherwise).
    #[inline(always)]
    fn wiiflash_m143_consts_ok(&self, values: &[Item]) -> bool {
        let len = self.constant_pool().len();
        values.iter().all(|it| !matches!(it, Item::Const(i) if *i as usize >= len))
    }

    /// M109 pattern A on predecoded values: Push v1..v(n-2), register r, constant c; GetMember. None = refused
    /// (nothing done): the same refusals as `wiiflash_m109_fused_member`.
    #[inline(always)]
    fn wiiflash_m143_fused_member(&mut self, entire: &[u8], values: &[Item], hint: Option<&crate::wiiflash_m146::Hint>) -> Option<Result<FrameControl<'gc>, Error<'gc>>> {
        if *self.context.actions_since_timeout_check + 1 >= 2000 {
            return None;
        }
        let k = values.len();
        let (Item::Reg(r), Item::Const(ci)) = (values[k - 2], values[k - 1]) else { return None };
        let name = match self.constant_pool().get(ci as usize) {
            Some(&Value::String(name)) => name,
            _ => return None,
        };
        let reg = self.current_register(r);
        let object = self.wiiflash_m109_member_object(reg)?;
        let prefix = &values[..k - 2];
        if !self.wiiflash_m143_consts_ok(prefix) {
            return None;
        }
        self.wiiflash_m143_push(entire, prefix);
        *self.context.actions_since_timeout_check += 1;
        p::count(p::C_FUSED_GM);
        crate::wiiflash_m109::count(crate::wiiflash_m109::FUSED);
        Some(self.wiiflash_m146_get_member_site(object, name, hint))
    }

    /// M109 pattern B on predecoded values: Push v1..v(n-1), constant c; GetVariable. None = refused (nothing done);
    /// otherwise the GetVariable result (not yet pushed: the caller may chain a GetMember on it).
    #[inline(always)]
    fn wiiflash_m143_fused_variable(&mut self, entire: &[u8], values: &[Item], hint: Option<&crate::wiiflash_m146::Hint>) -> Option<Result<Value<'gc>, Error<'gc>>> {
        if *self.context.actions_since_timeout_check + 1 >= 2000 {
            return None;
        }
        let k = values.len();
        let Item::Const(ci) = values[k - 1] else { return None };
        let path = match self.constant_pool().get(ci as usize) {
            Some(&Value::String(name)) => name,
            _ => return None,
        };
        let prefix = &values[..k - 1];
        if !self.wiiflash_m143_consts_ok(prefix) {
            return None;
        }
        self.wiiflash_m143_push(entire, prefix);
        *self.context.actions_since_timeout_check += 1;
        p::count(p::C_FUSED_GV);
        crate::wiiflash_m109::count(crate::wiiflash_m109::FUSED_VAR);
        crate::wiiflash_m109::diag(crate::wiiflash_m109::GV_TOTAL);
        Some(self.wiiflash_m146_get_variable_site(path, hint))
    }
}
