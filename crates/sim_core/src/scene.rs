//! Scenario fixtures.
//!
//! Shared by the tests, the benchmark suite, and the viewer so that all three
//! exercise byte-identical worlds. Every scenario seals its conservation
//! baseline before returning, so setup writes are never mistaken for leaks.

use crate::heat;
use crate::material::{self, MatId};
use crate::world::World;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scene {
    /// A reservoir of sand on a removable shelf above a bin.
    SandColumn,
    /// Sand, gold and water in a tank: the density-separation demo.
    Strata,
    /// A column of water released into rough terrain.
    DamBreak,
    /// Terrain only, already at rest: the sleeping benchmark.
    Static,
    /// A lava pool under a water drip: reactions and steam.
    Steamworks,
    /// Ice on a shelf above a lava trough, in a cold room: the whole phase
    /// chain, ice -> water -> steam -> condensate, driven only by temperature.
    Icebox,
}

impl Scene {
    pub fn parse(s: &str) -> Option<Scene> {
        Some(match s {
            "sand_column" => Scene::SandColumn,
            "strata" => Scene::Strata,
            "dam_break" => Scene::DamBreak,
            "static" => Scene::Static,
            "steamworks" => Scene::Steamworks,
            "icebox" => Scene::Icebox,
            _ => return None,
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Scene::SandColumn => "sand_column",
            Scene::Strata => "strata",
            Scene::DamBreak => "dam_break",
            Scene::Static => "static",
            Scene::Steamworks => "steamworks",
            Scene::Icebox => "icebox",
        }
    }

    pub const ALL: &'static [Scene] = &[
        Scene::SandColumn,
        Scene::Strata,
        Scene::DamBreak,
        Scene::Static,
        Scene::Steamworks,
        Scene::Icebox,
    ];
}

/// Solid rim so nothing can leave the world through a corner case.
fn frame(w: &mut World) {
    let (ww, hh) = (w.w, w.h);
    w.fill_rect(0, 0, ww, 1, material::BEDROCK);
    w.fill_rect(0, hh - 1, ww, 1, material::BEDROCK);
    w.fill_rect(0, 0, 1, hh, material::BEDROCK);
    w.fill_rect(ww - 1, 0, 1, hh, material::BEDROCK);
}

pub fn build(scene: Scene, w: i32, h: i32, seed: u32) -> World {
    let mut world = World::new(w, h, seed);
    match scene {
        Scene::SandColumn => sand_column(&mut world),
        Scene::Strata => strata(&mut world),
        Scene::DamBreak => dam_break(&mut world),
        Scene::Static => static_world(&mut world),
        Scene::Steamworks => steamworks(&mut world),
        Scene::Icebox => icebox(&mut world),
    }
    world.seal_baseline();
    world.wake_all();
    world
}

/// A reservoir of sand released into a bin. Coordinates are proportional to
/// the world so the same scenario can be run at several sizes for benchmarks.
fn sand_column(w: &mut World) {
    frame(w);
    let floor_y = w.h - 16;
    let bin_x0 = w.w / 4;
    let bin_w = w.w / 2;

    w.fill_rect(bin_x0, floor_y, bin_w, 1, material::STONE);
    w.fill_rect(bin_x0, floor_y - 40, 1, 40, material::STONE);
    w.fill_rect(bin_x0 + bin_w - 1, floor_y - 40, 1, 40, material::STONE);

    // Reservoir sits directly above the bin, so the pile lands centred.
    let res_w = bin_w / 2;
    let res_h = w.h / 4;
    let res_x = bin_x0 + (bin_w - res_w) / 2;
    let res_y = floor_y - 40 - res_h - 2;
    w.fill_rect(res_x, res_y, res_w, res_h, material::SAND);
}

fn strata(w: &mut World) {
    frame(w);
    let floor_y = w.h - 8;
    w.fill_rect(1, floor_y, w.w - 2, 1, material::STONE);

    let tank_x = w.w / 6;
    let tank_w = w.w - 2 * tank_x;
    let tank_top = w.h / 3;
    w.fill_rect(tank_x, tank_top, 1, floor_y - tank_top, material::STONE);
    w.fill_rect(
        tank_x + tank_w,
        tank_top,
        1,
        floor_y - tank_top,
        material::STONE,
    );

    // Water first, then a mixed powder charge dropped in above it: gold must
    // end up beneath gravel, and oil must surface.
    //
    // Gravel rather than sand on purpose — sand would react with the water
    // and turn to wet sand, which is interesting but would confound a test
    // that is specifically about density sorting. The sand/water reaction is
    // demonstrated by `Steamworks`.
    w.fill_rect(tank_x + 1, floor_y - 40, tank_w - 1, 40, material::WATER);
    let cx = tank_x + tank_w / 2;
    for i in 0..14 {
        let y = tank_top + 2 + i;
        w.fill_rect(cx - 12, y, 10, 1, material::GRAVEL);
        w.fill_rect(cx - 2, y, 5, 1, material::GOLD_DUST);
        w.fill_rect(cx + 3, y, 10, 1, material::GRAVEL);
    }
    w.fill_rect(cx - 6, tank_top + 18, 12, 6, material::OIL);
}

