//! WiiFlash Mission 130 (B3): an 8-byte packed AVM2 value for object slot storage (a `Value` is 16 bytes on the Wii:
//! tag + padding + 8-byte payload).
//!
//! Encoding of the 64 bits (bit 63 = sign of a double):
//! * top 16 bits below 0xFFF9: a `Value::Number` whose IEEE-754 bits are stored unchanged (every finite double,
//!   both zeros, both infinities and every NaN whose top 16 bits are not 0xFFF9..0xFFFF, which includes the NaN the
//!   PowerPC produces (0x7FF8...) and its negation (0xFFF8...)).
//! * top 16 bits 0xFFF8 + t (t = 1..7): a tagged value; the low 32 bits hold the payload:
//!   1 undefined, 2 null, 3 bool (bit 0), 4 integer (i32), 5 string (the AvmString's GC pointer),
//!   6 object (bits 32..47 = the `Object` variant, low 32 bits = its GC pointer),
//!   7 a Number whose bits fall in the tagged range (any NaN with such a payload, e.g. read from a ByteArray), kept
//!     exactly in an immutable GC box (`Gc<f64>`; boxes have no identity: Numbers are compared by value).
//! Packing and unpacking are exact: `unpack(pack(v)) == v` bit for bit, including signed zeros, NaN payloads and the
//! Integer/Number distinction. On 32-bit targets (the Wii) GC pointers are the low 32 bits: 8 bytes per value. On
//! 64-bit targets (the PC harness) the pointer is kept in a second word (16 bytes, no saving) with the SAME tag
//! logic, so the PC regression suites exercise the encoding.
use crate::avm2::Value;
use crate::avm2::object::Object;
use crate::string::AvmString;
use gc_arena::{Collect, Gc, Mutation};
use std::marker::PhantomData;

const T_UNDEF: u64 = 0xFFF9 << 48;
const T_NULL: u64 = 0xFFFA << 48;
const T_BOOL: u64 = 0xFFFB << 48;
const T_INT: u64 = 0xFFFC << 48;
const T_STR: u64 = 0xFFFD << 48;
const T_OBJ: u64 = 0xFFFE << 48;
const T_BOX: u64 = 0xFFFF << 48;
const FIRST_TAG: u64 = 0xFFF9;

#[derive(Clone, Copy)]
pub struct PackedValue<'gc> {
    bits: u64,
    #[cfg(not(target_pointer_width = "32"))]
    ptr: usize,
    _gc: PhantomData<Value<'gc>>,
}

#[cfg(target_pointer_width = "32")]
const _: () = assert!(std::mem::size_of::<PackedValue<'static>>() == 8);

impl<'gc> PackedValue<'gc> {
    #[inline(always)]
    const fn raw(bits: u64) -> Self {
        PackedValue {
            bits,
            #[cfg(not(target_pointer_width = "32"))]
            ptr: 0,
            _gc: PhantomData,
        }
    }

    /// A tagged value with a GC pointer payload.
    #[inline(always)]
    fn with_ptr(tag: u64, p: *const ()) -> Self {
        #[cfg(target_pointer_width = "32")]
        {
            Self::raw(tag | p as usize as u64)
        }
        #[cfg(not(target_pointer_width = "32"))]
        {
            PackedValue { bits: tag, ptr: p as usize, _gc: PhantomData }
        }
    }

    #[inline(always)]
    fn ptr(self) -> *const () {
        #[cfg(target_pointer_width = "32")]
        {
            self.bits as u32 as usize as *const ()
        }
        #[cfg(not(target_pointer_width = "32"))]
        {
            self.ptr as *const ()
        }
    }

    /// Packs without allocating; `None` only for a Number in the tagged range (see `pack`).
    #[inline(always)]
    pub fn try_pack(v: Value<'gc>) -> Option<Self> {
        Some(match v {
            Value::Number(n) => {
                let b = n.to_bits();
                if (b >> 48) >= FIRST_TAG {
                    return None;
                }
                Self::raw(b)
            }
            Value::Undefined => Self::raw(T_UNDEF),
            Value::Null => Self::raw(T_NULL),
            Value::Bool(b) => Self::raw(T_BOOL | b as u64),
            Value::Integer(i) => Self::raw(T_INT | i as u32 as u64),
            Value::String(s) => Self::with_ptr(T_STR, s.m130_raw()),
            Value::Object(o) => {
                let (kind, p) = o.m130_pack();
                Self::with_ptr(T_OBJ | (kind as u64) << 32, p)
            }
        })
    }

    /// Packs `v`; a Number in the tagged range is boxed exactly (one GC allocation; never happens for doubles the
    /// FPU produces from ordinary arithmetic).
    #[inline(always)]
    pub fn pack(v: Value<'gc>, mc: &Mutation<'gc>) -> Self {
        match Self::try_pack(v) {
            Some(p) => p,
            None => Self::boxed(v, mc),
        }
    }

    #[cold]
    #[inline(never)]
    fn boxed(v: Value<'gc>, mc: &Mutation<'gc>) -> Self {
        let Value::Number(n) = v else { unreachable!() };
        let g = Gc::new(mc, n);
        Self::with_ptr(T_BOX, Gc::as_ptr(g) as *const ())
    }

    #[inline(always)]
    pub fn get(self) -> Value<'gc> {
        let b = self.bits;
        if (b >> 48) < FIRST_TAG {
            return Value::Number(f64::from_bits(b));
        }
        let lo = b as u32;
        match b >> 48 {
            0xFFF9 => Value::Undefined,
            0xFFFA => Value::Null,
            0xFFFB => Value::Bool(lo & 1 != 0),
            0xFFFC => Value::Integer(lo as i32),
            // SAFETY: the pointer was taken from a live AvmString by `try_pack`; the slot keeps it reachable (traced)
            0xFFFD => Value::String(unsafe { AvmString::m130_from_raw(self.ptr()) }),
            // SAFETY: as above, for the `Object` variant `kind` it was taken from
            0xFFFE => Value::Object(unsafe { Object::m130_unpack((b >> 32) as u16, self.ptr()) }),
            // SAFETY: a `Gc<f64>` made by `boxed`
            _ => Value::Number(unsafe { *Gc::<f64>::from_ptr(self.ptr() as *const f64) }),
        }
    }
}

