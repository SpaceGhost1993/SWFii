//! Storage for AS3 Vectors

use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::class::Class;
use crate::avm2::error::{make_error_1125, make_error_1126};
use crate::avm2::packed_value::PackedValue;
use crate::avm2::value::Value;
use gc_arena::Collect;
use std::cmp::{max, min};
use std::ops::RangeBounds;
use std::slice::SliceIndex;

/// WiiFlash Mission 130 (B3b): the element store. `P` = 8-byte packed values on the Wii (feature
/// wiiflash_compact_vectors); `W` = plain values, used when the feature is off or after a Number that cannot be packed
/// without a GC box (a NaN with a payload in the tagged range) is stored: the store then widens once, exactly, and stays
/// wide (no allocation in methods that have no `Mutation`, no change to any value).
#[derive(Collect, Clone, Debug)]
#[collect(no_drop)]
enum Store<'gc> {
    P(Vec<PackedValue<'gc>>),
    W(Vec<Value<'gc>>),
    /// WiiFlash Mission 156 (E1): a Vector.<Number>'s elements as plain f64 (8 bytes instead of 16) ...
    F(Vec<f64>),
    /// ... and a Vector.<int>'s / Vector.<uint>'s as i32 (4 bytes). A value of any other kind (a uint above i32::MAX)
    /// widens the store once to plain values, exactly, as for `P`.
    I(Vec<i32>),
}

/// Mission 156 (E1): the element forms of the numeric vectors (runtime switch, for new vectors; wiiflash_m156).
#[inline]
fn typed_for<'gc>(t: Option<Class<'gc>>) -> Option<Store<'gc>> {
    let t = t?;
    if PACK || !t.is_builtin_numeric() || !crate::wiiflash_m156::typed_vectors() {
        return None;
    }
    Some(if t.m156_is_number() { Store::F(Vec::new()) } else { Store::I(Vec::new()) })
}

