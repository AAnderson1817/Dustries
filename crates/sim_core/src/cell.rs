//! The packed cell word.
//!
//! One `u32` per cell, laid out per Appendix A §2 of the technical spec. The
//! packing is deliberate: a single flat `Vec<u32>` is one cache line per 16
//! cells, it uploads to a renderer without a transform, and it is the unit an
//! atomic would operate on if this kernel is later parallelised.
//!
//! Field layout:
//!
//! ```text
//!  bits  0..=7   matId    material id (see `material`)
//!  bits  8..=10  variant  colour-jitter seed (3 bits)
//!  bit   11      flowDir  LIQUID/GAS only: persistent lateral direction.
//!                         Non-fluid classes use it as a 4th variant bit.
//!  bits 12..=15  aux      per-material payload (moisture, latent progress)
//!  bits 16..=23  temp     temperature, T_K = temp * 8  (reserved; stage 2)
//!  bits 24..=26  vel      falling-momentum counter, 0..=7
//!  bit  27       parity   "already moved this tick" when == tick & 1
//!  bits 28..=31  life     lifetime / decay counter
//! ```
//!
//! Invariant: `AIR` is the all-zero word, so a freshly allocated world is a
//! valid empty world and `Vec::resize(.., 0)` is a legal clear.

pub type Cell = u32;

pub const SH_MAT: u32 = 0;
pub const SH_VARIANT: u32 = 8;
pub const SH_FLOW: u32 = 11;
pub const SH_AUX: u32 = 12;
pub const SH_TEMP: u32 = 16;
pub const SH_VEL: u32 = 24;
pub const SH_PARITY: u32 = 27;
pub const SH_LIFE: u32 = 28;

pub const M_MAT: u32 = 0xFF;
/// Fluids get 3 variant bits; bit 11 is their flowDir field.
pub const M_VARIANT: u32 = 0x7;
/// Non-fluids get the full 4 bits, flowDir being meaningless for them.
pub const M_VARIANT_WIDE: u32 = 0xF;
pub const M_FLOW: u32 = 0x1;
pub const M_AUX: u32 = 0xF;
pub const M_TEMP: u32 = 0xFF;
pub const M_VEL: u32 = 0x7;
pub const M_LIFE: u32 = 0xF;

/// The zero-word invariant: an empty cell is literally `0`.
pub const CELL_AIR: Cell = 0;

/// Largest value the 3-bit `vel` counter can hold.
pub const VEL_MAX: u32 = 7;

#[inline(always)]
pub fn mat(c: Cell) -> u8 {
    ((c >> SH_MAT) & M_MAT) as u8
}

#[inline(always)]
pub fn with_mat(c: Cell, m: u8) -> Cell {
    (c & !(M_MAT << SH_MAT)) | ((m as u32) << SH_MAT)
}

#[inline(always)]
pub fn variant(c: Cell) -> u32 {
    (c >> SH_VARIANT) & M_VARIANT_WIDE
}

#[inline(always)]
pub fn with_variant(c: Cell, v: u32) -> Cell {
    (c & !(M_VARIANT_WIDE << SH_VARIANT)) | ((v & M_VARIANT_WIDE) << SH_VARIANT)
}

/// Fluid colour jitter reads only 3 bits, leaving bit 11 to the simulation.
#[inline(always)]
pub fn variant_fluid(c: Cell) -> u32 {
    (c >> SH_VARIANT) & M_VARIANT
}

#[inline(always)]
pub fn flow(c: Cell) -> u32 {
    (c >> SH_FLOW) & M_FLOW
}

/// `d` is 0 for left, 1 for right.
#[inline(always)]
pub fn with_flow(c: Cell, d: u32) -> Cell {
    (c & !(M_FLOW << SH_FLOW)) | ((d & M_FLOW) << SH_FLOW)
}

#[inline(always)]
pub fn aux(c: Cell) -> u32 {
    (c >> SH_AUX) & M_AUX
}

#[inline(always)]
pub fn with_aux(c: Cell, a: u32) -> Cell {
    (c & !(M_AUX << SH_AUX)) | ((a & M_AUX) << SH_AUX)
}

