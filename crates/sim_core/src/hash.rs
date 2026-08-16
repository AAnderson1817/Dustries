//! Authoritative state hashing.
//!
//! The hash covers everything that can influence a future tick and nothing
//! that cannot. Timings, statistics, and anything derived from the host
//! machine are excluded by construction — if a benchmark could change the
//! hash, the hash would be useless as a determinism check.
//!
//! Sleep state *is* included: a sleeping chunk is not visited, so it changes
//! future evolution and is therefore authoritative.

use crate::world::World;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy)]
pub struct Hasher(u64);

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Hasher {
    pub fn new() -> Self {
        Hasher(FNV_OFFSET)
    }

    #[inline(always)]
    pub fn byte(&mut self, b: u8) {
        self.0 ^= b as u64;
        self.0 = self.0.wrapping_mul(FNV_PRIME);
    }

    #[inline(always)]
    pub fn u32(&mut self, v: u32) {
        for i in 0..4 {
            self.byte((v >> (i * 8)) as u8);
        }
    }

    #[inline(always)]
    pub fn u64(&mut self, v: u64) {
        for i in 0..8 {
            self.byte((v >> (i * 8)) as u8);
        }
    }

    #[inline(always)]
    pub fn i64(&mut self, v: i64) {
        self.u64(v as u64);
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

/// Version tag for the hash *definition*. Bump it when the covered set
/// changes, so stale golden values fail loudly instead of comparing equal by
/// accident.
pub const HASH_VERSION: u32 = 2;

pub fn world_hash(w: &World) -> u64 {
    let mut h = Hasher::new();
    h.u32(HASH_VERSION);
    h.u32(w.seed);
    h.u64(w.tick);
    h.u32(w.w as u32);
    h.u32(w.h as u32);

    for &c in w.cells.iter() {
        h.u32(c);
    }

    h.u32(w.climate_k8 as u32);
    for &a in w.ambient.iter() {
        h.u32(a as u32);
    }

    for c in w.chunks.iter() {
        h.byte(c.awake as u8);
        h.byte(c.quiet);
    }

    for m in 0..256u32 {
        let m = m as u8;
        h.i64(w.ledger.created_of(m));
        h.i64(w.ledger.destroyed_of(m));
        h.i64(w.initial[m as usize]);
    }

    h.finish()
}