/// Mission 156 (E1): byte offsets in the element store of the list's address, length and form, and the form byte's value
/// for 16-byte values, f64 and i32. Read from stores made here; None when they do not agree (then no inline read).
pub struct StoreLayout {
    pub ptr: usize,
    pub len: usize,
    pub form: usize,
    pub forms: [u8; 3],
}
pub fn m156_store_layout() -> Option<StoreLayout> {
    fn image(s: &Store<'_>) -> Vec<u8> {
        let mut m = vec![0u8; std::mem::size_of::<Store<'_>>()];
        // SAFETY: a byte copy of the store's own bytes; only the bytes of its Vec and its form byte are used below
        unsafe { std::ptr::copy_nonoverlapping(s as *const Store<'_> as *const u8, m.as_mut_ptr(), m.len()) };
        m
    }
    let word = |m: &[u8], k: usize| usize::from_ne_bytes(m[k..k + std::mem::size_of::<usize>()].try_into().unwrap());
    let mut w = Vec::with_capacity(7);
    w.resize(3, Value::Null);
    let mut f = Vec::with_capacity(9);
    f.resize(4, 0f64);
    let mut i = Vec::with_capacity(11);
    i.resize(5, 0i32);
    let want = [(w.as_ptr() as usize, 3), (f.as_ptr() as usize, 4), (i.as_ptr() as usize, 5)];
    let st = [Store::W(w), Store::F(f), Store::I(i)];
    let im: Vec<Vec<u8>> = st.iter().map(image).collect();
    let step = std::mem::size_of::<usize>();
    let find = |sel: &dyn Fn(usize) -> usize| (0..im[0].len()).step_by(step).find(|&k| (0..3).all(|j| word(&im[j], k) == sel(j)));
    let (ptr, len) = (find(&|j| want[j].0)?, find(&|j| want[j].1)?);
    // the form: the first word that is neither (nor the capacity: checked by its values), one byte different in all three
    let cap = find(&|j| [7, 9, 11][j]);
    let form = (0..im[0].len()).find(|&k| {
        let q = k / step * step;
        q != ptr && q != len && Some(q) != cap && im[0][k] != im[1][k] && im[1][k] != im[2][k] && im[0][k] != im[2][k]
    })?;
    Some(StoreLayout { ptr, len, form, forms: [im[0][form], im[1][form], im[2][form]] })
}

const PACK: bool = cfg!(feature = "wiiflash_compact_vectors");

impl<'gc> Store<'gc> {
    fn from_vec(v: Vec<Value<'gc>>) -> Self {
        if PACK {
            let mut p = Vec::with_capacity(v.len());
            for x in v.iter() {
                match PackedValue::try_pack(*x) {
                    Some(q) => p.push(q),
                    None => return Store::W(v),
                }
            }
            Store::P(p)
        } else {
            Store::W(v)
        }
    }
    /// Mission 156 (E1): the store for a vector of type `t` with these values.
    fn from_typed(v: Vec<Value<'gc>>, t: Option<Class<'gc>>) -> Self {
        match typed_for(t) {
            Some(Store::F(mut f)) => {
                f.reserve_exact(v.len());
                for x in v.iter() {
                    match as_f64(*x) {
                        Some(n) => f.push(n),
                        None => return Store::W(v),
                    }
                }
                Store::F(f)
            }
            Some(Store::I(mut i)) => {
                i.reserve_exact(v.len());
                for x in v.iter() {
                    match x {
                        Value::Integer(n) => i.push(*n),
                        _ => return Store::W(v),
                    }
                }
                Store::I(i)
            }
            _ => Self::from_vec(v),
        }
    }
    #[inline]
    fn len(&self) -> usize {
        match self {
            Store::P(v) => v.len(),
            Store::W(v) => v.len(),
            Store::F(v) => v.len(),
            Store::I(v) => v.len(),
        }
    }
    /// Plain values (the common form) in line; with all four forms in one body it became a call (Crossover, Dolphin: 1.8 %).
    #[inline(always)]
    fn get(&self, i: usize) -> Option<Value<'gc>> {
        match self {
            Store::W(v) => v.get(i).copied(),
            _ => self.get_other(i),
        }
    }
    #[inline(never)]
    fn get_other(&self, i: usize) -> Option<Value<'gc>> {
        match self {
            Store::P(v) => v.get(i).map(|p| p.get()),
            Store::W(v) => v.get(i).copied(),
            Store::F(v) => v.get(i).map(|n| Value::Number(*n)),
            Store::I(v) => v.get(i).map(|n| Value::Integer(*n)),
        }
    }
    /// Switches to the plain form (same values, same order, same capacity).
    #[cold]
    #[inline(never)]
    fn widen(&mut self) -> &mut Vec<Value<'gc>> {
        if !matches!(self, Store::W(_)) {
            let mut w = Vec::with_capacity(self.capacity());
            w.extend((0..self.len()).map(|i| self.get(i).unwrap()));
            *self = Store::W(w);
        }
        match self {
            Store::W(w) => w,
            _ => unreachable!(),
        }
    }
    /// The packed store to write `v` into, or None after widening (then write to the plain store).
    #[inline]
    fn packed_for(&mut self, v: Value<'gc>) -> Result<(&mut Vec<PackedValue<'gc>>, PackedValue<'gc>), &mut Vec<Value<'gc>>> {
        if let Store::P(_) = self {
            if let Some(q) = PackedValue::try_pack(v) {
                let Store::P(p) = self else { unreachable!() };
                return Ok((p, q));
            }
            return Err(self.widen());
        }
        Err(self.widen())
    }
    /// Mission 156 (E1): `f` on the typed list when `v` fits it (Some), else None: the caller goes on as before.
    #[inline(always)]
    fn typed<R>(&mut self, v: Value<'gc>, ff: impl FnOnce(&mut Vec<f64>, f64) -> R, fi: impl FnOnce(&mut Vec<i32>, i32) -> R) -> Option<R> {
        match self {
            Store::F(l) => as_f64(v).map(|n| ff(l, n)),
            Store::I(l) => match v {
                Value::Integer(n) => Some(fi(l, n)),
                _ => None,
            },
            _ => None,
        }
    }
    fn capacity(&self) -> usize {
        match self {
            Store::P(v) => v.capacity(),
            Store::W(v) => v.capacity(),
            Store::F(v) => v.capacity(),
            Store::I(v) => v.capacity(),
        }
    }
}

/// Mission 156 (E1): a numeric value as the f64 a Vector.<Number> keeps (an Integer is the same Number).
#[inline(always)]
fn as_f64(v: Value<'_>) -> Option<f64> {
    match v {
        Value::Number(n) => Some(n),
        Value::Integer(n) => Some(n as f64),
        _ => None,
    }
}

/// WiiFlash Mission 155.2 (H): room for `more` elements: the growth policy, smaller steps, once more after the renderer
/// gave back reconstructible memory, then Flash's catchable Error #1000 with the list unchanged.
#[inline]
pub fn m1552_room<'gc, T>(activation: &mut Activation<'_, 'gc>, v: &mut Vec<T>, more: usize) -> Result<(), Error<'gc>> {
    match crate::wiiflash_m1552::try_grow(v, more) {
        Ok(()) => Ok(()),
        Err(bytes) => m1552_room_slow(activation, v, more, bytes),
    }
}

#[cold]
#[inline(never)]
fn m1552_room_slow<'gc, T>(activation: &mut Activation<'_, 'gc>, v: &mut Vec<T>, more: usize, bytes: usize) -> Result<(), Error<'gc>> {
    activation.context.renderer.wiiflash_reclaim(bytes);
    if crate::wiiflash_m1552::try_grow(v, more).is_ok() {
        crate::wiiflash_m1552::AFTER_RECLAIM.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(());
    }
    Err(m1552_error(activation, bytes))
}

#[cold]
#[inline(never)]
pub fn m1552_error<'gc>(activation: &mut Activation<'_, 'gc>, bytes: usize) -> Error<'gc> {
    crate::wiiflash_m1552::count_error(bytes);
    crate::avm2::error::make_error_1000(activation)
}

/// A copy of exactly the same size, requested fallibly.
pub fn m1552_copy<'gc, T: Copy>(activation: &mut Activation<'_, 'gc>, v: &[T]) -> Result<Vec<T>, Error<'gc>> {
    let mut c = Vec::new();
    m1552_room(activation, &mut c, v.len())?;
    c.extend_from_slice(v);
    Ok(c)
}

/// A temporary list for a sort: one block, or small blocks (wiiflash_m1552), or Error #1000.
pub fn m1552_temp<'gc, T: Copy>(activation: &mut Activation<'_, 'gc>, n: usize) -> Result<crate::wiiflash_m1552::SegVec<T>, Error<'gc>> {
    use crate::wiiflash_m1552::SegVec;
    if let Ok(v) = SegVec::with_room(n) {
        return Ok(v);
    }
    let bytes = n.saturating_mul(std::mem::size_of::<T>());
    activation.context.renderer.wiiflash_reclaim(bytes);
    match SegVec::with_room(n) {
        Ok(v) => {
            crate::wiiflash_m1552::AFTER_RECLAIM.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(v)
        }
        Err(_) => Err(m1552_error(activation, bytes)),
    }
}

/// Iterator over vector values (either store form).
pub struct VectorIter<'a, 'gc> {
    s: &'a Store<'gc>,
    front: usize,
    back: usize,
}
impl<'gc> Iterator for VectorIter<'_, 'gc> {
    type Item = Value<'gc>;
    #[inline]
    fn next(&mut self) -> Option<Value<'gc>> {
        if self.front < self.back {
            self.front += 1;
            self.s.get(self.front - 1)
        } else {
            None
        }
    }
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.back - self.front, Some(self.back - self.front))
    }
}
impl<'gc> DoubleEndedIterator for VectorIter<'_, 'gc> {
    #[inline]
    fn next_back(&mut self) -> Option<Value<'gc>> {
        if self.front < self.back {
            self.back -= 1;
            self.s.get(self.back)
        } else {
            None
        }
    }
}
impl<'gc> ExactSizeIterator for VectorIter<'_, 'gc> {}