fn dam_break(w: &mut World) {
    frame(w);
    let floor_y = w.h - 6;
    w.fill_rect(1, floor_y, w.w - 2, 1, material::STONE);
    // Uneven bed so the flow has something to find.
    for i in 0..6 {
        let bx = 1 + i * (w.w - 2) / 6;
        let bh = 6 + (i % 3) * 7;
        w.fill_rect(bx, floor_y - bh, 5, bh, material::STONE);
    }
    let col_w = w.w / 6;
    w.fill_rect(2, floor_y - w.h / 2, col_w, w.h / 2, material::WATER);
}

fn static_world(w: &mut World) {
    frame(w);
    let floor_y = w.h - 4;
    w.fill_rect(1, floor_y, w.w - 2, 3, material::STONE);
    for i in 0..8 {
        let bx = 4 + i * (w.w - 8) / 8;
        w.fill_rect(bx, floor_y - 12, 6, 12, material::STONE);
    }
}

fn steamworks(w: &mut World) {
    frame(w);
    let floor_y = w.h - 10;
    w.fill_rect(1, floor_y, w.w - 2, 1, material::STONE);
    let pool_w = w.w / 3;
    w.fill_rect(w.w / 2 - pool_w / 2, floor_y - 6, pool_w, 6, material::LAVA);
    // A sand bank beside the pool, and water above: both reactions fire.
    w.fill_rect(4, floor_y - 24, w.w / 6, 24, material::SAND);
    w.fill_rect(w.w / 2 - 4, 6, 8, 20, material::WATER);
}

/// Ice above heat, in a cold room.
///
/// Order matters here: the ambient field is chilled *before* the ice is
/// placed, because new matter is stamped with the temperature of the air it
/// arrives in. Place the ice first and it spawns at room temperature and
/// immediately melts.
fn icebox(w: &mut World) {
    frame(w);
    let floor_y = w.h - 8;
    w.fill_rect(1, floor_y, w.w - 2, 1, material::STONE);

    let trough_x = w.w / 6;
    let trough_w = w.w * 2 / 3;
    w.fill_rect(trough_x, floor_y - 3, trough_w, 3, material::LAVA);

    let shelf_y = floor_y - 44;
    w.fill_rect(trough_x, shelf_y, trough_w, 1, material::STONE);

    // Chill everything above the trough, then fill the shelf with ice.
    heat::set_ambient_k(w, 0, 0, w.w - 1, shelf_y, 248);
    w.fill_rect(trough_x + 2, shelf_y - 24, trough_w - 4, 24, material::ICE);
}

/// Remove a scenario's shelf, if it has one. Returns the number of cells
/// cleared so callers can assert the command delta.
pub fn release(scene: Scene, w: &mut World) -> i64 {
    match scene {
        Scene::SandColumn => {
            let floor_y = w.h - 16;
            let bin_x0 = w.w / 4;
            let bin_w = w.w / 2;
            let mut n = 0;
            for x in bin_x0 + 1..bin_x0 + bin_w - 1 {
                if w.mat_at(x, floor_y - 40) != material::AIR {
                    n += 1;
                }
                w.set_cell(x, floor_y - 40, material::AIR);
            }
            n
        }
        _ => 0,
    }
}

/// Fill a scenario's world with a material charge, used by benchmarks that
/// need a guaranteed fraction of the world in motion.
pub fn sprinkle(w: &mut World, m: MatId, count: i32, seed: u32) {
    for i in 0..count {
        let r = crate::rng::keyed(seed, i, 0, 0, 99);
        let x = 1 + (r % (w.w as u32 - 2)) as i32;
        let y = 1 + ((r >> 16) % (w.h as u32 / 2)) as i32;
        w.set_cell(x, y, m);
    }
}
