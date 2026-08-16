//! CLI for the simulation kernel.
//!
//! Subcommands: `verify`, `bench`, `hash`, `dump`, `snapshot`, `resume`, and
//! (with `--features window`) `run` for a live view.
//!
//! Argument parsing is hand-rolled to keep the dependency list at one
//! optional crate; the surface is small enough that a parser library would
//! cost more than it saves.

mod render;
#[cfg(feature = "window")]
mod viewer;

use sim_core::scene::{self, Scene};
use sim_core::{material, snapshot, world_hash, World};
use std::time::Instant;

const DEFAULT_W: i32 = 512;
const DEFAULT_H: i32 = 512;
const DEFAULT_SEED: u32 = 0xC0FF_EE01;

struct Args {
    cmd: String,
    scene: Scene,
    ticks: u64,
    seed: u32,
    width: i32,
    height: i32,
    out: Option<String>,
    json: bool,
    heat: bool,
}

fn usage() -> ! {
    eprintln!(
        "\
sim — deterministic cellular-material kernel

USAGE:
  sim verify   [scene]           run invariant checks (exit 1 on failure)
  sim bench    [--json]          benchmark suite
  sim hash     [scene] --ticks N print the authoritative state hash
  sim dump     [scene] --ticks N --out F.ppm   render one frame
  sim snapshot [scene] --ticks N --out F.snap  save state
  sim resume   --out F.snap --ticks N          load and continue
  sim run      [scene]           live viewer (build with --features window)

SCENES: {}

OPTIONS:
  --ticks N     simulation ticks (default 600)
  --seed N      world seed (default {DEFAULT_SEED})
  --size W H    world dimensions (default {DEFAULT_W}x{DEFAULT_H})
  --out PATH    output file
  --json        machine-readable output
  --heat        render the temperature field instead of materials
",
        Scene::ALL
            .iter()
            .map(|s| s.name())
            .collect::<Vec<_>>()
            .join(", ")
    );
    std::process::exit(2)
}

fn parse() -> Args {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv[0] == "--help" || argv[0] == "-h" {
        usage();
    }
    let mut a = Args {
        cmd: argv[0].clone(),
        scene: Scene::SandColumn,
        ticks: 600,
        seed: DEFAULT_SEED,
        width: DEFAULT_W,
        height: DEFAULT_H,
        out: None,
        json: false,
        heat: false,
    };
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--ticks" => {
                i += 1;
                a.ticks = argv
                    .get(i)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| usage());
            }
            "--seed" => {
                i += 1;
                a.seed = argv
                    .get(i)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| usage());
            }
            "--size" => {
                a.width = argv
                    .get(i + 1)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| usage());
                a.height = argv
                    .get(i + 2)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| usage());
                i += 2;
            }
            "--out" => {
                i += 1;
                a.out = argv.get(i).cloned();
            }
            "--json" => a.json = true,
            "--heat" => a.heat = true,
            s if !s.starts_with("--") => {
                a.scene = Scene::parse(s).unwrap_or_else(|| {
                    eprintln!("unknown scene: {s}");
                    usage()
                })
            }
            s => {
                eprintln!("unknown option: {s}");
                usage()
            }
        }
        i += 1;
    }
    a
}

fn main() {
    let a = parse();
    let code = match a.cmd.as_str() {
        "verify" => cmd_verify(&a),
        "bench" => cmd_bench(&a),
        "hash" => cmd_hash(&a),
        "dump" => cmd_dump(&a),
        "snapshot" => cmd_snapshot(&a),
        "resume" => cmd_resume(&a),
        "run" => cmd_run(&a),
        _ => usage(),
    };
    std::process::exit(code);
}

fn build(a: &Args) -> World {
    scene::build(a.scene, a.width, a.height, a.seed)
}

/// Invariants that must hold for any scene, at any tick.
fn check(w: &World, label: &str, fails: &mut Vec<String>) {
    for (m, actual, expect) in w.conservation_errors() {
        fails.push(format!(
            "{label}: {} count {actual}, ledger expects {expect}",
            material::info(m).name
        ));
    }
    for (m, actual, counter) in w.counter_drift() {
        fails.push(format!(
            "{label}: {} incremental counter {counter} disagrees with rescan {actual}",
            material::info(m).name
        ));
    }
}