impl std::fmt::Debug for PackedValue<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

unsafe impl<'gc> Collect<'gc> for PackedValue<'gc> {
    #[inline]
    fn trace<C: gc_arena::collect::Trace<'gc>>(&self, cc: &mut C) {
        match self.bits >> 48 {
            0xFFFD | 0xFFFE => self.get().trace(cc),
            0xFFFF => cc.trace_gc(Gc::erase(unsafe { Gc::<f64>::from_ptr(self.ptr() as *const f64) })),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m130_packed_numbers_exact() {
        // only the non-pointer encodings (no arena needed)
        let specials = [0.0f64, -0.0, 1.0, -1.5, f64::INFINITY, f64::NEG_INFINITY, f64::MIN_POSITIVE, f64::MAX,
            f64::from_bits(0x7FF8_0000_0000_0000), f64::from_bits(0xFFF8_0000_0000_0000),
            f64::from_bits(0x7FF0_0000_0000_0001), f64::from_bits(0xFFF8_FFFF_FFFF_FFFF), 5e-324];
        for n in specials {
            let p = PackedValue::try_pack(Value::Number(n)).expect("packable");
            match p.get() {
                Value::Number(m) => assert_eq!(m.to_bits(), n.to_bits()),
                _ => panic!("not a number"),
            }
        }
        for bits in [0xFFF9_0000_0000_0000u64, 0xFFFF_FFFF_FFFF_FFFF, 0xFFFC_1234_0000_0001] {
            assert!(PackedValue::try_pack(Value::Number(f64::from_bits(bits))).is_none());
        }
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = Value::Number(f64::from_bits(x));
            match PackedValue::try_pack(v) {
                Some(p) => match p.get() {
                    Value::Number(m) => assert_eq!(m.to_bits(), x),
                    _ => panic!("kind"),
                },
                None => assert!(x >> 48 >= FIRST_TAG),
            }
        }
        for i in [0i32, 1, -1, i32::MIN, i32::MAX, 12345] {
            assert!(matches!(PackedValue::try_pack(Value::Integer(i)).unwrap().get(), Value::Integer(j) if j == i));
        }
        assert!(matches!(PackedValue::try_pack(Value::Bool(true)).unwrap().get(), Value::Bool(true)));
        assert!(matches!(PackedValue::try_pack(Value::Bool(false)).unwrap().get(), Value::Bool(false)));
        assert!(matches!(PackedValue::try_pack(Value::Null).unwrap().get(), Value::Null));
        assert!(matches!(PackedValue::try_pack(Value::Undefined).unwrap().get(), Value::Undefined));
    }
}
