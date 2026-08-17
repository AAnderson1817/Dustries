//! Per-class movement rules.
//!
//! All three rules share one shape: try to fall (or rise) as far as momentum
//! allows, then try the diagonals, then try to spread sideways. What differs
//! is which of those steps a class may take and how far.
//!
//! Two details do most of the work for how the result *looks*:
//!
//! * **The pinch rule.** A diagonal step also requires the orthogonal side
//!   cell to be free. Without it, grains stream through a corner gap between
//!   two solids and piles leak.
//! * **Persistent flow direction.** A liquid remembers which way it was
//!   going (cell bit 11). Re-rolling the direction every tick is what
//!   produces the classic shimmering flat sheet: each tick undoes the last,
//!   the surface never settles, and the chunk never sleeps.

use crate::cell::{self, VEL_MAX};
use crate::material::{self, MatId, MAX_MOVE, SLIP_DEN, VISC_DEN};
use crate::rng::{self, stream};
use crate::world::World;

/// Per-tick probability numerator (over 16) that a gas rises. Taken from the
/// reference engine's upflow constant, which is slower than gravity.
const P_RISE_NUM: u32 = 6;
/// Per-tick chance (1/N) that trapped gas advances its condensation counter.
/// 15 steps at 1/120 averages 1800 ticks — 30 s at 60 Hz.
const GAS_LIFE_DEN: u32 = 120;
const GAS_LIFE_MAX: u32 = 15;

#[inline]
fn set_vel(w: &mut World, x: i32, y: i32, v: u32) {
    let i = w.idx(x, y);
    w.cells[i] = cell::with_vel(w.cells[i], v);
}

#[inline]
fn set_flow(w: &mut World, x: i32, y: i32, d: i32) {
    let i = w.idx(x, y);
    w.cells[i] = cell::with_flow(w.cells[i], if d > 0 { 1 } else { 0 });
}

/// Fall as far as accumulated momentum allows, one cell at a time.
///
/// Stepping one cell at a time — rather than jumping to the endpoint — is
/// what stops fast matter tunnelling through a one-cell floor.
fn fall_chain(w: &mut World, x: i32, y: i32, vel: u32) -> Option<i32> {
    let steps = (1 + vel).min(MAX_MOVE);
    let mut cy = y;
    for _ in 0..steps {
        if w.try_move(x, cy, x, cy + 1, false) {
            cy += 1;
        } else {
            break;
        }
    }
    if cy != y {
        Some(cy)
    } else {
        None
    }
}

/// Walk sideways up to `budget` cells, taking any escape that appears.
///
/// `escape_dy` is the direction the fluid would rather go than sideways: down
/// for a liquid, up for a gas. It must match the class — a gas handed +1 here
/// crawls along a ceiling by *falling*, which is how gases came to sink.
///
/// Zero disables the escape probe entirely. Gases need that: their rise is
/// rate-limited by a probability gate, and an unconditional upward probe here
/// would silently override it — every gas would rise every tick.
///
/// Returns the final position, or `None` if it could not move at all.
fn flow_chain(
    w: &mut World,
    x: i32,
    y: i32,
    d: i32,
    budget: i32,
    m: MatId,
    escape_dy: i32,
) -> Option<(i32, i32)> {
    debug_assert!((-1..=1).contains(&escape_dy));
    let up = escape_dy < 0;
    let mut cx = x;
    for _ in 0..budget {
        // Preferring the escape keeps streams coherent: water pours into a gap
        // instead of sliding past it and levelling as a sheet, and steam takes
        // a chimney instead of sliding past its opening.
        if escape_dy != 0 && w.try_move(cx, y, cx, y + escape_dy, up) {
            return Some((cx, y + escape_dy));
        }
        if !w.passable_for(cx + d, y, m) || !w.try_move(cx, y, cx + d, y, false) {
            break;
        }
        cx += d;
    }
    if cx != x {
        Some((cx, y))
    } else {
        None
    }
}