fn cmd_verify(a: &Args) -> i32 {
    let mut fails = Vec::new();

    for &sc in Scene::ALL {
        let mut w = scene::build(sc, a.width, a.height, a.seed);
        let before = w.count_of(material::SAND);
        let released = scene::release(sc, &mut w);
        for t in 0..a.ticks {
            w.step();
            if t % 97 == 0 {
                check(&w, sc.name(), &mut fails);
            }
        }
        check(&w, sc.name(), &mut fails);

        // Sand is never created or destroyed by movement alone; the shelf
        // release is a command and shows up in the ledger, not as a leak.
        if sc == Scene::SandColumn && w.count_of(material::SAND) != before {
            fails.push(format!(
                "{}: sand {} -> {} (shelf released {released} cells)",
                sc.name(),
                before,
                w.count_of(material::SAND)
            ));
        }

        // Determinism: same seed, same ticks, same hash.
        let h1 = world_hash(&w);
        let mut w2 = scene::build(sc, a.width, a.height, a.seed);
        scene::release(sc, &mut w2);
        w2.run(a.ticks);
        if world_hash(&w2) != h1 {
            fails.push(format!(
                "{}: repeated run produced a different hash",
                sc.name()
            ));
        }

        // Save/load must be invisible to the simulation.
        let blob = snapshot::save(&w);
        match snapshot::load(&blob) {
            Ok(mut loaded) => {
                if world_hash(&loaded) != h1 {
                    fails.push(format!(
                        "{}: snapshot round trip changed the hash",
                        sc.name()
                    ));
                }
                let mut control = w2;
                control.run(120);
                loaded.run(120);
                if world_hash(&loaded) != world_hash(&control) {
                    fails.push(format!(
                        "{}: resumed run diverged from the uninterrupted control",
                        sc.name()
                    ));
                }
            }
            Err(e) => fails.push(format!("{}: snapshot failed to load: {e}", sc.name())),
        }

        println!(
            "{:<12} tick {:>6}  awake {:>4}/{:<4}  hash {:016x}",
            sc.name(),
            w.tick,
            w.awake_chunks(),
            w.chunks.len(),
            h1
        );
    }

    if fails.is_empty() {
        println!(
            "\nOK — all invariants hold across {} scenes",
            Scene::ALL.len()
        );
        0
    } else {
        eprintln!("\nFAILED ({} problems)", fails.len());
        for f in &fails {
            eprintln!("  {f}");
        }
        1
    }
}

struct BenchRow {
    scene: &'static str,
    size: i32,
    ticks: u64,
    median_us: u128,
    p95_us: u128,
    worst_us: u128,
    examined: u64,
    moves: u64,
    awake_end: usize,
    sleep_tick: Option<u64>,
    hash: u64,
}

fn bench_one(sc: Scene, size: i32, ticks: u64, seed: u32) -> BenchRow {
    let mut w = scene::build(sc, size, size, seed);
    scene::release(sc, &mut w);
    // Warm-up so allocation and first-touch page faults are not measured.
    for _ in 0..30 {
        w.step();
    }
    let mut samples: Vec<u128> = Vec::with_capacity(ticks as usize);
    let mut examined = 0u64;
    let mut moves = 0u64;
    let mut sleep_tick = None;
    for _ in 0..ticks {
        let t0 = Instant::now();
        w.step();
        samples.push(t0.elapsed().as_micros());
        examined += w.stats.examined;
        moves += w.stats.moves;
        if sleep_tick.is_none() && w.is_asleep() {
            sleep_tick = Some(w.tick);
        }
    }
    samples.sort_unstable();
    BenchRow {
        scene: sc.name(),
        size,
        ticks,
        median_us: samples[samples.len() / 2],
        p95_us: samples[samples.len() * 95 / 100],
        worst_us: *samples.last().unwrap(),
        examined,
        moves,
        awake_end: w.awake_chunks(),
        sleep_tick,
        hash: world_hash(&w),
    }
}

