//! The material registry.
//!
//! Ids are the canonical ones from the technical spec (Appendix A §3), kept
//! even where the intervening ids are unused, so that adding WET_SAND's
//! neighbours later never renumbers an existing save or palette.
//!
//! Densities are **kg/m³ × 10**. The ×10 keeps sub-unit gas densities (steam
//! 0.6, air 1.0) distinct under integer-only arithmetic, which the whole
//! kernel requires: floating point would make determinism depend on the
//! compiler's fast-math mood.

use crate::cell::Cell;

pub type MatId = u8;

pub const AIR: MatId = 0;
pub const BEDROCK: MatId = 1;
pub const STONE: MatId = 2;
pub const SAND: MatId = 4;
pub const WET_SAND: MatId = 5;
pub const GRAVEL: MatId = 6;
pub const GOLD_DUST: MatId = 9;
pub const WATER: MatId = 15;
pub const OIL: MatId = 16;
pub const LAVA: MatId = 18;
pub const STEAM: MatId = 19;
pub const ICE: MatId = 23;

/// Density difference at which a displacement becomes certain. Tunable knob
/// for how briskly heavy things sink through light fluids.
pub const RHO_SCALE: u32 = 20_000;

/// Hard clamp on how far one cell may travel in a single tick. Also the halo
/// width a future parallel scheduler must reserve, so it may never exceed
/// half a chunk.
pub const MAX_MOVE: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// Vacuum. Displaced by everything, simulated as nothing.
    Empty,
    /// Never moves under its own rules. Terrain, ice, machine hulls.
    Static,
    /// Falls, stacks, holds a slope.
    Powder,
    /// Falls, spreads laterally, holds no slope.
    Liquid,
    /// Rises, pools against ceilings, spreads laterally.
    Gas,
}

#[derive(Clone, Copy)]
pub struct Material {
    pub name: &'static str,
    pub class: Class,
    /// kg/m³ × 10.
    pub density: u32,
    /// Lateral cells a fluid may search per tick.
    pub dispersion: u32,
    /// Chance numerator (over `SLIP_DEN`) that a powder takes a diagonal step
    /// when it is free to. This sets how *fast* a pile relaxes, not how steep
    /// it ends up — a probability alone always converges to the same ~45°
    /// cone, it just takes longer.
    pub slip: u32,
    /// Occupied neighbours (of 8) needed to hold a grain against slipping.
    /// This is the actual angle-of-repose knob: a low threshold means a grain
    /// clings with little support, which is a steep pile.
    pub cohesion: u32,
    /// Chance numerator (over `VISC_DEN`) that a liquid *skips* its lateral
    /// move this tick. High values crawl (lava); zero flows freely (water).
    pub viscosity: u32,
    /// Base colour, plus how far per-cell variant jitter may shift it.
    pub color: [u8; 3],
    pub jitter: u8,

    // ---- thermal ----
    /// Fraction (over 256) of the gap to ambient this material closes per
    /// tick. Zero means the material ignores temperature entirely.
    pub conductivity: u32,
    /// Temperature at or above which this becomes `hot_to`, in K8 units
    /// (kelvin / 8). Zero means no transition on heating.
    pub hot_point: u8,
    pub hot_to: MatId,
    /// Temperature at or below which this becomes `cold_to`, in K8 units.
    /// Zero means no transition on cooling.
    pub cold_point: u8,
    pub cold_to: MatId,
    /// Non-zero makes the material a heat source held at this K8 temperature.
    pub pinned: u8,
}

pub const SLIP_DEN: u32 = 16;
pub const VISC_DEN: u32 = 16;

impl Material {
    const fn inert(name: &'static str) -> Self {
        Material {
            name,
            class: Class::Static,
            density: 30_000,
            dispersion: 0,
            slip: 0,
            cohesion: 0,
            viscosity: 0,
            color: [255, 0, 255],
            jitter: 0,
            conductivity: 80,
            hot_point: 0,
            hot_to: AIR,
            cold_point: 0,
            cold_to: AIR,
            pinned: 0,
        }
    }