pub fn step_powder(w: &mut World, x: i32, y: i32, m: MatId) {
    let v = cell::vel(w.get(x, y));

    if let Some(ny) = fall_chain(w, x, y, v) {
        set_vel(w, x, ny, (v + 1).min(VEL_MAX));
        return;
    }
    set_vel(w, x, y, 0);

    // Angle of repose, part one — the threshold. Count how much of the
    // neighbourhood is holding this grain up; if it is well enough supported
    // it does not slip at all. This is what actually fixes the slope a pile
    // settles at, because it is a property of the local geometry rather than
    // of elapsed time.
    let info = material::info(m);
    if info.cohesion > 0 {
        let mut support = 0;
        for (dx, dy) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            if !w.passable_for(x + dx, y + dy, m) {
                support += 1;
            }
        }
        if support >= info.cohesion {
            return;
        }
    }

    // Part two — the rate. Given that it *may* slip, how eagerly it does so.
    // This smooths the collapse; it does not change where it comes to rest.
    let slip = info.slip;
    if slip == 0 {
        return;
    }
    if !rng::keyed_chance(w.seed, x, y, w.tick, stream::REPOSE_SLIP, slip, SLIP_DEN) {
        return;
    }

    let d = if rng::keyed_bool(w.seed, x, y, w.tick, stream::POWDER_TIEBREAK) {
        1
    } else {
        -1
    };
    for dir in [d, -d] {
        if w.passable_for(x + dir, y, m) && w.try_move(x, y, x + dir, y + 1, false) {
            return;
        }
    }
}

pub fn step_liquid(w: &mut World, x: i32, y: i32, m: MatId) {
    let v = cell::vel(w.get(x, y));

    if let Some(ny) = fall_chain(w, x, y, v) {
        set_vel(w, x, ny, (v + 1).min(VEL_MAX));
        return;
    }
    set_vel(w, x, y, 0);

    let d0 = if rng::keyed_bool(w.seed, x, y, w.tick, stream::POWDER_TIEBREAK) {
        1
    } else {
        -1
    };
    for dir in [d0, -d0] {
        if w.passable_for(x + dir, y, m) && w.try_move(x, y, x + dir, y + 1, false) {
            return;
        }
    }

    // Viscosity: a chance to simply not spread this tick. Lava creeps, water
    // does not.
    let visc = material::info(m).viscosity;
    if visc > 0 && rng::keyed_chance(w.seed, x, y, w.tick, stream::LIQUID_FLIP, visc, VISC_DEN) {
        return;
    }

    let budget = material::info(m).dispersion as i32;
    if budget == 0 {
        return;
    }

    let d = if cell::flow(w.get(x, y)) == 1 { 1 } else { -1 };
    if let Some((nx, ny)) = flow_chain(w, x, y, d, budget, m, 1) {
        set_flow(w, nx, ny, d);
        return;
    }
    // Blocked that way: reverse, and record the reversal so the cell keeps a
    // direction rather than re-rolling one next tick.
    if let Some((nx, ny)) = flow_chain(w, x, y, -d, budget, m, 1) {
        set_flow(w, nx, ny, -d);
    }
    // Blocked both ways: leave the direction alone. Rewriting it here would
    // make a settled, fully enclosed pond mutate its own cells every tick —
    // invisible on screen, but it would mean visiting a cell changes it, and
    // that breaks the guarantee that sleeping a region is unobservable.
}

pub fn step_gas(w: &mut World, x: i32, y: i32, m: MatId) {
    // The gate is what makes gas rise slower than matter falls. It has to
    // cover the ceiling-crawl escape probe too, not just the direct step —
    // otherwise a blocked gas simply rises through the crawl instead and the
    // gate does nothing at all.
    let rising = rng::keyed_chance(w.seed, x, y, w.tick, stream::GAS_RISE, P_RISE_NUM, 16);
    if rising {
        if w.try_move(x, y, x, y - 1, true) {
            return;
        }
        let d0 = if rng::keyed_bool(w.seed, x, y, w.tick, stream::GAS_JITTER) {
            1
        } else {
            -1
        };
        for dir in [d0, -d0] {
            if w.try_move(x, y, x + dir, y - 1, true) {
                return;
            }
        }
    }

    // Pinned under a ceiling: crawl along it, and start the condensation
    // clock. Gas that can never rise must eventually leave, or sealed
    // pockets accumulate forever and their chunks never sleep.
    let budget = material::info(m).dispersion as i32;
    if budget > 0 {
        let escape = if rising { -1 } else { 0 };
        let d = if cell::flow(w.get(x, y)) == 1 { 1 } else { -1 };
        if let Some((nx, ny)) = flow_chain(w, x, y, d, budget, m, escape) {
            set_flow(w, nx, ny, d);
            return;
        }
        if let Some((nx, ny)) = flow_chain(w, x, y, -d, budget, m, escape) {
            set_flow(w, nx, ny, -d);
            return;
        }
    }

    if m == material::STEAM
        && rng::keyed_chance(w.seed, x, y, w.tick, stream::GAS_JITTER, 1, GAS_LIFE_DEN)
    {
        let i = w.idx(x, y);
        let l = cell::life(w.cells[i]);
        if l >= GAS_LIFE_MAX {
            w.transform_at(x, y, material::WATER);
        } else {
            w.cells[i] = cell::with_life(w.cells[i], l + 1);
        }
    }
}
