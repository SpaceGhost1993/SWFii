//! WiiFlash Mission 155.2 (G): the list of a shape's draws (tessellator and GX renderer). One Vec, as before, for as long
//! as its block can grow; when the larger block is refused, the list continues in chunks of CHUNK entries. Before, a shape cut
//! into small pieces because memory was broken up needed one LARGER block for its list of pieces (Fancy Pants 2, PC, 48 KiB
//! blocks: the ground had 20 pieces missing with 16 KiB pieces and 387 with 4 KiB pieces). m1552-off.txt = Vec only.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
/// [lists continued in chunks, chunks made]
pub static STATS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
const CHUNK: usize = 16;

pub fn line() -> String {
    format!("shape piece lists in chunks {} ({} chunks), draw command lists: {} parts", STATS[0].load(Relaxed), STATS[1].load(Relaxed),
        crate::commands::WIIFLASH_M1552_CMD_PARTS.load(Relaxed))
}

pub struct Pieces<T> {
    first: Vec<T>,
    rest: Vec<Vec<T>>,
}

impl<T> Default for Pieces<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Pieces<T> {
    pub const fn new() -> Self {
        Self { first: Vec::new(), rest: Vec::new() }
    }

    /// Room for `n` pushes (n <= CHUNK) without a further allocation.
    #[inline]
    pub fn try_reserve(&mut self, n: usize) -> Result<(), ()> {
        if self.rest.is_empty() && self.first.try_reserve(n).is_ok() {
            return Ok(());
        }
        self.chunk(n)
    }

    /// The refused case of `try_reserve` (public for tests).
    #[cold]
    pub fn chunk(&mut self, n: usize) -> Result<(), ()> {
        if self.rest.last().is_some_and(|c| c.capacity() - c.len() >= n) {
            return Ok(());
        }
        if !ON.load(Relaxed) {
            return Err(());
        }
        let mut c = Vec::new();
        c.try_reserve_exact(n.max(CHUNK)).map_err(|_| ())?;
        self.rest.try_reserve(1).map_err(|_| ())?;
        STATS[0].fetch_add(self.rest.is_empty() as u32, Relaxed);
        STATS[1].fetch_add(1, Relaxed);
        self.rest.push(c);
        Ok(())
    }

    /// (after `try_reserve`)
    #[inline]
    pub fn push(&mut self, v: T) {
        match self.rest.last_mut() {
            Some(c) => c.push(v),
            None => self.first.push(v),
        }
    }

    pub fn len(&self) -> usize {
        self.first.len() + self.rest.iter().map(|c| c.len()).sum::<usize>()
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_empty() && self.rest.iter().all(|c| c.is_empty())
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.first.iter().chain(self.rest.iter().flatten())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.first.iter_mut().chain(self.rest.iter_mut().flatten())
    }

    pub fn get(&self, mut i: usize) -> Option<&T> {
        if i < self.first.len() {
            return self.first.get(i);
        }
        i -= self.first.len();
        for c in &self.rest {
            if i < c.len() {
                return c.get(i);
            }
            i -= c.len();
        }
        None
    }
}

impl<T> IntoIterator for Pieces<T> {
    type Item = T;
    type IntoIter = std::iter::Chain<std::vec::IntoIter<T>, std::iter::Flatten<std::vec::IntoIter<Vec<T>>>>;
    fn into_iter(self) -> Self::IntoIter {
        self.first.into_iter().chain(self.rest.into_iter().flatten())
    }
}

impl<'a, T> IntoIterator for &'a Pieces<T> {
    type Item = &'a T;
    type IntoIter = std::iter::Chain<std::slice::Iter<'a, T>, std::iter::Flatten<std::slice::Iter<'a, Vec<T>>>>;
    fn into_iter(self) -> Self::IntoIter {
        self.first.iter().chain(self.rest.iter().flatten())
    }
}
