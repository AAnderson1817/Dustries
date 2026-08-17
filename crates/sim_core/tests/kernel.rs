//! Behavioural and invariant tests for the kernel.
//!
//! These are the regression net that makes the sim safe to iterate on: every
//! one of them fails loudly for a whole class of bug rather than for one
//! specific line.

use sim_core::cell;
use sim_core::material::{self, MatId};
use sim_core::scene::{self, Scene};
use sim_core::snapshot;
use sim_core::{world_hash, World, CHUNK};

const SEED: u32 = 0xC0FF_EE01;

fn boxed_world(w: i32, h: i32) -> World {
    let mut world = World::new(w, h, SEED);
    world.fill_rect(0, 0, w, 1, material::BEDROCK);
    world.fill_rect(0, h - 1, w, 1, material::BEDROCK);
    world.fill_rect(0, 0, 1, h, material::BEDROCK);
    world.fill_rect(w - 1, 0, 1, h, material::BEDROCK);
    world
}

fn mean_y(w: &World, m: MatId) -> f64 {
    let mut sum = 0f64;
    let mut n = 0f64;
    for y in 0..w.h {
        for x in 0..w.w {
            if w.mat_at(x, y) == m {
                sum += y as f64;
                n += 1.0;
            }
        }
    }
    assert!(n > 0.0, "no cells of {} present", material::info(m).name);
    sum / n
}

fn max_height(w: &World, m: MatId) -> i32 {
    for y in 0..w.h {
        for x in 0..w.w {
            if w.mat_at(x, y) == m {
                return w.h - y;
            }
        }
    }
    0
}

// ---- conservation ----

#[test]
fn sand_is_neither_created_nor_destroyed() {
    let mut w = scene::build(Scene::SandColumn, 256, 256, SEED);
    let before = w.count_of(material::SAND);
    assert!(before > 1000, "fixture should hold a real pile of sand");
    scene::release(Scene::SandColumn, &mut w);

    for t in 0..1500 {
        w.step();
        if t % 100 == 0 {
            assert!(
                w.conservation_errors().is_empty(),
                "ledger broke at tick {t}: {:?}",
                w.conservation_errors()
            );
        }
    }
    assert_eq!(w.count_of(material::SAND), before);
    assert!(w.counter_drift().is_empty(), "incremental counters drifted");
}

#[test]
fn every_scene_closes_its_ledger() {
    for &sc in Scene::ALL {
        let mut w = scene::build(sc, 192, 192, SEED);
        scene::release(sc, &mut w);
        w.run(800);
        assert!(
            w.conservation_errors().is_empty(),
            "{}: {:?}",
            sc.name(),
            w.conservation_errors()
        );
        assert!(w.counter_drift().is_empty(), "{}: counter drift", sc.name());
    }
}

#[test]
fn matter_cannot_escape_a_sealed_box() {
    let mut w = boxed_world(96, 96);
    w.fill_rect(40, 40, 16, 16, material::SAND);
    w.fill_rect(20, 20, 10, 10, material::WATER);
    w.seal_baseline();
    w.wake_all();
    let occupied = |w: &World| -> i64 { (w.w * w.h) as i64 - w.count_of(material::AIR) };
    let before = occupied(&w);

    w.run(2000);

    // Reactions may change *what* the matter is, but a sealed box cannot
    // change how many cells are occupied, and every conversion must appear
    // in the ledger.
    assert_eq!(occupied(&w), before, "occupied cell count changed");
    assert!(
        w.conservation_errors().is_empty(),
        "{:?}",
        w.conservation_errors()
    );

    // The wall itself must be intact — no cell escaped through a corner.
    for i in 0..96 {
        assert_eq!(w.mat_at(i, 0), material::BEDROCK);
        assert_eq!(w.mat_at(i, 95), material::BEDROCK);
        assert_eq!(w.mat_at(0, i), material::BEDROCK);
        assert_eq!(w.mat_at(95, i), material::BEDROCK);
    }
}

