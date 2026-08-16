//! Temperature, phase change, and latent heat.

use sim_core::heat;
use sim_core::material::{self, MatId};
use sim_core::scene::{self, Scene};
use sim_core::snapshot;
use sim_core::{cell, world_hash, World};

const SEED: u32 = 0xC0FF_EE01;

fn chamber(w: i32, h: i32, kelvin: i32) -> World {
    let mut world = World::new(w, h, SEED);
    world.fill_rect(0, 0, w, 1, material::BEDROCK);
    world.fill_rect(0, h - 1, w, 1, material::BEDROCK);
    world.fill_rect(0, 0, 1, h, material::BEDROCK);
    world.fill_rect(w - 1, 0, 1, h, material::BEDROCK);
    // Set the climate before placing anything: new matter is stamped with the
    // temperature of the block it arrives in. This has to be the *climate*
    // rather than a one-off ambient write, or the field decays back to room
    // temperature within a few hundred ticks and the chamber is not actually
    // cold for as long as the test runs.
    heat::set_climate_k(&mut world, kelvin);
    world
}

fn seal(w: &mut World) {
    w.seal_baseline();
    w.wake_all();
}

// ---- phase transitions ----

#[test]
fn ice_melts_in_a_warm_room() {
    let mut w = chamber(64, 64, 320);
    w.fill_rect(20, 40, 20, 10, material::ICE);
    seal(&mut w);
    let ice0 = w.count_of(material::ICE);
    assert!(ice0 > 0);

    w.run(600);
    assert_eq!(w.count_of(material::ICE), 0, "ice survived a warm room");
    assert!(w.count_of(material::WATER) > 0, "melt produced no water");
    assert!(w.conservation_errors().is_empty());
}

#[test]
fn water_freezes_in_a_cold_room() {
    let mut w = chamber(64, 64, 230);
    w.fill_rect(20, 40, 20, 10, material::WATER);
    seal(&mut w);

    w.run(600);
    assert!(w.count_of(material::ICE) > 0, "water never froze");
    assert!(w.conservation_errors().is_empty());
}

#[test]
fn water_boils_over_a_heat_source() {
    let mut w = chamber(64, 96, 300);
    w.fill_rect(1, 80, 62, 4, material::LAVA);
    w.fill_rect(20, 60, 20, 12, material::WATER);
    seal(&mut w);

    w.run(900);
    assert!(
        w.ledger.created_of(material::STEAM) > 0,
        "water over lava produced no steam"
    );
    assert!(w.conservation_errors().is_empty());
}

#[test]
fn steam_condenses_once_it_has_cooled() {
    // Hot steam released into a cold room must come back as water.
    let mut w = chamber(64, 64, 250);
    w.fill_rect(20, 30, 20, 10, material::STEAM);
    // Give it boiling-hot cells so the only thing that ends it is cooling.
    for y in 30..40 {
        for x in 20..40 {
            let i = w.idx(x, y);
            w.cells[i] = cell::with_temp(w.cells[i], 47);
        }
    }
    seal(&mut w);
    let steam0 = w.count_of(material::STEAM);

    w.run(4000);
    assert!(
        w.count_of(material::STEAM) < steam0,
        "steam never condensed in a cold room"
    );
    assert!(w.ledger.created_of(material::WATER) > 0);
    assert!(w.conservation_errors().is_empty());
}

#[test]
fn a_cell_held_at_its_threshold_does_not_flicker() {
    // Latent heat exists to stop exactly this: a cell sitting on the freezing
    // point rewriting itself every tick, which would churn the ledger, keep
    // the chunk awake forever, and look like static on screen.
    //
    // Phase changes are counted through the ledger, not by watching cells
    // change material — moving water changes the material at a great many
    // indices without anything freezing at all.
    let freeze_k = 33 * 8; // WATER cold_point, in kelvin
    let mut w = chamber(32, 32, freeze_k);

    // Sealed pocket, so the sample cannot drain away mid-test. Small on
    // purpose: latent heat is real, and a large mass freezing releases enough
    // energy to warm its own block past the melting point and genuinely
    // oscillate. Four cells cannot cross the 16 K hysteresis gap.
    w.fill_rect(9, 19, 6, 1, material::STONE);
    w.fill_rect(9, 21, 6, 1, material::STONE);
    w.fill_rect(9, 20, 1, 1, material::STONE);
    w.fill_rect(14, 20, 1, 1, material::STONE);
    w.fill_rect(10, 20, 4, 1, material::WATER);
    seal(&mut w);

    w.run(1500);

    let froze = w.ledger.created_of(material::ICE);
    let melted = w.ledger.created_of(material::WATER);
    assert_eq!(froze, 4, "the pocket should freeze once, not {froze} times");
    assert_eq!(
        melted, 0,
        "ice melted back {melted} times — the hysteresis gap is not holding"
    );
}

#[test]
fn latent_heat_is_paid_by_the_surroundings() {
    // Melting ice must measurably chill the room it melts in.
    //
    // Measured as the *minimum* reached, not the final value: the climate
    // pulls the room back to 320 K within a few hundred ticks, so sampling at
    // the end would show the recovery rather than the effect.
    fn coldest(m: MatId) -> i32 {
        let mut w = chamber(64, 64, 320);
        w.fill_rect(20, 40, 24, 16, m);
        seal(&mut w);
        let mut min_k = i32::MAX;
        for _ in 0..300 {
            w.step();
            min_k = min_k.min(heat::ambient_k(&w, 32, 45));
        }
        min_k
    }

    let inert = coldest(material::STONE);
    let icy = coldest(material::ICE);
    assert!(
        icy < inert - 8,
        "melting ice did not cool its surroundings (ice {icy} K vs inert {inert} K)"
    );
}