/// The vector storage portion of a vector object.
///
/// Vector values are restricted to a single type, decided at the time of the
/// construction of the vector's storage. The type is determined by the type
/// argument associated with the class of the vector. Vector holes are
/// evaluated to a default value based on the type of the vector.
///
/// A vector may also be configured to have a fixed size; when this is enabled,
/// attempts to modify the length fail.
#[derive(Collect, Clone, Debug)]
#[collect(no_drop)]
pub struct VectorStorage<'gc> {
    /// The storage for vector values.
    storage: Store<'gc>,

    /// Whether or not the array length is fixed.
    is_fixed: bool,

    /// The allowed type of the contents of the vector, in the form of a class
    /// None represents a Vector.<*>.
    ///
    /// Vector typing is enforced by one of two ways: either by generating
    /// exceptions on values that are not of the given type, or by coercing
    /// incorrectly typed values to the given type if possible. Values that do
    /// not coerce are replaced with the default value for the given value
    /// type.
    value_type: Option<Class<'gc>>,
}

impl<'gc> VectorStorage<'gc> {
    /// Mission 130 (census): the element store.
    /// (length, capacity, bytes per element)
    pub fn m130_storage(&self) -> (usize, usize, usize) {
        match &self.storage {
            Store::P(v) => (v.len(), v.capacity(), std::mem::size_of::<PackedValue<'gc>>()),
            Store::W(v) => (v.len(), v.capacity(), std::mem::size_of::<Value<'gc>>()),
            Store::F(v) => (v.len(), v.capacity(), 8),
            Store::I(v) => (v.len(), v.capacity(), 4),
        }
    }

    pub fn new(length: usize, is_fixed: bool, value_type: Option<Class<'gc>>) -> Self {
        let mut self_vec = VectorStorage {
            storage: Store::from_typed(Vec::new(), value_type),
            is_fixed,
            value_type,
        };
        let d = self_vec.default();
        self_vec.fill_to(length, d);

        self_vec
    }

    /// Resizes to `n` elements, new ones = `d` (the default: Integer(0) or Null, always packable).
    fn fill_to(&mut self, n: usize, d: Value<'gc>) {
        if self.storage.typed(d, |l, x| l.resize(n, x), |l, x| l.resize(n, x)).is_some() {
            return;
        }
        match self.storage.packed_for(d) {
            Ok((p, q)) => p.resize(n, q),
            Err(w) => w.resize(n, d),
        }
    }

    /// Mission 127 (C3) growth policy on either store form.
    /// Mission 155.2 (H): fallible (Error #1000, the vector unchanged).
    #[inline]
    fn grow(&mut self, more: usize, activation: &mut Activation<'_, 'gc>) -> Result<(), Error<'gc>> {
        match &mut self.storage {
            Store::P(v) => m1552_room(activation, v, more),
            Store::W(v) => m1552_room(activation, v, more),
            Store::F(v) => m1552_room(activation, v, more),
            Store::I(v) => m1552_room(activation, v, more),
        }
    }

    /// Mission 155.2 (H): a copy whose element store is requested fallibly (exact size, as `clone`).
    pub fn m1552_clone(&self, activation: &mut Activation<'_, 'gc>) -> Result<Self, Error<'gc>> {
        let storage = match &self.storage {
            Store::P(v) => Store::P(m1552_copy(activation, v)?),
            Store::W(v) => Store::W(m1552_copy(activation, v)?),
            Store::F(v) => Store::F(m1552_copy(activation, v)?),
            Store::I(v) => Store::I(m1552_copy(activation, v)?),
        };
        Ok(VectorStorage { storage, is_fixed: self.is_fixed, value_type: self.value_type })
    }