// ---- movement behaviour ----

#[test]
fn a_pile_settles_and_then_sleeps() {
    let mut w = scene::build(Scene::SandColumn, 192, 192, SEED);
    scene::release(Scene::SandColumn, &mut w);
    let mut slept_at = None;
    for _ in 0..4000 {
        w.step();
        if w.is_asleep() {
            slept_at = Some(w.tick);
            break;
        }
    }
    assert!(
        slept_at.is_some(),
        "world never reached rest; {} chunks still awake",
        w.awake_chunks()
    );
}

#[test]
fn cohesive_powder_piles_steeper_than_loose_powder() {
    let mut heights = Vec::new();
    for m in [material::SAND, material::WET_SAND] {
        let mut w = boxed_world(128, 128);
        // Pour a narrow column onto a flat floor and see how it spreads.
        w.fill_rect(60, 20, 8, 60, m);
        w.seal_baseline();
        w.wake_all();
        w.run(3000);
        heights.push(max_height(&w, m));
    }
    assert!(
        heights[1] > heights[0],
        "wet sand ({}) should stand taller than sand ({})",
        heights[1],
        heights[0]
    );
}

#[test]
fn dense_powder_sinks_below_light_powder_in_water() {
    let mut w = scene::build(Scene::Strata, 256, 256, SEED);
    w.run(4000);
    let gold = mean_y(&w, material::GOLD_DUST);
    let gravel = mean_y(&w, material::GRAVEL);
    // y grows downward: gold must end up deeper. This is the mechanic the
    // whole density model exists to support.
    assert!(
        gold > gravel,
        "gold mean depth {gold:.1} should exceed gravel {gravel:.1}"
    );
}

#[test]
fn oil_floats_on_water() {
    let mut w = boxed_world(96, 128);
    w.fill_rect(1, 60, 94, 60, material::WATER);
    w.fill_rect(40, 100, 16, 10, material::OIL);
    w.seal_baseline();
    w.wake_all();
    w.run(6000);
    let oil = mean_y(&w, material::OIL);
    let water = mean_y(&w, material::WATER);
    assert!(
        oil < water,
        "oil mean depth {oil:.1} should be above water {water:.1}"
    );
}

#[test]
fn liquid_finds_its_level() {
    let mut w = boxed_world(128, 96);
    w.fill_rect(2, 20, 40, 70, material::WATER);
    w.seal_baseline();
    w.wake_all();
    w.run(4000);

    let surface = |x0: i32, x1: i32| -> i32 {
        for y in 0..w.h {
            for x in x0..x1 {
                if w.mat_at(x, y) == material::WATER {
                    return y;
                }
            }
        }
        w.h
    };
    let left = surface(2, 30);
    let right = surface(90, 126);
    assert!(
        (left - right).abs() <= 3,
        "water did not level: left surface {left}, right {right}"
    );
}

#[test]
fn fast_matter_does_not_tunnel_through_a_one_cell_floor() {
    let mut w = boxed_world(64, 200);
    // A single-cell shelf with open space above and below it.
    w.fill_rect(1, 150, 62, 1, material::STONE);
    w.fill_rect(20, 2, 20, 20, material::SAND);
    w.seal_baseline();
    w.wake_all();
    w.run(1200);

    for y in 151..199 {
        for x in 1..63 {
            assert_eq!(
                w.mat_at(x, y),
                material::AIR,
                "sand tunnelled to ({x},{y}) through a one-cell floor"
            );
        }
    }
}