// ---- transport ----

#[test]
fn heat_falls_off_with_distance_from_a_source() {
    let mut w = chamber(128, 128, 290);
    w.fill_rect(60, 120, 8, 4, material::LAVA);
    seal(&mut w);
    w.run(400);

    let near = heat::ambient_k(&w, 64, 110);
    let mid = heat::ambient_k(&w, 64, 80);
    let far = heat::ambient_k(&w, 64, 20);
    assert!(
        near > mid && mid >= far,
        "no thermal gradient: near {near} K, mid {mid} K, far {far} K"
    );
    assert!(near > 300, "lava failed to heat its surroundings: {near} K");
}

#[test]
fn temperature_stays_bounded_around_a_permanent_source() {
    // The world edge and the baseline pull are the sinks that keep a pinned
    // source from heating everything without limit.
    let mut w = chamber(96, 96, 290);
    w.fill_rect(1, 90, 94, 4, material::LAVA);
    seal(&mut w);
    w.run(6000);

    for y in (4..92).step_by(8) {
        let k = heat::ambient_k(&w, 48, y);
        assert!(
            (0..=2040).contains(&k),
            "ambient left the representable range at y={y}: {k} K"
        );
    }
    let ceiling = heat::ambient_k(&w, 48, 8);
    assert!(
        ceiling < 900,
        "heat ran away: ceiling reached {ceiling} K far from the source"
    );
}

#[test]
fn placed_matter_arrives_at_room_temperature() {
    let mut w = chamber(64, 64, 400);
    w.set_cell(32, 32, material::SAND);
    let t = cell::temp(w.get(32, 32)) as i32 * 8;
    assert!(
        (t - 400).abs() <= 8,
        "placed sand was {t} K in a 400 K room"
    );
}

// ---- interaction with sleeping ----

#[test]
fn a_thermally_uniform_world_still_sleeps() {
    // Heat must not become a reason chunks never rest. With no gradient the
    // integer field reaches equilibrium exactly and stops changing.
    let mut w = scene::build(Scene::Static, 128, 128, SEED);
    let mut slept = None;
    for _ in 0..400 {
        w.step();
        if w.is_asleep() {
            slept = Some(w.tick);
            break;
        }
    }
    assert!(
        slept.is_some(),
        "world never slept with the heat system running ({} chunks awake)",
        w.awake_chunks()
    );
}

#[test]
fn a_new_heat_source_wakes_the_region_around_it() {
    let mut w = scene::build(Scene::Static, 128, 128, SEED);
    w.run(120);
    assert!(w.is_asleep(), "precondition: the world should be at rest");

    // Drop lava in and let the coarse pass run; the thermal gradient must
    // wake chunks even though nothing has moved.
    w.set_cell(64, 100, material::LAVA);
    w.run(heat::HEAT_SUBSTEP * 3);
    assert!(!w.is_asleep(), "a heat source did not wake anything");
}

// ---- persistence and determinism ----

#[test]
fn temperature_survives_a_snapshot() {
    let mut w = scene::build(Scene::Icebox, 128, 128, SEED);
    w.run(400);
    let h = world_hash(&w);
    let amb: Vec<i32> = w.ambient.clone();

    let blob = snapshot::save(&w);
    let loaded = snapshot::load(&blob).expect("snapshot should load");
    assert_eq!(loaded.ambient, amb, "ambient field did not round trip");
    assert_eq!(world_hash(&loaded), h);

    // And the resumed world must keep evolving identically.
    let mut control = w;
    let mut resumed = loaded;
    control.run(400);
    resumed.run(400);
    assert_eq!(world_hash(&resumed), world_hash(&control));
}

#[test]
fn thermal_scenes_are_deterministic() {
    for &sc in &[Scene::Icebox, Scene::Steamworks] {
        let mut a = scene::build(sc, 128, 128, SEED);
        let mut b = scene::build(sc, 128, 128, SEED);
        a.run(800);
        b.run(800);
        assert_eq!(
            world_hash(&a),
            world_hash(&b),
            "{} is not reproducible with heat active",
            sc.name()
        );
    }
}

#[test]
fn the_full_phase_chain_runs() {
    // Icebox: ice on a shelf in a cold room, lava below. Over time the ice
    // must melt, the meltwater must reach the lava, and steam must appear.
    let mut w = scene::build(Scene::Icebox, 160, 160, SEED);
    let ice0 = w.count_of(material::ICE);
    assert!(ice0 > 100, "fixture should start with a real block of ice");

    w.run(6000);
    assert!(
        w.count_of(material::ICE) < ice0,
        "no ice melted over the lava trough"
    );
    assert!(
        w.ledger.created_of(material::WATER) > 0,
        "ice never became water"
    );
    assert!(
        w.ledger.created_of(material::STEAM) > 0,
        "meltwater never reached the lava"
    );
    assert!(w.conservation_errors().is_empty());
}