    /// Mission 155.2 (A): the sorted values replace the contents. Written into the present store when the length is
    /// unchanged (no allocation, no second block); else a store of the new size, requested fallibly.
    pub fn m1552_replace(
        &mut self,
        values: &crate::wiiflash_m1552::SegVec<Value<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        let n = values.len();
        if n > self.storage.len() {
            self.grow(n - self.storage.len(), activation)?;
        }
        self.replace_storage_with_iter(values.iter());
        Ok(())
    }

    /// The values as a new plain list.
    pub fn to_values(&self) -> Vec<Value<'gc>> {
        self.iter().collect()
    }

    pub fn check_fixed(&self, activation: &mut Activation<'_, 'gc>) -> Result<(), Error<'gc>> {
        if self.is_fixed {
            return Err(make_error_1126(activation));
        }
        Ok(())
    }

    /// Create a new vector storage from a list of values.
    ///
    /// The values are assumed to already have been coerced to the value type
    /// given.
    pub fn from_values(
        storage: Vec<Value<'gc>>,
        is_fixed: bool,
        value_type: Option<Class<'gc>>,
    ) -> Self {
        VectorStorage {
            storage: Store::from_typed(storage, value_type),
            is_fixed,
            value_type,
        }
    }

    pub fn is_fixed(&self) -> bool {
        self.is_fixed
    }

    pub fn set_is_fixed(&mut self, is_fixed: bool) {
        self.is_fixed = is_fixed;
    }

    pub fn length(&self) -> usize {
        self.storage.len()
    }

    /// Mission 155.2 (H): exact room for `length` more elements, fallibly.
    pub fn m1552_reserve(&mut self, length: usize, activation: &mut Activation<'_, 'gc>) -> Result<(), Error<'gc>> {
        self.grow(length, activation)
    }

    pub fn reserve_exact(&mut self, length: usize) {
        match &mut self.storage {
            Store::P(v) => v.reserve_exact(length),
            Store::W(v) => v.reserve_exact(length),
            Store::F(v) => v.reserve_exact(length),
            Store::I(v) => v.reserve_exact(length),
        }
    }

    pub fn resize(
        &mut self,
        new_length: usize,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        self.check_fixed(activation)?;
        let more = new_length.saturating_sub(self.storage.len());
        self.grow(more, activation)?; // Mission 127 (C3)
        let d = self.default();
        self.fill_to(new_length, d);

        Ok(())
    }

    /// Get the default value for this vector.
    pub fn default(&self) -> Value<'gc> {
        if let Some(value_type) = self.value_type {
            if value_type.is_builtin_numeric() {
                Value::Integer(0)
            } else {
                Value::Null
            }
        } else {
            Value::Null
        }
    }

    /// Get the value type stored in this vector (same as the class <T> type).
    pub fn value_type(&self) -> Option<Class<'gc>> {
        self.value_type
    }

    /// Get the value type this vector coerces things to.
    pub fn value_type_for_coercion(&self, activation: &mut Activation<'_, 'gc>) -> Class<'gc> {
        self.value_type
            .unwrap_or_else(|| activation.avm2().class_defs().object)
    }

    /// Check if a vector index is in bounds.
    pub fn is_in_range(&self, pos: usize) -> bool {
        pos < self.storage.len()
    }

    /// Change an arbitrary i32 into a positive parameter index.
    ///
    /// This converts negative indices into positive indices indexed from the
    /// end of the array. Negative indices that point before the start of the
    /// array are clamped to zero.
    pub fn clamp_parameter_index(&self, pos: i32) -> usize {
        if pos < 0 {
            max(pos + self.storage.len() as i32, 0) as usize
        } else {
            min(pos as usize, self.storage.len())
        }
    }

    /// Retrieve a value from the vector.
    pub fn get(
        &self,
        pos: usize,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        if let Some(val) = self.get_optional(pos) {
            Ok(val)
        } else {
            Err(make_error_1125(activation, pos as f64, self.length()))
        }
    }

    /// Retrieve a value from the vector or `None` for out-of-bounds.
    /// WiiFlash Mission 131 (G1): (data pointer, capacity, length, form: 0 plain values, 1 f64, 2 i32) of the element
    /// store (None: packed store).
    pub fn m131_wide_raw(&self) -> Option<(usize, usize, usize, usize)> {
        match &self.storage {
            Store::W(v) => Some((v.as_ptr() as usize, v.capacity(), v.len(), 0)),
            Store::F(v) => Some((v.as_ptr() as usize, v.capacity(), v.len(), 1)),
            Store::I(v) => Some((v.as_ptr() as usize, v.capacity(), v.len(), 2)),
            Store::P(_) => None,
        }
    }
    /// Mission 156 (E1): address of the element store.
    pub fn m156_store_addr(&self) -> usize {
        &self.storage as *const Store<'gc> as usize
    }

    pub fn get_optional(&self, index: usize) -> Option<Value<'gc>> {
        self.storage.get(index)
    }

    /// Store a value into the vector.
    ///
    /// This function does no coercion as calling it requires mutably borrowing
    /// the vector (and thus it is unwise to reenter the AVM2 runtime to coerce
    /// things). You must use the associated `coerce` fn before storing things
    /// in the vector.
    ///
    /// This function yields an error if the position is outside the length of
    /// the vector.
    pub fn set(
        &mut self,
        pos: usize,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        if !self.is_fixed && pos == self.length() {
            self.grow(1, activation)?; // Mission 127 (C3)
            let d = self.default();
            self.fill_to(pos + 1, d);
        }

        let put = self.storage.typed(value, |l, x| l.get_mut(pos).map(|v| *v = x).is_some(), |l, x| l.get_mut(pos).map(|v| *v = x).is_some());
        let done = if let Some(done) = put { done } else { match self.storage.packed_for(value) {
            Ok((p, q)) => p.get_mut(pos).map(|v| *v = q).is_some(),
            Err(w) => w.get_mut(pos).map(|v| *v = value).is_some(),
        } };
        if done {
            Ok(())
        } else {
            Err(make_error_1125(activation, pos as f64, self.length()))
        }
    }

    /// Push a value to the end of the vector.
    ///
    /// This function returns an error if the vector is fixed.
    ///
    /// This function does no coercion as calling it requires mutably borrowing
    /// the vector (and thus it is unwise to reenter the AVM2 runtime to coerce
    /// things). You must use the associated `coerce` fn before storing things
    /// in the vector.
    pub fn push(
        &mut self,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        self.check_fixed(activation)?;
        self.grow(1, activation)?; // Mission 127 (C3)
        if self.storage.typed(value, |l, x| l.push(x), |l, x| l.push(x)).is_some() {
            return Ok(());
        }
        match self.storage.packed_for(value) {
            Ok((p, q)) => p.push(q),
            Err(w) => w.push(value),
        }

        Ok(())
    }

    /// Pop a value off the end of the vector.
    ///
    /// This function returns an error if the vector is fixed.
    pub fn pop(&mut self, activation: &mut Activation<'_, 'gc>) -> Result<Value<'gc>, Error<'gc>> {
        self.check_fixed(activation)?;

        let popped = match &mut self.storage {
            Store::P(v) => v.pop().map(|p| p.get()),
            Store::W(v) => v.pop(),
            Store::F(v) => v.pop().map(Value::Number),
            Store::I(v) => v.pop().map(Value::Integer),
        };
        if let Some(v) = popped {
            Ok(v)
        } else if let Some(value_type) = self.value_type() {
            if value_type.is_builtin_numeric() {
                Ok(Value::Integer(0))
            } else {
                Ok(Value::Undefined)
            }
        } else {
            Ok(Value::Undefined)
        }
    }

    /// Push a value to the end of the vector.
    ///
    /// This function returns an error if the vector is fixed.
    ///
    /// This function does no coercion as calling it requires mutably borrowing
    /// the vector (and thus it is unwise to reenter the AVM2 runtime to coerce
    /// things). You must use the associated `coerce` fn before storing things
    /// in the vector.
    pub fn unshift(
        &mut self,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        self.check_fixed(activation)?;

        self.grow(1, activation)?; // Mission 155.2 (H)
        if self.storage.typed(value, |l, x| l.insert(0, x), |l, x| l.insert(0, x)).is_some() {
            return Ok(());
        }
        match self.storage.packed_for(value) {
            Ok((p, q)) => p.insert(0, q),
            Err(w) => w.insert(0, value),
        }

        Ok(())
    }

    /// Pop a value off the start of the vector.
    ///
    /// This function returns an error if the vector is fixed.
    pub fn shift(
        &mut self,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        self.check_fixed(activation)?;

        if self.storage.len() != 0 {
            Ok(match &mut self.storage {
                Store::P(v) => v.remove(0).get(),
                Store::W(v) => v.remove(0),
                Store::F(v) => Value::Number(v.remove(0)),
                Store::I(v) => Value::Integer(v.remove(0)),
            })
        } else if let Some(value_type) = self.value_type() {
            if value_type.is_builtin_numeric() {
                Ok(Value::Integer(0))
            } else {
                Ok(Value::Undefined)
            }
        } else {
            Ok(Value::Undefined)
        }
    }

    /// Insert a value at a specific position in the vector.
    ///
    /// This function returns an error if the vector is fixed.
    ///
    /// This function does no coercion as calling it requires mutably borrowing
    /// the vector (and thus it is unwise to reenter the AVM2 runtime to coerce
    /// things). You must use the associated `coerce` fn before storing things
    /// in the vector.
    ///
    /// Negative bounds are supported and treated as indexing from the end of
    /// the array, backwards.
    pub fn insert(
        &mut self,
        position: i32,
        value: Value<'gc>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<(), Error<'gc>> {
        self.check_fixed(activation)?;

        let position = self.clamp_parameter_index(position);
        let end = position >= self.storage.len();
        self.grow(1, activation)?; // Mission 155.2 (H)
        // `position` is clamped to the length: insert at the end = push
        if self.storage.typed(value, |l, x| l.insert(position, x), |l, x| l.insert(position, x)).is_some() {
            return Ok(());
        }
        match self.storage.packed_for(value) {
            Ok((p, q)) => {
                if end {
                    p.push(q)
                } else {
                    p.insert(position, q)
                }
            }
            Err(w) => {
                if end {
                    w.push(value)
                } else {
                    w.insert(position, value)
                }
            }
        }

        Ok(())
    }

    /// Remove a value from a specific position in the vector.
    ///
    /// This function returns an error if the vector is fixed, empty, or being
    /// indexed out of bounds. Otherwise, it returns the removed value.
    ///
    /// Negative bounds are supported and treated as indexing from the end of
    /// the array, backwards. Negative arrays are *not* subject to the bounds
    /// check error.
    pub fn remove(
        &mut self,
        position: i32,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Value<'gc>, Error<'gc>> {
        self.check_fixed(activation)?;

        let position = if position < 0 {
            max(position + self.storage.len() as i32, 0) as usize
        } else {
            position as usize
        };

        if position >= self.storage.len() {
            Err(make_error_1125(activation, position as f64, self.length()))
        } else {
            Ok(match &mut self.storage {
                Store::P(v) => v.remove(position).get(),
                Store::W(v) => v.remove(position),
                Store::F(v) => Value::Number(v.remove(position)),
                Store::I(v) => Value::Integer(v.remove(position)),
            })
        }
    }

    /// Reverse the vector's storage.
    pub fn reverse(&mut self) {
        match &mut self.storage {
            Store::P(v) => v.reverse(),
            Store::W(v) => v.reverse(),
            Store::F(v) => v.reverse(),
            Store::I(v) => v.reverse(),
        }
    }

    /// Iterate over vector values.
    pub fn iter<'a>(
        &'a self,
    ) -> impl DoubleEndedIterator<Item = Value<'gc>> + ExactSizeIterator<Item = Value<'gc>> + 'a
    {
        VectorIter { s: &self.storage, front: 0, back: self.storage.len() }
    }

    /// Replace this vector's storage with new values.
    ///
    /// See also [`Self::replace_storage_with_iter`] to avoid unnecessarily collecting to a Vec.
    pub fn replace_storage(&mut self, new_storage: Vec<Value<'gc>>) {
        self.storage = Store::from_typed(new_storage, self.value_type);
    }

    /// Replace the contents of the vector's storage with the contents of an iterator, reusing the existing allocation if possible.
    pub fn replace_storage_with_iter<I>(&mut self, iter: I)
    where
        I: IntoIterator<Item = Value<'gc>>,
    {
        match &mut self.storage {
            Store::P(v) => v.clear(),
            Store::W(v) => v.clear(),
            Store::F(v) => v.clear(),
            Store::I(v) => v.clear(),
        }
        for x in iter {
            if self.storage.typed(x, |l, n| l.push(n), |l, n| l.push(n)).is_some() {
                continue;
            }
            match self.storage.packed_for(x) {
                Ok((p, q)) => p.push(q),
                Err(w) => w.push(x),
            }
        }
    }

    pub fn splice<R>(
        &mut self,
        range: R,
        replace_with: Vec<Value<'gc>>,
    ) -> Result<Vec<Value<'gc>>, Error<'gc>>
    where
        R: Clone + SliceIndex<[Value<'gc>], Output = [Value<'gc>]> + RangeBounds<usize>,
    {
        // NOTE: no fixed check here for bug compatibility
        if let Store::P(p) = &mut self.storage {
            let packed: Option<Vec<PackedValue<'gc>>> = replace_with.iter().map(|v| PackedValue::try_pack(*v)).collect();
            if let Some(packed) = packed {
                let (a, b) = (range.start_bound().cloned(), range.end_bound().cloned());
                return Ok(p.splice((a, b), packed).map(|x| x.get()).collect());
            }
        }
        // Mission 156 (E1): a typed list stays typed when every new value fits
        let (a, b) = (range.start_bound().cloned(), range.end_bound().cloned());
        match &mut self.storage {
            Store::F(l) => {
                if let Some(new) = replace_with.iter().map(|v| as_f64(*v)).collect::<Option<Vec<f64>>>() {
                    return Ok(l.splice((a, b), new).map(Value::Number).collect());
                }
            }
            Store::I(l) => {
                if let Some(new) = replace_with.iter().map(|v| match v { Value::Integer(n) => Some(*n), _ => None }).collect::<Option<Vec<i32>>>() {
                    return Ok(l.splice((a, b), new).map(Value::Integer).collect());
                }
            }
            _ => {}
        }
        let w = self.storage.widen();
        Ok(w.splice(range, replace_with).collect())
    }

    /// WiiFlash Mission 130 (D5): `splice`, returning the removed values as a new storage (is_fixed false, this
    /// vector's value type). A packed vector moves its removed elements as they are (no Vec<Value> in between).
    /// Mission 155.2 (H): both lists get their room first, fallibly; on refusal nothing was moved.
    pub fn m130_splice_new(
        &mut self,
        range: std::ops::Range<usize>,
        replace_with: Vec<Value<'gc>>,
        activation: &mut Activation<'_, 'gc>,
    ) -> Result<Self, Error<'gc>> {
        let value_type = self.value_type;
        self.grow(replace_with.len().saturating_sub(range.len()), activation)?;
        if let Store::W(w) = &mut self.storage {
            let mut removed = Vec::new();
            m1552_room(activation, &mut removed, range.len())?;
            removed.extend(w.splice(range, replace_with));
            return Ok(VectorStorage { storage: Store::from_typed(removed, value_type), is_fixed: false, value_type });
        }
        // Mission 156 (E1): the removed numbers go straight into the new typed list
        let room = range.len();
        match &mut self.storage {
            Store::F(l) => {
                if let Some(new) = replace_with.iter().map(|v| as_f64(*v)).collect::<Option<Vec<f64>>>() {
                    let mut removed = Vec::new();
                    m1552_room(activation, &mut removed, room)?;
                    removed.extend(l.splice(range, new));
                    return Ok(VectorStorage { storage: Store::F(removed), is_fixed: false, value_type });
                }
            }
            Store::I(l) => {
                if let Some(new) = replace_with.iter().map(|v| match v { Value::Integer(n) => Some(*n), _ => None }).collect::<Option<Vec<i32>>>() {
                    let mut removed = Vec::new();
                    m1552_room(activation, &mut removed, room)?;
                    removed.extend(l.splice(range, new));
                    return Ok(VectorStorage { storage: Store::I(removed), is_fixed: false, value_type });
                }
            }
            _ => {}
        }
        if let Store::P(p) = &mut self.storage {
            let packed: Option<Vec<PackedValue<'gc>>> = replace_with.iter().map(|v| PackedValue::try_pack(*v)).collect();
            if let Some(packed) = packed {
                let (a, b) = (range.start_bound().cloned(), range.end_bound().cloned());
                let removed: Vec<PackedValue<'gc>> = p.splice((a, b), packed).collect();
                return Ok(VectorStorage { storage: Store::P(removed), is_fixed: false, value_type });
            }
        }
        let removed = self.splice(range, replace_with)?;
        Ok(VectorStorage::from_values(removed, false, value_type))
    }

    /// Capacity of the element store (census).
    pub fn m130_capacity(&self) -> usize {
        self.storage.capacity()
    }
}