#[test]
fn grains_do_not_squeeze_through_a_diagonal_pinch() {
    let mut w = boxed_world(64, 64);
    // Two solids touching only at their corners; the gap is diagonal-only.
    w.fill_rect(1, 40, 31, 1, material::STONE);
    w.fill_rect(32, 41, 31, 1, material::STONE);
    w.fill_rect(20, 5, 10, 10, material::SAND);
    w.seal_baseline();
    w.wake_all();
    w.run(1500);

    let below: i64 = (42..63)
        .map(|y| {
            (1..63)
                .filter(|&x| w.mat_at(x, y) == material::SAND)
                .count() as i64
        })
        .sum();
    assert_eq!(below, 0, "{below} grains leaked through the corner gap");
}

#[test]
fn matter_crosses_chunk_boundaries_intact() {
    // A column that must fall through three chunk rows.
    let h = CHUNK * 4;
    let mut w = boxed_world(CHUNK * 2, h);
    let n = 200;
    w.fill_rect(CHUNK - 5, 2, 10, 20, material::SAND);
    w.seal_baseline();
    w.wake_all();
    w.run(2000);

    assert_eq!(w.count_of(material::SAND), n, "sand lost crossing chunks");
    assert!(w.conservation_errors().is_empty());
    // It should have actually travelled, not stuck at the seam.
    assert!(
        mean_y(&w, material::SAND) > (h - 40) as f64,
        "sand hung up crossing a chunk boundary"
    );
}

#[test]
fn no_systematic_left_or_right_drift() {
    // Averaged over seeds, a symmetric pour must stay centred. A biased
    // tie-break or a sweep-direction leak shows up here as a consistent lean.
    let mut total_offset = 0f64;
    let trials = 12;
    for s in 0..trials {
        let mut w = boxed_world(128, 96);
        w.fill_rect(62, 10, 4, 40, material::SAND);
        w.seal_baseline();
        w.wake_all();
        w.seed = 1000 + s;
        w.run(2500);

        let mut sum = 0f64;
        let mut n = 0f64;
        for y in 0..w.h {
            for x in 0..w.w {
                if w.mat_at(x, y) == material::SAND {
                    sum += x as f64;
                    n += 1.0;
                }
            }
        }
        total_offset += sum / n - 63.5;
    }
    let mean = total_offset / trials as f64;
    assert!(
        mean.abs() < 1.5,
        "pile centroid leans {mean:.2} cells from centre on average"
    );
}

// ---- sleeping ----

#[test]
fn sleeping_never_changes_the_result() {
    // The chunk-sleeping optimisation is the one thing that decides *which*
    // cells get visited, so it is the seam risk in this architecture. Its
    // output must be identical to a run that never sleeps at all.
    let mut lazy = scene::build(Scene::SandColumn, 192, 192, SEED);
    let mut eager = scene::build(Scene::SandColumn, 192, 192, SEED);
    scene::release(Scene::SandColumn, &mut lazy);
    scene::release(Scene::SandColumn, &mut eager);

    // The parity bit is intra-tick scratch: a cell in a sleeping chunk keeps
    // whatever it had, while its eagerly-visited twin is restamped every
    // tick. Everything else — material, velocity, flow direction, payload —
    // must match exactly.
    let same = |a: &World, b: &World| -> Option<usize> {
        const MASK: u32 = !(1 << sim_core::cell::SH_PARITY);
        a.cells
            .iter()
            .zip(b.cells.iter())
            .position(|(x, y)| x & MASK != y & MASK)
    };

    for t in 0..1200 {
        lazy.step();
        eager.wake_all();
        eager.step();
        if let Some(i) = same(&lazy, &eager) {
            panic!(
                "sleeping changed the simulation at tick {t}, cell ({}, {})",
                i as i32 % lazy.w,
                i as i32 / lazy.w
            );
        }
    }
}

#[test]
fn a_static_world_goes_to_sleep_and_wakes_on_disturbance() {
    let mut w = scene::build(Scene::Static, 128, 128, SEED);
    w.run(60);
    assert!(w.is_asleep(), "static terrain should reach rest");

    // Drop a grain in and the neighbourhood must wake, but not the world.
    w.set_cell(64, 10, material::SAND);
    assert!(!w.is_asleep(), "placing matter must wake its chunk");
    assert!(
        w.awake_chunks() <= 4,
        "one placement woke {} chunks",
        w.awake_chunks()
    );
}

