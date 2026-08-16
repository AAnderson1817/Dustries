//! Stateless, position-keyed randomness.
//!
//! There is deliberately no RNG *object* in this kernel. Every stochastic
//! decision derives its randomness from a hash of
//! `(seed, x, y, tick, stream)`, so the value a cell sees depends only on
//! where and when it is — never on how many cells were processed before it.
//!
//! That property is what makes the sweep order, the chunk decomposition, and
//! (later) the thread count irrelevant to the result. A shared mutable RNG
//! stream would couple every cell's outcome to traversal order and make
//! multithreading a behavioural change rather than a scheduling change.

/// Chris Wellons' `lowbias32` finaliser: strong avalanche, three multiplies.
#[inline(always)]
pub fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Distinct constants per axis so that `(x, y)` and `(y, x)` do not collide,
/// and wrapping *adds* rather than XOR so mirrored coordinates do not cancel.
#[inline(always)]
pub fn keyed(seed: u32, x: i32, y: i32, tick: u64, stream: u32) -> u32 {
    let h = seed
        .wrapping_add((x as u32).wrapping_mul(0x9E37_79B1))
        .wrapping_add((y as u32).wrapping_mul(0x85EB_CA77))
        .wrapping_add((tick as u32).wrapping_mul(0xC2B2_AE3D))
        .wrapping_add(stream.wrapping_mul(0x27D4_EB2F));
    mix32(h)
}

/// Uniform bool.
#[inline(always)]
pub fn keyed_bool(seed: u32, x: i32, y: i32, tick: u64, stream: u32) -> bool {
    keyed(seed, x, y, tick, stream) & 0x8000_0000 != 0
}

/// Bernoulli trial with probability `num / den`.
#[inline(always)]
pub fn keyed_chance(seed: u32, x: i32, y: i32, tick: u64, stream: u32, num: u32, den: u32) -> bool {
    if num == 0 {
        return false;
    }
    if num >= den {
        return true;
    }
    // Take the high 16 bits: the low bits of a multiply-xorshift finaliser are
    // the weakest, and 16 bits is ample resolution for a per-tick probability.
    let r = (keyed(seed, x, y, tick, stream) >> 16) & 0xFFFF;
    r * den < num * 0x1_0000
}

/// Stream ids. Each stochastic rule owns one so that adding a rule cannot
/// shift the values seen by an existing rule.
pub mod stream {
    pub const POWDER_TIEBREAK: u32 = 1;
    pub const DENSITY_SWAP: u32 = 2;
    pub const REPOSE_SLIP: u32 = 3;
    pub const LIQUID_FLIP: u32 = 4;
    pub const GAS_RISE: u32 = 5;
    pub const GAS_JITTER: u32 = 6;
    pub const REACTION: u32 = 7;
    pub const VARIANT: u32 = 8;
    pub const HEAT_RELAX: u32 = 9;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_pure() {
        assert_eq!(keyed(7, 10, 20, 30, 1), keyed(7, 10, 20, 30, 1));
        assert_ne!(keyed(7, 10, 20, 30, 1), keyed(7, 10, 20, 31, 1));
        assert_ne!(keyed(7, 10, 20, 30, 1), keyed(7, 10, 20, 30, 2));
        assert_ne!(keyed(7, 10, 20, 30, 1), keyed(8, 10, 20, 30, 1));
    }

    /// Transposed and mirrored coordinates must not alias, or piles grow
    /// diagonal seams and columns develop visible periodic structure.
    #[test]
    fn coordinates_do_not_alias() {
        assert_ne!(keyed(1, 5, 9, 0, 1), keyed(1, 9, 5, 0, 1));
        assert_ne!(keyed(1, -5, 9, 0, 1), keyed(1, 5, 9, 0, 1));
        assert_ne!(keyed(1, 5, -9, 0, 1), keyed(1, 5, 9, 0, 1));
    }

    #[test]
    fn bool_is_balanced_over_a_plane() {
        let mut t = 0u32;
        let n = 128 * 128;
        for y in 0..128 {
            for x in 0..128 {
                if keyed_bool(0xC0FFEE, x, y, 0, stream::POWDER_TIEBREAK) {
                    t += 1;
                }
            }
        }
        // 4-sigma on n=16384 is ~256.
        let dev = (t as i32 - n / 2).abs();
        assert!(dev < 256, "left/right bias too large: {t} of {n}");
    }

    #[test]
    fn chance_matches_its_nominal_rate() {
        for &(num, den) in &[(1u32, 4u32), (1, 2), (3, 4), (1, 10)] {
            let mut hits = 0u32;
            let n = 20000;
            for i in 0..n {
                if keyed_chance(9, i, 0, 0, stream::DENSITY_SWAP, num, den) {
                    hits += 1;
                }
            }
            let expect = n as f64 * num as f64 / den as f64;
            let sigma =
                (n as f64 * (num as f64 / den as f64) * (1.0 - num as f64 / den as f64)).sqrt();
            assert!(
                (hits as f64 - expect).abs() < 5.0 * sigma,
                "{num}/{den}: got {hits}, expected ~{expect}"
            );
        }
    }

    #[test]
    fn chance_saturates() {
        assert!(!keyed_chance(1, 2, 3, 4, 1, 0, 100));
        assert!(keyed_chance(1, 2, 3, 4, 1, 100, 100));
        assert!(keyed_chance(1, 2, 3, 4, 1, 200, 100));
    }
}