#[inline(always)]
pub fn temp(c: Cell) -> u32 {
    (c >> SH_TEMP) & M_TEMP
}

#[inline(always)]
pub fn with_temp(c: Cell, t: u32) -> Cell {
    (c & !(M_TEMP << SH_TEMP)) | ((t & M_TEMP) << SH_TEMP)
}

#[inline(always)]
pub fn vel(c: Cell) -> u32 {
    (c >> SH_VEL) & M_VEL
}

#[inline(always)]
pub fn with_vel(c: Cell, v: u32) -> Cell {
    (c & !(M_VEL << SH_VEL)) | ((v & M_VEL) << SH_VEL)
}

#[inline(always)]
pub fn parity(c: Cell) -> u32 {
    (c >> SH_PARITY) & 1
}

#[inline(always)]
pub fn with_parity(c: Cell, p: u32) -> Cell {
    (c & !(1 << SH_PARITY)) | ((p & 1) << SH_PARITY)
}

#[inline(always)]
pub fn life(c: Cell) -> u32 {
    (c >> SH_LIFE) & M_LIFE
}

#[inline(always)]
pub fn with_life(c: Cell, l: u32) -> Cell {
    (c & !(M_LIFE << SH_LIFE)) | ((l & M_LIFE) << SH_LIFE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every setter must leave every other field untouched. This is the test
    /// that catches a bad mask, which is otherwise a silent corruption that
    /// only shows up as drifting temperatures or vanishing lifetimes.
    #[test]
    fn setters_are_field_local() {
        let base = with_life(
            with_parity(
                with_vel(
                    with_temp(with_aux(with_variant(with_mat(0, 0xAB), 0xD), 0x9), 0xC3),
                    5,
                ),
                1,
            ),
            0xE,
        );

        assert_eq!(mat(base), 0xAB);
        assert_eq!(variant(base), 0xD);
        assert_eq!(aux(base), 0x9);
        assert_eq!(temp(base), 0xC3);
        assert_eq!(vel(base), 5);
        assert_eq!(parity(base), 1);
        assert_eq!(life(base), 0xE);

        // Rewrite each field to a different value; all others must survive.
        let m = with_mat(base, 0x12);
        assert_eq!(mat(m), 0x12);
        assert_eq!(
            (variant(m), aux(m), temp(m), vel(m), parity(m), life(m)),
            (0xD, 0x9, 0xC3, 5, 1, 0xE)
        );

        let v = with_vel(base, 2);
        assert_eq!(vel(v), 2);
        assert_eq!(
            (mat(v), variant(v), aux(v), temp(v), parity(v), life(v)),
            (0xAB, 0xD, 0x9, 0xC3, 1, 0xE)
        );

        let t = with_temp(base, 0x07);
        assert_eq!(temp(t), 0x07);
        assert_eq!(
            (mat(t), variant(t), aux(t), vel(t), parity(t), life(t)),
            (0xAB, 0xD, 0x9, 5, 1, 0xE)
        );

        let l = with_life(base, 0x1);
        assert_eq!(life(l), 0x1);
        assert_eq!(
            (mat(l), variant(l), aux(l), temp(l), vel(l), parity(l)),
            (0xAB, 0xD, 0x9, 0xC3, 5, 1)
        );

        let p = with_parity(base, 0);
        assert_eq!(parity(p), 0);
        assert_eq!(
            (mat(p), variant(p), aux(p), temp(p), vel(p), life(p)),
            (0xAB, 0xD, 0x9, 0xC3, 5, 0xE)
        );
    }

    #[test]
    fn flow_shares_the_variant_byte_without_disturbing_it() {
        let c = with_variant(with_mat(CELL_AIR, 15), 0b101);
        let c = with_flow(c, 1);
        assert_eq!(flow(c), 1);
        assert_eq!(variant_fluid(c), 0b101);
        let c = with_flow(c, 0);
        assert_eq!(flow(c), 0);
        assert_eq!(variant_fluid(c), 0b101);
    }

    #[test]
    fn air_is_the_zero_word() {
        assert_eq!(CELL_AIR, 0);
        assert_eq!(mat(CELL_AIR), 0);
    }
}
