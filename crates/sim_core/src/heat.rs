//! Temperature.
//!
//! Two resolutions, because the two jobs heat does have opposite locality:
//!
//! * **Transport** is smooth and slow, so it runs on a coarse grid — one
//!   value per 8×8 block of cells, stepped every `HEAT_SUBSTEP` ticks. At
//!   1/64 the cells this is nearly free, and diffusion loses nothing
//!   observable at that scale.
//! * **Phase decisions** are sharp and local, so they read the per-cell
//!   `temp` field, which the movement sweep is already touching.
//!
//! Cells exchange heat with the block they sit in; blocks exchange with each
//! other and leak toward a depth-dependent baseline. Air is not simulated as
//! cells at all — the ambient field *is* the air temperature.
//!
//! Everything is integer. The sub-unit remainder of a relaxation step is
//! resolved with a keyed coin flip rather than by rounding, so heat neither
//! stalls on small gradients nor drifts in a fixed direction.

use crate::cell::{self, Cell};
use crate::material::{self, MatId};
use crate::rng::{self, stream};
use crate::world::World;

/// Fixed-point fraction bits on the ambient grid. Ambient is stored in
/// `K8 << AMB_SHIFT`, where one K8 unit is the 8 K step of the cell field.
pub const AMB_SHIFT: i32 = 8;
pub const AMB_ONE: i32 = 1 << AMB_SHIFT;

/// Edge of an ambient block, in cells.
pub const BLOCK: i32 = 8;
/// Cells per block, and therefore the heat-capacity ratio between one cell
/// and its block.
const BLOCK_CELLS: i32 = BLOCK * BLOCK;

/// Ticks between coarse-grid passes.
pub const HEAT_SUBSTEP: u64 = 4;

/// Latent-heat steps a cell must accumulate before it changes phase. Wide
/// enough that a cell sitting exactly on a threshold cannot flicker.
pub const LATENT_STEPS: u32 = 15;

/// Surface baseline, in K8 units (×8 for kelvin). 36 → 288 K.
pub const BASE_K8: i32 = 36;
/// Geothermal gradient: one K8 unit (8 K) per this many rows of depth.
/// Shallow on purpose — at 64 a 1000-row world would boil its own aquifer.
const GEO_ROWS: i32 = 128;

/// Fraction of the gap to baseline a block closes per coarse pass. Integer
/// division means the field reaches baseline *exactly* and then stops, which
/// is what lets a thermally uniform world go to sleep.
const BASELINE_RELAX: i32 = 64;
/// Explicit diffusion coefficient as 1/N. N = 4 is the 2-D stability limit
/// for a five-point stencil; staying at the limit keeps fronts moving without
/// oscillating.
const DIFF_DIV: i32 = 4;

/// Ambient change (in fixed-point units) that wakes the covering chunk.
const THERMAL_WAKE: i32 = 8;

/// Heat a single pinned source cell pushes into its block per tick, as a
/// fraction of the remaining gap. A full block of lava saturates the block.
const PIN_WEIGHT: i32 = BLOCK_CELLS;

/// Ambient units exchanged per latent-heat step. Melting ice really does
/// chill the room it is melting in.
const LATENT_EXCHANGE: i32 = AMB_ONE / 2;

/// The equilibrium temperature at a given depth, in fixed-point ambient units.
///
/// `surface_k8` is the world's climate — the temperature its air returns to
/// when nothing is heating or cooling it. Every block leaks toward this, which
/// is what bounds a permanent heat source and what makes a cold region stay
/// cold instead of drifting back to room temperature.
#[inline]
pub fn baseline_at(surface_k8: i32, y: i32) -> i32 {
    (surface_k8 << AMB_SHIFT) + (y * AMB_ONE) / GEO_ROWS
}

/// Set the world's climate and reset the field to it. This is a property of
/// the world, not a one-off write: `set_ambient_k` alone decays back to the
/// old climate within a few hundred ticks.
pub fn set_climate_k(w: &mut World, kelvin: i32) {
    w.climate_k8 = (kelvin / 8).clamp(0, 255);
    w.ambient = initial_field(w.heat_grid, w.climate_k8);
    w.wake_all();
}

