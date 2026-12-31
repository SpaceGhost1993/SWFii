//! Internal representation of the AVM2 value stack

use crate::avm2::method::Method;
use crate::avm2::value::Value;

use gc_arena::collect::Trace;
use gc_arena::{Collect, Gc, Mutation};
use std::cell::Cell;

const PREALLOCATED_STACK_SIZE: usize = 200000;

/// WiiFlash Mission 121 (F2/E1): the value stack is made of segments allocated when first needed instead of one
/// 200,000-value (3.2 MB on the Wii) block allocated for every movie at player start (AS1/AS2 movies never use it; Run 3
/// had written only ~52,000 values at its deepest point). A frame never spans two segments: a frame that does not fit
/// in the rest of the current segment starts at the next one, and the position is restored when that frame is disposed.
/// The overflow limit stays PREALLOCATED_STACK_SIZE values in use (frame sizes, as before). Segments stay allocated
/// once made (bounded by the old single block). Switch: m121-avm2stack-off.txt = one 200,000-value block at start.
const SEGMENT_VALUES: usize = 16384;
const SEGMENT_SLOTS: usize = PREALLOCATED_STACK_SIZE / SEGMENT_VALUES + 16;
/// The global value stack. This has little use directly due to
/// the way AVM2 works; to do anything with it, an StackFrame must be
/// obtained first through the `get_stack_slice` method.
///
/// We use this instead of a `Vec<Value>` to allow for obtaining "mutable" (via
/// interior mutability) references to the stack without requiring a mutable
/// borrow on the stack or the `Avm2`.
#[derive(Clone, Collect, Copy)]
#[collect(no_drop)]
pub struct Stack<'gc>(Gc<'gc, StackData<'gc>>);

struct StackData<'gc> {
    /// Stack segments (Mission 121). An initialised segment never moves or goes away, so frames may borrow it.
    segs: Box<[std::cell::OnceCell<Box<[Cell<Value<'gc>>]>>]>,

    /// The segment and offset of the next frame.
    seg: Cell<usize>,
    off: Cell<usize>,

    /// The number of values currently stored on the stack (sum of the live frame sizes).
    stack_pointer: Cell<usize>,

    /// Positions before a frame started a new segment (restored when that frame is disposed).
    jumps: std::cell::RefCell<Vec<(usize, usize)>>,
}

fn new_segment<'gc>(n: usize) -> Box<[Cell<Value<'gc>>]> {
    crate::wiiflash_m121::AVM2_STACK[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    crate::wiiflash_m121::AVM2_STACK[1].fetch_add(n as u32, std::sync::atomic::Ordering::Relaxed);
    (0..n).map(|_| Cell::new(Value::Undefined)).collect::<Box<[_]>>()
}

impl<'gc> Stack<'gc> {
    pub fn new(mc: &Mutation<'gc>) -> Self {
        let segs = (0..SEGMENT_SLOTS).map(|_| std::cell::OnceCell::new()).collect::<Box<[_]>>();
        if !crate::wiiflash_m121::AVM2_STACK_SEGMENTED.load(std::sync::atomic::Ordering::Relaxed) {
            // the pre-Mission-121 layout: the whole stack as one block, allocated now
            let _ = segs[0].set(new_segment(PREALLOCATED_STACK_SIZE));
        }
        Stack(Gc::new(
            mc,
            StackData {
                segs,
                seg: Cell::new(0),
                off: Cell::new(0),
                stack_pointer: Cell::new(0),
                jumps: std::cell::RefCell::new(Vec::new()),
            },
        ))
    }

    /// Returns a slice of stack data for the specified method
    pub fn get_frame_for_method(&self, method: Method<'gc>) -> StackFrame<'_, 'gc> {
        // Calculate the frame size
        let body = method
            .body()
            .expect("Cannot execute non-native method without body");
        let frame_size = body.max_stack as usize + body.num_locals as usize;

        // Mission 129 (frameinit): only the locals need `undefined` (see crate::wiiflash_m129)
        let init = if crate::wiiflash_m129::frameinit() { body.num_locals as usize } else { frame_size };
        self.get_frame_init(frame_size, init)
    }

    /// Returns a slice of stack data with the specified size, starting at the
    /// current stack pointer. Stack frames obtained from this method must be
    /// properly disposed of by using the `dispose_stack_frame` method.
    pub fn get_frame(&self, frame_size: usize) -> StackFrame<'_, 'gc> {
        self.get_frame_init(frame_size, frame_size)
    }

    /// `get_frame`, clearing only the first `init` values (Mission 129 frameinit; `init` >= frame_size = all).
    #[inline]
    pub fn get_frame_init(&self, frame_size: usize, init: usize) -> StackFrame<'_, 'gc> {
        let d = &*self.0;
        let used = d.stack_pointer.get() + frame_size;
        // the same limit as the single preallocated block (which panicked on an out-of-range slice)
        assert!(used <= PREALLOCATED_STACK_SIZE, "AVM2 value stack overflow");
        let (mut seg, mut off) = (d.seg.get(), d.off.get());
        let fits = |i: usize, o: usize| d.segs[i].get().is_some_and(|s| o + frame_size <= s.len());
        if frame_size > 0 && !fits(seg, off) {
            let first = d.segs[seg].get().is_none() && off == 0;
            if first {
                // the very first segment (or the single block when segmentation is off)
                let _ = d.segs[seg].set(new_segment(SEGMENT_VALUES.max(frame_size)));
            } else {
                let mut i = seg + 1;
                loop {
                    assert!(i < d.segs.len(), "AVM2 value stack overflow");
                    if d.segs[i].get().is_none() {
                        let _ = d.segs[i].set(new_segment(SEGMENT_VALUES.max(frame_size)));
                    }
                    if fits(i, 0) {
                        break;
                    }
                    i += 1;
                }
                d.jumps.borrow_mut().push((seg, off));
                seg = i;
                off = 0;
            }
        }
        let subslice: &[Cell<Value<'gc>>] = match d.segs[seg].get() {
            Some(s) => &s[off..off + frame_size],
            None => &[],
        };

        d.seg.set(seg);
        d.off.set(off + frame_size);
        d.stack_pointer.set(used);

        // Ensure the StackFrame returned to the caller does not have any
        // old values on it, as these may contain Gc pointers that have already
        // been collected.
        for value in &subslice[..init.min(subslice.len())] {
            value.set(Value::Undefined);
        }

        StackFrame::for_data(subslice)
    }

    pub fn dispose_stack_frame(self, stack_frame: StackFrame<'_, 'gc>) {
        let d = &*self.0;
        let len = stack_frame.data.len();
        d.stack_pointer.set(d.stack_pointer.get() - len);
        let off = d.off.get() - len;
        if len > 0 && off == 0 && d.seg.get() > 0 {
            // this frame started a segment: back to where the stack was before it
            let (s, o) = d.jumps.borrow_mut().pop().expect("AVM2 stack segment jump");
            d.seg.set(s);
            d.off.set(o);
        } else {
            d.off.set(off);
        }
    }
}

unsafe impl<'gc> Collect<'gc> for StackData<'gc> {
    // SAFETY: The only way to access values on the stack is by using StackFrames
    // obtained from get_stack_frame. StackFrame doesn't implement Collect, so
    // StackFrames from before a collection can't be accessed after the collection.
    fn trace<C: Trace<'gc>>(&self, _cc: &mut C) {
        // There should be no values on the value stack when collection is triggered
        assert_eq!(self.stack_pointer.get(), 0);
    }
}