#[test]
fn removing_support_wakes_the_pile_above() {
    let mut w = boxed_world(128, 128);
    w.fill_rect(1, 100, 126, 1, material::STONE);
    w.fill_rect(50, 60, 20, 40, material::SAND);
    w.seal_baseline();
    w.wake_all();
    w.run(400);
    assert!(w.is_asleep(), "pile should have settled");

    let before = mean_y(&w, material::SAND);
    // Knock out the floor beneath the pile.
    w.fill_rect(50, 100, 20, 1, material::AIR);
    assert!(!w.is_asleep(), "removing support must wake the region");
    w.run(600);
    let after = mean_y(&w, material::SAND);
    assert!(
        after > before + 5.0,
        "undermined pile did not fall ({before:.1} -> {after:.1})"
    );
}

// ---- determinism ----

#[test]
fn identical_seeds_produce_identical_worlds() {
    for &sc in Scene::ALL {
        let mut a = scene::build(sc, 160, 160, SEED);
        let mut b = scene::build(sc, 160, 160, SEED);
        scene::release(sc, &mut a);
        scene::release(sc, &mut b);
        a.run(700);
        b.run(700);
        assert_eq!(
            world_hash(&a),
            world_hash(&b),
            "{} is not reproducible",
            sc.name()
        );
    }
}

#[test]
fn different_seeds_diverge_but_conserve() {
    let mut a = scene::build(Scene::SandColumn, 160, 160, 1);
    let mut b = scene::build(Scene::SandColumn, 160, 160, 2);
    let n = a.count_of(material::SAND);
    scene::release(Scene::SandColumn, &mut a);
    scene::release(Scene::SandColumn, &mut b);
    a.run(900);
    b.run(900);
    assert_ne!(world_hash(&a), world_hash(&b), "seed had no effect");
    assert_eq!(a.count_of(material::SAND), n);
    assert_eq!(b.count_of(material::SAND), n);
}

#[test]
fn stepping_one_at_a_time_matches_running_in_bulk() {
    let mut a = scene::build(Scene::DamBreak, 128, 128, SEED);
    let mut b = scene::build(Scene::DamBreak, 128, 128, SEED);
    a.run(500);
    for _ in 0..500 {
        b.step();
    }
    assert_eq!(world_hash(&a), world_hash(&b));
}

// ---- persistence ----

#[test]
fn snapshot_round_trip_preserves_state_exactly() {
    let mut w = scene::build(Scene::DamBreak, 160, 160, SEED);
    w.run(300); // mid-flow: velocities and flow directions are in play
    let h = world_hash(&w);

    let blob = snapshot::save(&w);
    let loaded = snapshot::load(&blob).expect("snapshot should load");
    assert_eq!(world_hash(&loaded), h, "round trip changed the state");
    assert_eq!(loaded.cells, w.cells);
    assert_eq!(loaded.tick, w.tick);
}

#[test]
fn a_resumed_world_matches_one_that_never_stopped() {
    let mut control = scene::build(Scene::DamBreak, 160, 160, SEED);
    control.run(300);
    let blob = snapshot::save(&control);
    let mut resumed = snapshot::load(&blob).unwrap();

    control.run(500);
    resumed.run(500);
    assert_eq!(
        world_hash(&resumed),
        world_hash(&control),
        "resumed run diverged from the control"
    );
}