#[cfg(test)]
mod m156_tests {
    use super::*;
    fn put<'gc>(s: &mut Store<'gc>, v: Value<'gc>) {
        if s.typed(v, |l, x| l.push(x), |l, x| l.push(x)).is_none() {
            match s.packed_for(v) {
                Ok((p, q)) => p.push(q),
                Err(w) => w.push(v),
            }
        }
    }
    fn bits(v: Option<Value<'_>>) -> (u8, u64) {
        match v {
            Some(Value::Integer(i)) => (1, i as u32 as u64),
            Some(Value::Number(n)) => (2, n.to_bits()),
            _ => (0, 0),
        }
    }
    /// A uint above i32::MAX is a Number: it widens an integer store once, and nothing stored before or after changes.
    #[test]
    fn m15_m156_number_stores_keep_every_value() {
        let mut s = Store::I(Vec::new());
        let v: Vec<Value<'_>> = vec![Value::Integer(0), Value::Integer(i32::MIN), Value::Integer(i32::MAX), Value::Number(2147483648.0),
            Value::Number(4294967295.0), Value::Integer(-1), Value::Integer(7)];
        for (i, x) in v.iter().enumerate() {
            put(&mut s, *x);
            assert_eq!(matches!(s, Store::I(_)), i < 3, "wide from the first value that is no i32");
        }
        assert_eq!(s.len(), v.len());
        for (i, x) in v.iter().enumerate() {
            assert_eq!(bits(s.get(i)), bits(Some(*x)));
        }
        let n = [0.0, -0.0, 1.5, f64::INFINITY, f64::NAN, f64::from_bits(0xFFFE_0001_8000_1234), f64::from_bits(1), f64::MAX];
        let mut s = Store::F(Vec::new());
        n.iter().for_each(|x| put(&mut s, Value::Number(*x)));
        assert!(matches!(s, Store::F(_)));
        n.iter().enumerate().for_each(|(i, x)| assert_eq!(bits(s.get(i)), (2, x.to_bits())));
        assert_eq!(bits(s.get(n.len())), (0, 0));
    }
}
