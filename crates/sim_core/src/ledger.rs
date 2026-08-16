//! Mass accounting.
//!
//! Every mutation in this kernel is exactly one of three things:
//!
//! 1. a **swap** of two cells — conservative by construction, never ledgered;
//! 2. an **in-place rewrite** — ledgered as one destroy plus one create;
//! 3. a **command** from outside the simulation — ledgered the same way.
//!
//! Because those are the only primitives, "did we leak matter?" reduces to an
//! equality that can be checked every tick:
//!
//! ```text
//! count(m) == initial(m) + created(m) - destroyed(m)
//! ```
//!
//! The type is a plain reducible accumulator with a `merge`. That is the
//! whole trick for later multithreading: give each worker its own `Ledger`,
//! merge them at the tick barrier, and the audit is unchanged. Designing it
//! as a single global mutable counter is what would have forced a rewrite.

use crate::material::MatId;

#[derive(Clone)]
pub struct Ledger {
    created: [i64; 256],
    destroyed: [i64; 256],
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new()
    }
}

impl Ledger {
    pub fn new() -> Self {
        Ledger {
            created: [0; 256],
            destroyed: [0; 256],
        }
    }

    #[inline(always)]
    pub fn create(&mut self, m: MatId, n: i64) {
        self.created[m as usize] += n;
    }

    #[inline(always)]
    pub fn destroy(&mut self, m: MatId, n: i64) {
        self.destroyed[m as usize] += n;
    }

    /// One material becoming another, in place.
    #[inline(always)]
    pub fn transform(&mut self, from: MatId, to: MatId) {
        self.destroy(from, 1);
        self.create(to, 1);
    }

    /// Fold another scope's accumulator into this one.
    pub fn merge(&mut self, other: &Ledger) {
        for i in 0..256 {
            self.created[i] += other.created[i];
            self.destroyed[i] += other.destroyed[i];
        }
    }

    #[inline]
    pub fn net(&self, m: MatId) -> i64 {
        self.created[m as usize] - self.destroyed[m as usize]
    }

    #[inline]
    pub fn created_of(&self, m: MatId) -> i64 {
        self.created[m as usize]
    }

    #[inline]
    pub fn destroyed_of(&self, m: MatId) -> i64 {
        self.destroyed[m as usize]
    }

    /// Materials with any recorded activity, for reporting.
    pub fn touched(&self) -> Vec<MatId> {
        (0..256u32)
            .filter(|&i| self.created[i as usize] != 0 || self.destroyed[i as usize] != 0)
            .map(|i| i as MatId)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{SAND, WATER, WET_SAND};

    #[test]
    fn merge_is_additive_and_order_independent() {
        let mut a = Ledger::new();
        a.transform(SAND, WET_SAND);
        let mut b = Ledger::new();
        b.destroy(WATER, 3);
        b.create(WET_SAND, 3);

        let mut ab = a.clone();
        ab.merge(&b);
        let mut ba = b.clone();
        ba.merge(&a);

        for m in [SAND, WATER, WET_SAND] {
            assert_eq!(ab.net(m), ba.net(m));
        }
        assert_eq!(ab.net(WET_SAND), 4);
        assert_eq!(ab.net(SAND), -1);
        assert_eq!(ab.net(WATER), -3);
    }

    #[test]
    fn merging_an_empty_scope_changes_nothing() {
        let mut a = Ledger::new();
        a.transform(SAND, WET_SAND);
        let before = a.net(WET_SAND);
        a.merge(&Ledger::new());
        assert_eq!(a.net(WET_SAND), before);
    }
}