#[test]
fn malformed_snapshots_are_rejected_without_panicking() {
    let w = scene::build(Scene::Static, 64, 64, SEED);
    let good = snapshot::save(&w);

    assert!(matches!(
        snapshot::load(b"not a snapshot at all"),
        Err(snapshot::SnapshotError::BadMagic)
    ));
    assert!(snapshot::load(&[]).is_err());

    // Truncation at every length must be an error, never a panic.
    for cut in (0..good.len()).step_by(7) {
        assert!(
            snapshot::load(&good[..cut]).is_err(),
            "accepted a truncated file at {cut}"
        );
    }

    // A flipped byte in the cell data must fail the checksum.
    let mut bad = good.clone();
    let mid = bad.len() / 2;
    bad[mid] ^= 0xFF;
    assert!(snapshot::load(&bad).is_err(), "accepted corrupted payload");

    // A future version must be refused rather than misread.
    let mut future = good.clone();
    future[8] = 99;
    assert!(matches!(
        snapshot::load(&future),
        Err(snapshot::SnapshotError::UnsupportedVersion(_))
    ));
}

// ---- reactions ----

#[test]
fn sand_and_water_make_wet_sand_and_the_duplication_is_declared() {
    let mut w = boxed_world(64, 64);
    w.fill_rect(20, 40, 24, 10, material::SAND);
    w.fill_rect(20, 20, 24, 8, material::WATER);
    w.seal_baseline();
    w.wake_all();
    w.run(1200);

    let wet = w.count_of(material::WET_SAND);
    assert!(wet > 0, "no wet sand formed");
    // The rule turns both input cells into wet sand, so more wet sand exists
    // than water was consumed. That is intended, and must appear in the
    // ledger rather than as an unexplained gain.
    assert!(
        w.conservation_errors().is_empty(),
        "wet sand escaped the ledger"
    );
    assert!(w.ledger.created_of(material::WET_SAND) >= wet);
}

#[test]
fn water_on_lava_becomes_steam_and_the_lava_survives() {
    let mut w = boxed_world(64, 64);
    w.fill_rect(20, 50, 24, 6, material::LAVA);
    let lava = w.count_of(material::LAVA);
    w.fill_rect(28, 20, 8, 6, material::WATER);
    w.seal_baseline();
    w.wake_all();
    w.run(600);

    assert_eq!(
        w.count_of(material::LAVA),
        lava,
        "lava should be a catalyst, not a reagent"
    );
    assert!(
        w.count_of(material::STEAM) > 0 || w.ledger.created_of(material::STEAM) > 0,
        "no steam was produced"
    );
    assert!(w.conservation_errors().is_empty());
}

#[test]
fn trapped_steam_eventually_condenses() {
    // Sealed chamber: steam cannot rise out, so its condensation clock must
    // run down. Without this, sealed gas pockets keep chunks awake forever.
    let mut w = boxed_world(48, 48);
    w.fill_rect(10, 10, 20, 20, material::STEAM);
    w.seal_baseline();
    w.wake_all();
    let steam0 = w.count_of(material::STEAM);
    w.run(12000);
    assert!(
        w.count_of(material::STEAM) < steam0,
        "trapped steam never condensed"
    );
    assert!(w.conservation_errors().is_empty());
}

// ---- encoding ----

#[test]
fn parity_prevents_a_cell_moving_twice_in_one_tick() {
    let mut w = boxed_world(32, 64);
    w.set_cell(16, 2, material::SAND);
    w.seal_baseline();
    w.wake_all();

    // First tick from rest: velocity is zero, so exactly one cell of travel.
    w.step();
    assert_eq!(
        w.mat_at(16, 3),
        material::SAND,
        "grain should fall one cell"
    );
    assert_eq!(w.mat_at(16, 2), material::AIR);
    assert_eq!(cell::parity(w.get(16, 3)), (w.tick & 1) as u32);
}

#[test]
fn velocity_accumulates_then_clamps() {
    let mut w = boxed_world(32, 200);
    w.set_cell(16, 2, material::SAND);
    w.seal_baseline();
    w.wake_all();
    let mut last = 2;
    let mut max_step = 0;
    for _ in 0..12 {
        w.step();
        let mut now = last;
        for y in 0..w.h {
            if w.mat_at(16, y) == material::SAND {
                now = y;
                break;
            }
        }
        max_step = max_step.max(now - last);
        last = now;
    }
    assert!(max_step > 1, "grain never accelerated");
    assert!(
        max_step <= material::MAX_MOVE as i32,
        "grain moved {max_step} cells in one tick, exceeding MAX_MOVE"
    );
}