    #[inline(always)]
    pub fn is_fluid(&self) -> bool {
        matches!(self.class, Class::Liquid | Class::Gas)
    }

    /// Can something else move *into* a cell of this material at all?
    /// Powders and statics block; empties and fluids may be displaced subject
    /// to the density test.
    #[inline(always)]
    pub fn is_displaceable(&self) -> bool {
        matches!(self.class, Class::Empty | Class::Liquid | Class::Gas)
    }
}

const fn build() -> [Material; 256] {
    // Unknown ids read as inert magenta rather than panicking: a corrupt save
    // should look wrong on screen, not take the process down.
    let mut t = [Material::inert("unknown"); 256];

    t[AIR as usize] = Material {
        name: "air",
        class: Class::Empty,
        density: 10,
        dispersion: 0,
        slip: 0,
        cohesion: 0,
        viscosity: 0,
        color: [14, 16, 24],
        jitter: 0,
        conductivity: 0,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[BEDROCK as usize] = Material {
        name: "bedrock",
        class: Class::Static,
        density: 30_000,
        dispersion: 0,
        slip: 0,
        cohesion: 0,
        viscosity: 0,
        color: [38, 36, 42],
        jitter: 6,
        conductivity: 80,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[STONE as usize] = Material {
        name: "stone",
        class: Class::Static,
        density: 26_000,
        dispersion: 0,
        slip: 0,
        cohesion: 0,
        viscosity: 0,
        color: [92, 90, 98],
        jitter: 10,
        conductivity: 120,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[SAND as usize] = Material {
        name: "sand",
        class: Class::Powder,
        density: 16_000,
        dispersion: 0,
        slip: 14,
        cohesion: 5,
        viscosity: 0,
        color: [201, 172, 96],
        jitter: 18,
        conductivity: 60,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[WET_SAND as usize] = Material {
        name: "wet_sand",
        class: Class::Powder,
        density: 19_000,
        // Cohesion: rarely slips, so it stands in steep banks.
        slip: 3,
        cohesion: 2,
        dispersion: 0,
        viscosity: 0,
        color: [138, 114, 68],
        jitter: 12,
        conductivity: 90,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[GRAVEL as usize] = Material {
        name: "gravel",
        class: Class::Powder,
        density: 18_000,
        dispersion: 0,
        slip: 9,
        cohesion: 4,
        viscosity: 0,
        color: [124, 118, 110],
        jitter: 16,
        conductivity: 80,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[GOLD_DUST as usize] = Material {
        name: "gold_dust",
        class: Class::Powder,
        density: 193_000,
        dispersion: 0,
        slip: 12,
        cohesion: 5,
        viscosity: 0,
        color: [222, 176, 52],
        jitter: 14,
        conductivity: 200,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[WATER as usize] = Material {
        name: "water",
        class: Class::Liquid,
        density: 10_000,
        dispersion: 5,
        slip: 0,
        cohesion: 0,
        viscosity: 0,
        color: [58, 108, 196],
        jitter: 10,
        conductivity: 100,
        hot_point: 47,
        hot_to: STEAM,
        cold_point: 33,
        cold_to: ICE,
        pinned: 0,
    };
    t[OIL as usize] = Material {
        name: "oil",
        class: Class::Liquid,
        density: 9_000,
        dispersion: 3,
        slip: 0,
        cohesion: 0,
        viscosity: 4,
        color: [72, 60, 44],
        jitter: 8,
        conductivity: 50,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };
    t[LAVA as usize] = Material {
        name: "lava",
        class: Class::Liquid,
        density: 27_000,
        dispersion: 1,
        slip: 0,
        cohesion: 0,
        viscosity: 14,
        color: [222, 96, 34],
        jitter: 16,
        conductivity: 200,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 0,
        cold_to: AIR,
        pinned: 150,
    };
    t[STEAM as usize] = Material {
        name: "steam",
        class: Class::Gas,
        density: 6,
        dispersion: 4,
        slip: 0,
        cohesion: 0,
        viscosity: 0,
        color: [178, 190, 206],
        jitter: 10,
        // Gases are poor conductors. This is also the knob that decides how
        // far a plume travels before it condenses.
        conductivity: 8,
        hot_point: 0,
        hot_to: AIR,
        cold_point: 40,
        cold_to: WATER,
        pinned: 0,
    };
    t[ICE as usize] = Material {
        name: "ice",
        class: Class::Static,
        density: 9_170,
        dispersion: 0,
        slip: 0,
        cohesion: 0,
        viscosity: 0,
        color: [150, 194, 220],
        jitter: 10,
        conductivity: 90,
        hot_point: 35,
        hot_to: WATER,
        cold_point: 0,
        cold_to: AIR,
        pinned: 0,
    };

    t
}

pub static MATERIALS: [Material; 256] = build();

#[inline(always)]
pub fn info(m: MatId) -> &'static Material {
    &MATERIALS[m as usize]
}

#[inline(always)]
pub fn class_of(m: MatId) -> Class {
    MATERIALS[m as usize].class
}

#[inline(always)]
pub fn density_of(m: MatId) -> u32 {
    MATERIALS[m as usize].density
}

/// Resolve a cell to its display colour, applying per-cell variant jitter.
/// Fluids read 3 variant bits (bit 11 belongs to the simulation); everything
/// else reads 4.
pub fn color_of(c: Cell) -> [u8; 3] {
    let m = crate::cell::mat(c);
    let info = info(m);
    let v = if info.is_fluid() {
        crate::cell::variant_fluid(c)
    } else {
        crate::cell::variant(c)
    };
    if info.jitter == 0 {
        return info.color;
    }
    // Map variant onto a symmetric offset in [-jitter, +jitter].
    let span: i32 = if info.is_fluid() { 7 } else { 15 };
    let off = ((v as i32 * 2 - span) * info.jitter as i32) / span.max(1);
    let mut out = [0u8; 3];
    let mut i = 0;
    while i < 3 {
        out[i] = (info.color[i] as i32 + off).clamp(0, 255) as u8;
        i += 1;
    }
    out
}

/// Material ids a brush may paint, in palette order.
pub const PALETTE: &[MatId] = &[
    AIR, SAND, WATER, STONE, WET_SAND, GRAVEL, GOLD_DUST, OIL, LAVA, STEAM, ICE, BEDROCK,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_ordering_drives_the_separation_mechanic() {
        // Gold must plummet through sand; sand must sink in water; oil floats.
        assert!(density_of(GOLD_DUST) > density_of(SAND));
        assert!(density_of(SAND) > density_of(WATER));
        assert!(density_of(WATER) > density_of(OIL));
        assert!(density_of(OIL) > density_of(AIR));
        assert!(density_of(AIR) > density_of(STEAM));
        // Ice floats on water; that is a deliberate physical choice.
        assert!(density_of(ICE) < density_of(WATER));
    }

    #[test]
    fn displaceability_matches_class() {
        assert!(info(AIR).is_displaceable());
        assert!(info(WATER).is_displaceable());
        assert!(info(STEAM).is_displaceable());
        assert!(!info(SAND).is_displaceable());
        assert!(!info(STONE).is_displaceable());
    }

    #[test]
    fn unknown_ids_are_inert_not_panics() {
        assert_eq!(info(200).class, Class::Static);
        assert_eq!(info(255).name, "unknown");
    }

    #[test]
    fn colors_stay_in_gamut_across_all_variants() {
        for &m in PALETTE {
            for v in 0..16u32 {
                let c = crate::cell::with_variant(crate::cell::with_mat(0, m), v);
                let _ = color_of(c); // clamped internally; must not panic
            }
        }
    }
}