/// A stack frame for a particular method. Despite its name, this stores both
/// method locals and method stack.
pub struct StackFrame<'a, 'gc> {
    data: &'a [Cell<Value<'gc>>],
    stack_pointer: Cell<usize>,
}

impl<'a, 'gc> StackFrame<'a, 'gc> {
    pub fn empty() -> StackFrame<'a, 'gc> {
        Self {
            data: &[],
            stack_pointer: Cell::new(0),
        }
    }

    fn for_data(data: &'a [Cell<Value<'gc>>]) -> StackFrame<'a, 'gc> {
        Self {
            data,
            stack_pointer: Cell::new(0),
        }
    }

    /// WiiFlash Mission 155 (D9): one cell of the frame. Every method is verified before it runs (verify.rs: locals <
    /// num_locals, error 1025; type_aware.rs: operands <= max_stack and never below 0, errors 1023/1024), so the index is
    /// always inside the frame. The Wii build does not check it again at every operand; the PC builds do, which proves
    /// it for every regression run.
    #[inline(always)]
    fn cell(&self, index: usize) -> &'a Cell<Value<'gc>> {
        #[cfg(target_os = "rvl-ios")]
        // SAFETY: see above
        return unsafe { self.data.get_unchecked(index) };
        #[cfg(not(target_os = "rvl-ios"))]
        &self.data[index]
    }

    /// Push a value onto the operand stack.
    #[inline(always)]
    pub fn push(&self, value: Value<'gc>) {
        let top = self.stack_pointer.get();
        self.cell(top).set(value);
        self.stack_pointer.set(top + 1);
    }

    /// Retrieve the top-most value on the operand stack.
    #[inline(always)]
    pub fn pop(&self) -> Value<'gc> {
        let top = self.stack_pointer.get() - 1;
        self.stack_pointer.set(top);
        self.cell(top).get()
    }

    /// Peek the n-th value from the end of the operand stack.
    #[inline(always)]
    pub fn peek(&self, index: usize) -> Value<'gc> {
        self.cell(self.stack_pointer.get() - index - 1).get()
    }

    #[inline(always)]
    pub fn stack_top(&self) -> &'a Cell<Value<'gc>> {
        self.cell(self.stack_pointer.get() - 1)
    }

    #[inline(always)]
    pub fn value_at(&self, index: usize) -> Value<'gc> {
        self.cell(index).get()
    }

    #[inline(always)]
    pub fn set_value_at(&self, index: usize, value: Value<'gc>) {
        self.cell(index).set(value);
    }

    #[inline(always)]
    pub fn pop_args(&self, arg_count: u32) -> &'a [Cell<Value<'gc>>] {
        let arg_count = arg_count as usize;
        let base = self.stack_pointer.get() - arg_count;

        self.set_stack_pointer(base);

        &self.data[base..base + arg_count]
    }

    #[inline(always)]
    pub fn set_stack_pointer(&self, size: usize) {
        self.stack_pointer.set(size);
    }

    /// WiiFlash Mission 128 (F1): the frame's cells (locals, then the operand stack), for the stack-cached fast run.
    #[inline(always)]
    pub fn m128_data(&self) -> &'a [Cell<Value<'gc>>] {
        self.data
    }

    /// Get the number of entries currently on the stack.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.stack_pointer.get()
    }

    /// Move out of this StackFrame, leaving it empty and creating a new StackFrame
    /// that points to the same data as this one.
    pub fn take(&mut self) -> Self {
        let new_frame = Self {
            data: self.data,
            stack_pointer: self.stack_pointer.clone(),
        };

        self.data = &[];
        self.stack_pointer = Cell::new(0);

        new_frame
    }
}