/// Coarse-grid geometry for a world.
#[derive(Clone, Copy)]
pub struct Grid {
    pub w: i32,
    pub h: i32,
}

impl Grid {
    pub fn for_world(w: i32, h: i32) -> Grid {
        Grid {
            w: (w + BLOCK - 1) / BLOCK,
            h: (h + BLOCK - 1) / BLOCK,
        }
    }
    pub fn len(&self) -> usize {
        (self.w * self.h) as usize
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    #[inline(always)]
    pub fn index(&self, x: i32, y: i32) -> usize {
        ((y / BLOCK) * self.w + (x / BLOCK)) as usize
    }
}

/// Build the initial field: every block at its depth's baseline.
pub fn initial_field(g: Grid, surface_k8: i32) -> Vec<i32> {
    let mut v = Vec::with_capacity(g.len());
    for by in 0..g.h {
        let t = baseline_at(surface_k8, by * BLOCK + BLOCK / 2);
        for _ in 0..g.w {
            v.push(t);
        }
    }
    v
}

/// Per-cell work, fused into the movement sweep so temperature costs one
/// visit rather than a pass of its own.
///
/// Returns true if the cell changed phase, which consumes its turn.
pub fn cell_step(w: &mut World, x: i32, y: i32, m: MatId) -> bool {
    let info = material::info(m);
    let bi = w.heat_grid.index(x, y);

    // A pinned source holds its own temperature and drags its block up.
    if info.pinned != 0 {
        let i = w.idx(x, y);
        w.cells[i] = cell::with_temp(w.cells[i], info.pinned as u32);
        let target = (info.pinned as i32) << AMB_SHIFT;
        let gap = target - w.ambient[bi];
        if gap > 0 {
            w.ambient[bi] += gap / PIN_WEIGHT;
        }
        return false;
    }

    if info.conductivity > 0 {
        relax(w, x, y, bi, info.conductivity as i32);
    }
    phase_step(w, x, y, m)
}

/// Move a cell's temperature toward its block's, and take the same energy
/// back out of the block.
fn relax(w: &mut World, x: i32, y: i32, bi: usize, cond: i32) {
    let i = w.idx(x, y);
    let cell_t = cell::temp(w.cells[i]) as i32;
    let amb_t = w.ambient[bi] >> AMB_SHIFT;
    let diff = amb_t - cell_t;
    if diff == 0 {
        return;
    }

    // `cond/256` of the gap, with the fractional remainder resolved by a
    // keyed coin flip. Rounding instead would stall every gradient smaller
    // than 256/cond and bias the direction of every one that did move.
    let scaled = diff * cond;
    let mut d = scaled / 256;
    let rem = scaled % 256;
    if rem != 0
        && rng::keyed_chance(
            w.seed,
            x,
            y,
            w.tick,
            stream::HEAT_RELAX,
            rem.unsigned_abs(),
            256,
        )
    {
        d += rem.signum();
    }
    if d == 0 {
        return;
    }

    let nt = (cell_t + d).clamp(0, 255);
    let actual = nt - cell_t;
    if actual == 0 {
        return;
    }
    w.cells[i] = cell::with_temp(w.cells[i], nt as u32);
    // Energy the cell gained came from the block, scaled by the 64:1 capacity
    // ratio. Without this a hot object would warm the world for free.
    w.ambient[bi] -= (actual << AMB_SHIFT) / BLOCK_CELLS;
    w.note_thermal(x, y);
}

/// Melt, freeze, boil, condense — with a latent-heat counter in `aux` so a
/// cell sitting on a threshold cannot oscillate between phases.
fn phase_step(w: &mut World, x: i32, y: i32, m: MatId) -> bool {
    let info = material::info(m);
    let i = w.idx(x, y);
    let c: Cell = w.cells[i];
    let t = cell::temp(c) as u8;

    let (target, absorbs) = if info.hot_point != 0 && t >= info.hot_point {
        (Some(info.hot_to), true)
    } else if info.cold_point != 0 && t <= info.cold_point {
        (Some(info.cold_to), false)
    } else {
        (None, false)
    };

    let progress = cell::aux(c);
    match target {
        Some(to) => {
            if progress >= LATENT_STEPS {
                w.transform_at(x, y, to);
                true
            } else {
                w.cells[i] = cell::with_aux(c, progress + 1);
                w.note_thermal(x, y);
                // Pay for the phase change out of the surroundings: melting
                // absorbs, freezing releases.
                let bi = w.heat_grid.index(x, y);
                let e = LATENT_EXCHANGE / BLOCK_CELLS;
                w.ambient[bi] += if absorbs { -e } else { e };
                false
            }
        }
        None => {
            // Back inside the stable band: unwind the counter rather than
            // dropping it, so a cell hovering at the boundary needs sustained
            // heating to actually convert.
            if progress > 0 {
                w.cells[i] = cell::with_aux(c, progress - 1);
                w.note_thermal(x, y);
            }
            false
        }
    }
}

/// Coarse pass: diffuse, leak toward baseline, and wake chunks whose
/// temperature moved enough to matter.
///
/// Runs over the whole field, sleeping regions included — heat has to be able
/// to propagate *into* a sleeping area, or a wall of settled sand next to
/// lava would stay cold forever. At 1/64 the cells this costs almost nothing.
pub fn coarse_step(w: &mut World) {
    let g = w.heat_grid;
    let climate = w.climate_k8;
    let src = &w.ambient;
    let mut next = w.heat_scratch.take().unwrap_or_default();
    next.clear();
    next.reserve(g.len());

    for by in 0..g.h {
        for bx in 0..g.w {
            let i = (by * g.w + bx) as usize;
            let here = src[i];
            let base = baseline_at(climate, by * BLOCK + BLOCK / 2);

            // Outside the grid reads as baseline, which makes the world edge
            // a heat sink and keeps a lava-filled world from warming without
            // bound.
            let at = |dx: i32, dy: i32| -> i32 {
                let (nx, ny) = (bx + dx, by + dy);
                if nx < 0 || ny < 0 || nx >= g.w || ny >= g.h {
                    baseline_at(climate, ny.clamp(0, g.h - 1) * BLOCK + BLOCK / 2)
                } else {
                    src[(ny * g.w + nx) as usize]
                }
            };

            let lap = at(-1, 0) + at(1, 0) + at(0, -1) + at(0, 1) - 4 * here;
            let mut v = here + lap / (4 * DIFF_DIV);
            v += (base - v) / BASELINE_RELAX;
            next.push(v);
        }
    }

    // Wake on any change a *cell* could observe. Cells read `ambient >>
    // AMB_SHIFT`, so comparing at that resolution is exactly the right test:
    // if the visible value is unchanged, no sleeping cell would have behaved
    // differently, and sleeping stays unobservable. Integer division means a
    // settled field produces no change at all, so uniform worlds still sleep.
    for by in 0..g.h {
        for bx in 0..g.w {
            let i = (by * g.w + bx) as usize;
            if (next[i] >> AMB_SHIFT) != (w.ambient[i] >> AMB_SHIFT)
                || (next[i] - w.ambient[i]).abs() >= THERMAL_WAKE
            {
                w.wake_around(bx * BLOCK + BLOCK / 2, by * BLOCK + BLOCK / 2);
            }
        }
    }

    std::mem::swap(&mut w.ambient, &mut next);
    w.heat_scratch = Some(next);
}

/// Ambient temperature in kelvin at a cell, for tools and tests.
pub fn ambient_k(w: &World, x: i32, y: i32) -> i32 {
    (w.ambient[w.heat_grid.index(x, y)] >> AMB_SHIFT) * 8
}

/// Set a rectangular region of the ambient field, in kelvin.
pub fn set_ambient_k(w: &mut World, x0: i32, y0: i32, x1: i32, y1: i32, kelvin: i32) {
    let g = w.heat_grid;
    let v = ((kelvin / 8).clamp(0, 255)) << AMB_SHIFT;
    for by in (y0 / BLOCK).max(0)..=((y1 / BLOCK).min(g.h - 1)) {
        for bx in (x0 / BLOCK).max(0)..=((x1 / BLOCK).min(g.w - 1)) {
            w.ambient[(by * g.w + bx) as usize] = v;
        }
    }
    w.wake_all();
}