// ---- regressions ----

#[test]
fn gases_rise_they_do_not_sink() {
    // `flow_chain` is shared between liquids and gases. Its opportunistic
    // vertical step used to be hardcoded downward — correct for a liquid
    // pouring into a gap, exactly wrong for a gas crawling under a ceiling,
    // which made every gas in the engine sink. Steam fell 29 cells in 400
    // ticks and no test noticed.
    //
    // The climate is above STEAM's condensation point so nothing converts and
    // what this measures is purely motion.
    let mut w = boxed_world(64, 96);
    sim_core::heat::set_climate_k(&mut w, 400);
    w.fill_rect(26, 60, 12, 8, material::STEAM);
    w.seal_baseline();
    w.wake_all();

    let before = mean_y(&w, material::STEAM);
    w.run(400);
    let after = mean_y(&w, material::STEAM);
    assert!(
        after < before - 5.0,
        "steam mean depth went {before:.1} -> {after:.1}; gases are sinking"
    );
}

#[test]
fn a_resumed_world_matches_the_control_whatever_tick_it_was_saved_on() {
    // The single-save-point version of this test passed for weeks while
    // resume was genuinely broken: wake requests raised during a sweep sat in
    // a queue that no snapshot carried, so a world saved on the wrong tick
    // reloaded with chunks asleep that should have woken. It reproduced on
    // roughly 1 save point in 250, which one fixed sample will never find.
    let mut diverged = Vec::new();
    for sc in [Scene::SandColumn, Scene::Steamworks, Scene::Strata] {
        for save_at in 1..110u64 {
            let mut w = scene::build(sc, 96, 96, SEED);
            w.run(save_at);
            assert_eq!(
                w.pending_wake_count(),
                0,
                "{} left wake requests queued across the tick boundary at {save_at}",
                sc.name()
            );

            let blob = snapshot::save(&w);
            let mut resumed = snapshot::load(&blob).expect("snapshot should load");
            let mut control = w;
            control.run(40);
            resumed.run(40);
            if world_hash(&resumed) != world_hash(&control) {
                diverged.push(format!("{}@{save_at}", sc.name()));
            }
        }
    }
    assert!(diverged.is_empty(), "resume diverged at: {diverged:?}");
}

#[test]
fn gas_rises_at_the_rate_its_gate_specifies() {
    // The rise gate (6/16 per tick) is what makes gas climb slower than
    // matter falls. Giving `flow_chain` an upward escape probe to stop gases
    // sinking silently bypassed it: a gas that lost the roll rose through the
    // ceiling-crawl instead, so every gas rose every tick. The gate now covers
    // both paths.
    //
    // Binomial: n=80, p=6/16 gives mean 30, sigma 4.33; this band is 4 sigma.
    let mut w = boxed_world(16, 96);
    sim_core::heat::set_climate_k(&mut w, 400);
    w.set_cell(8, 90, material::STEAM);
    w.seal_baseline();
    w.wake_all();

    let find = |w: &World| {
        for y in 0..w.h {
            for x in 0..w.w {
                if w.mat_at(x, y) == material::STEAM {
                    return (x, y);
                }
            }
        }
        (-1, -1)
    };
    let (_, mut py) = find(&w);
    let mut rose = 0;
    for _ in 0..80 {
        w.step();
        let (_, ny) = find(&w);
        if ny < py {
            rose += 1;
        }
        py = ny;
    }
    assert!(
        (13..=47).contains(&rose),
        "gas rose on {rose}/80 ticks; the 6/16 gate predicts ~30"
    );
}
