# Dustries

A deterministic cellular-material simulator in Rust. Falling powders, liquids,
gases, density separation, and contact reactions on a chunked, sleeping grid.

This is **Stage 2** of a staged build toward a pixel-physics sandbox with a
full water cycle. The design it implements is documented in
[`SANDUSTRY-TECHNICAL-SPEC.md`](SANDUSTRY-TECHNICAL-SPEC.md).

```bash
cargo test --workspace                     # 55 tests
cargo run --release -p sim_app -- verify   # invariant gate across all scenes
cargo run --release -p sim_app -- bench    # timing suite

cargo run --release -p sim_app -- dump icebox --ticks 900 --heat --out t.ppm

# Live viewer (needs a display; paint with the mouse)
cargo run --release -p sim_app --features window -- run strata
```

## What works

| | |
|---|---|
| **Powders** | fall with momentum, stack, hold a material-specific angle of repose |
| **Liquids** | fall, spread with a dispersion budget, find their level, carry viscosity |
| **Gases** | rise against local density, pool under ceilings, condense when trapped |
| **Density** | displacement is stochastic in the density gap — gold plummets, sand sinks, oil floats, ice would float |
| **Reactions** | `sand + water → 2 wet sand` (declared duplication) and `water + lava → steam` (catalytic) |
| **Temperature** | per-cell heat coupled to a coarse ambient field; conduction, a geothermal gradient, and a world climate the air returns to |
| **Phase change** | ice ⇄ water ⇄ steam, with latent heat and a hysteresis gap, so melting chills the room and nothing flickers at a threshold |
| **Chunks** | 64×64 with wake propagation and sleeping; a settled world costs nothing |
| **Persistence** | canonical versioned snapshots; load-and-continue is bit-identical to never stopping |

Not yet built: the water cycle (evaporation, humidity, clouds, rain,
infiltration), destructible-terrain islands, machines, worldgen,
multithreading. See *Roadmap*.

## The five decisions that shape everything

These are cheap now and expensive to retrofit, which is why they are in Stage 1
rather than deferred.

1. **Randomness is keyed, not streamed.** Every stochastic choice hashes
   `(seed, x, y, tick, stream)`. Nothing draws from a shared RNG, so results
   never depend on traversal order — which is what makes adding threads later a
   *scheduling* change rather than a behavioural one.
2. **Three mutation primitives, one audit.** Swap (conservative), in-place
   transform (ledgered), external command (ledgered). Conservation reduces to
   `count == initial + created − destroyed`, checked every tick in tests. The
   ledger is a reducible accumulator with a `merge`, so per-worker ledgers later
   fold together without redesign.
3. **One packed `u32` per cell.** Material, colour variant, flow direction,
   payload, temperature, momentum, parity, lifetime. Air is the zero word.
4. **Integer arithmetic only** in authoritative state. Densities are kg/m³ × 10
   so gases stay distinct without floats.
5. **Chunks decide *visitation*, not storage.** Storage is one flat array and
   the sweep is globally bottom-up, so a falling column collapses in a single
   tick instead of unzipping at chunk seams. A test asserts sleeping is
   unobservable.

## Verifying, not eyeballing

`sim verify` runs every scene and checks: ledger closure, incremental counters
against a full rescan, repeated-run hash equality, snapshot round-trip, and
that a resumed world matches one that never stopped.

The test suite covers the things that break quietly: tunnelling through
one-cell floors, grains squeezing through diagonal pinches, matter lost at
chunk boundaries, systematic left/right drift, piles that never sleep, stale
parity after a wake, and malformed snapshots (every truncation length, bit
flips, future versions).

Two are worth calling out:

* `sleeping_never_changes_the_result` runs the same scene with and without
  sleeping and compares every cell. It caught a real bug: a chunk waking after
  sleeping an odd number of ticks carried a stale parity bit and lost a tick of
  motion. Chunks now restamp on the wake edge.
* `no_systematic_left_or_right_drift` averages pile centroids over 12 seeds. A
  biased tie-break or a sweep-direction leak shows up as a consistent lean.

That first test also constrains the heat model: because temperature relaxation
happens during a cell's visit, a chunk may only sleep once its cells have
equilibrated. Thermal work counts as activity, and the coarse field wakes a
chunk whenever the temperature a cell could actually read changes.

## Measured

Release build, Xeon @ 2.10 GHz, single-threaded, microseconds per tick.

| scene | size | median | p95 | worst |
|---|---|---|---|---|
| static (settled) | 512² | 0 | 19 | 36 |
| sand_column | 512² | 587 | 685 | 1240 |
| strata | 512² | 689 | 784 | 1452 |
| dam_break | 512² | 1393 | 1779 | 3405 |

A 60 Hz tick budget is 16 667 µs, so the heaviest scene uses about 8% of it.
Settled worlds still cost essentially nothing — the static scenes sleep at tick
31 and examine zero cells thereafter. Temperature added roughly 8% to the
active scenes: the coarse field is 1/64 the cells and steps every fourth tick,
so nearly all of that is the per-cell relaxation fused into the sweep.

## Roadmap

Stage 1 is the substrate. The ordering matters: the chunk scheduler exists
before the water cycle because the humidity and temperature fields are
per-chunk constructs, and building them against an unchunked grid produces
throwaway code.

| Stage | Scope |
|---|---|
| 1 ✅ | Substrate, powders, liquids, gases, density, chunks, sleeping, snapshots |
| 2 ✅ | Temperature: per-cell field + coarse ambient grid, phase changes, latent heat, climate |
| 3 | Water cycle: evaporation → humidity → cloud → rain → infiltration → aquifer, closed-mass |
| 4 | Destructible terrain: connectivity islands, undermined structures fall |
| 5 | Multithreading, if the profile calls for it — the design above keeps it a scheduler change |

## Layout

```
crates/sim_core/     the kernel — no dependencies, no I/O, no rendering
  cell.rs            packed u32 cell word
  material.rs        registry: density, repose, viscosity, palette
  rng.rs             keyed stateless randomness
  ledger.rs          reducible mass accounting
  heat.rs            per-cell temperature, coarse ambient field, phase change
  world.rs           storage, chunks, sleeping, the tick
  movement.rs        powder / liquid / gas rules
  reaction.rs        contact reactions
  snapshot.rs        canonical versioned save format
  hash.rs            authoritative state hash
  scene.rs           shared fixtures
crates/sim_app/      CLI and optional viewer
```

`sim_core` has zero dependencies. The viewer's windowing crate is optional and
off by default, so headless verification always builds.