fn cmd_bench(a: &Args) -> i32 {
    let suite = [
        (Scene::Static, 256, 300u64),
        (Scene::Static, 512, 300),
        (Scene::SandColumn, 256, 600),
        (Scene::SandColumn, 512, 600),
        (Scene::DamBreak, 512, 600),
        (Scene::Strata, 512, 600),
    ];
    let rows: Vec<BenchRow> = suite
        .iter()
        .map(|&(sc, size, ticks)| bench_one(sc, size, ticks, a.seed))
        .collect();

    if a.json {
        println!("{{");
        println!("  \"rustc\": \"{}\",", env!("CARGO_PKG_VERSION"));
        println!(
            "  \"profile\": \"{}\",",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        println!("  \"rows\": [");
        for (i, r) in rows.iter().enumerate() {
            println!(
                "    {{\"scene\":\"{}\",\"size\":{},\"ticks\":{},\"median_us\":{},\"p95_us\":{},\"worst_us\":{},\"examined\":{},\"moves\":{},\"awake_end\":{},\"sleep_tick\":{},\"hash\":\"{:016x}\"}}{}",
                r.scene, r.size, r.ticks, r.median_us, r.p95_us, r.worst_us, r.examined, r.moves,
                r.awake_end,
                r.sleep_tick.map(|t| t.to_string()).unwrap_or_else(|| "null".into()),
                r.hash,
                if i + 1 == rows.len() { "" } else { "," }
            );
        }
        println!("  ]");
        println!("}}");
    } else {
        if cfg!(debug_assertions) {
            eprintln!("warning: debug profile — numbers are not meaningful. Use --release.\n");
        }
        println!(
            "{:<13}{:>6}{:>8}{:>10}{:>9}{:>10}{:>12}{:>11}{:>8}",
            "scene", "size", "ticks", "median", "p95", "worst", "examined", "moves", "sleep"
        );
        for r in &rows {
            println!(
                "{:<13}{:>6}{:>8}{:>9}µs{:>8}µs{:>9}µs{:>12}{:>11}{:>8}",
                r.scene,
                r.size,
                r.ticks,
                r.median_us,
                r.p95_us,
                r.worst_us,
                r.examined,
                r.moves,
                r.sleep_tick
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "—".into()),
            );
        }
    }
    0
}

fn cmd_hash(a: &Args) -> i32 {
    let mut w = build(a);
    scene::release(a.scene, &mut w);
    w.run(a.ticks);
    println!("{:016x}", world_hash(&w));
    0
}

fn cmd_dump(a: &Args) -> i32 {
    let mut w = build(a);
    scene::release(a.scene, &mut w);
    w.run(a.ticks);
    let path = a.out.clone().unwrap_or_else(|| "frame.ppm".into());
    let img = if a.heat {
        render::to_ppm_heat(&w)
    } else {
        render::to_ppm(&w)
    };
    match std::fs::write(&path, img) {
        Ok(()) => {
            println!(
                "{path}: {}x{} at tick {} ({} awake chunks)",
                w.w,
                w.h,
                w.tick,
                w.awake_chunks()
            );
            0
        }
        Err(e) => {
            eprintln!("could not write {path}: {e}");
            1
        }
    }
}

fn cmd_snapshot(a: &Args) -> i32 {
    let mut w = build(a);
    scene::release(a.scene, &mut w);
    w.run(a.ticks);
    let path = a.out.clone().unwrap_or_else(|| "state.snap".into());
    match std::fs::write(&path, snapshot::save(&w)) {
        Ok(()) => {
            println!("{path}: tick {} hash {:016x}", w.tick, world_hash(&w));
            0
        }
        Err(e) => {
            eprintln!("could not write {path}: {e}");
            1
        }
    }
}

fn cmd_resume(a: &Args) -> i32 {
    let path = match &a.out {
        Some(p) => p.clone(),
        None => {
            eprintln!("resume needs --out <snapshot>");
            return 2;
        }
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("could not read {path}: {e}");
            return 1;
        }
    };
    match snapshot::load(&bytes) {
        Ok(mut w) => {
            println!("loaded tick {} hash {:016x}", w.tick, world_hash(&w));
            w.run(a.ticks);
            println!("after {} ticks: hash {:016x}", a.ticks, world_hash(&w));
            0
        }
        Err(e) => {
            eprintln!("{path}: {e}");
            1
        }
    }
}

#[cfg(feature = "window")]
fn cmd_run(a: &Args) -> i32 {
    viewer::run(a.scene, a.width, a.height, a.seed)
}

#[cfg(not(feature = "window"))]
fn cmd_run(_a: &Args) -> i32 {
    eprintln!("this binary was built without the viewer.\n  cargo run --release -p sim_app --features window -- run");
    2
}
