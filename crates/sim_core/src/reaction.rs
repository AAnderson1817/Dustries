//! Contact reactions.
//!
//! Two rules, both taken from verified behaviour of the reference game, and
//! both chosen because they exercise a distinct accounting path:
//!
//! * `SAND + WATER -> 2 WET_SAND` duplicates matter on purpose. The water is
//!   not consumed into one cell — *both* input cells become wet sand. That is
//!   a declared, ledgered creation, and having it here from the start is what
//!   proves the audit can tell intentional creation from a leak.
//! * `WATER + LAVA -> STEAM` is catalytic: the lava is unchanged. It proves
//!   a rule can consume one side only.
//!
//! This is deliberately a hand-written pair rather than a data-driven table.
//! The table arrives with temperature, when there is enough chemistry to
//! justify a compiler; adding one now would be a framework with two entries.

use crate::cell;
use crate::material::{self, MatId};
use crate::world::World;

/// Fixed scan order. Determinism requires the neighbour order be a property
/// of the code, never of an iteration whose order could change.
const NEIGHBOURS: [(i32, i32); 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];

/// Returns true if a reaction fired, which consumes the cell's turn.
pub fn try_react(w: &mut World, x: i32, y: i32, m: MatId) -> bool {
    match m {
        material::SAND => react_pair(w, x, y, material::WATER, Outcome::BothWet),
        material::WATER => {
            if react_pair(w, x, y, material::SAND, Outcome::BothWet) {
                return true;
            }
            react_pair(w, x, y, material::LAVA, Outcome::SelfSteam)
        }
        _ => false,
    }
}

enum Outcome {
    /// Both cells become wet sand (the declared duplication).
    BothWet,
    /// This cell becomes steam; the partner is untouched.
    SelfSteam,
}

fn react_pair(w: &mut World, x: i32, y: i32, partner: MatId, out: Outcome) -> bool {
    for (dx, dy) in NEIGHBOURS {
        let (nx, ny) = (x + dx, y + dy);
        if !w.in_bounds(nx, ny) || w.mat_at(nx, ny) != partner {
            continue;
        }
        match out {
            Outcome::BothWet => {
                w.transform_at(x, y, material::WET_SAND);
                w.transform_at(nx, ny, material::WET_SAND);
                stamp(w, nx, ny);
            }
            Outcome::SelfSteam => {
                w.transform_at(x, y, material::STEAM);
            }
        }
        stamp(w, x, y);
        w.stats.reactions += 1;
        return true;
    }
    false
}

/// Mark a cell as having acted this tick, so a reaction product does not also
/// get a movement turn and a partner cell cannot fire the same rule again
/// from its own side.
fn stamp(w: &mut World, x: i32, y: i32) {
    let p = (w.tick & 1) as u32;
    let i = w.idx(x, y);
    w.cells[i] = cell::with_parity(w.cells[i], p);
}
