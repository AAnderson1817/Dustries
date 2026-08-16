# Sandustry — Technical Deconstruction & Derivative Engine Specification

Engineering document. Reverse-engineered specification of Sandustry's simulation architecture (Lantto Games / Hooded Horse; custom TypeScript engine, PixiJS, Electron `[V: dev itch comment, demo bundle]`) plus an implementable design for one shared engine core and three derivative targets. Not a clone spec: real-game facts are labeled and separated from original design.

## Epistemic tags

| Tag | Meaning |
|---|---|
| `[V: source]` | Verified. Read from a nameable source: the shipped demo bundle v0.0.5 (`[V: demo bundle]`, community mirror TyllerTheGamer/sandustrybundle, read directly), community mod tooling source (`[V: mod tooling]` — Fluxloader, CustomMapLoader, sandkit-surface-map, sandforge-loader), the publisher-hosted wiki (`[V: official wiki]`, wiki.hoodedhorse.com/Sandustry), the Steam store page (`[V: Steam page]`), developer comments (`[V: dev itch comment]`), or comparanda sources (`[V: Noita GDC]` = GDC 2019 "Exploring the Tech and Design of Noita" transcript; `[V: TPT source]`; `[V: Sandspiel source]`). |
| `[I]` | Inferred from observed behavior or engineering necessity. |
| `[S]` | Speculative — this document's design proposal, not Sandustry's. Load-bearing `[S]` values carry a valid range and the observable that falsifies them. |
| `[U]` | Uncertain — seen only in forum/search snippets; do not build on it. |

Sourcing caveat, stated once: direct fetches of itch.io/Steam/wiki pages were blocked in the research environment; `[V: official wiki]` and `[V: dev itch comment]` content arrived via search-snippet retrieval, cross-confirmed verbatim across independent queries where marked. Bundle and mod-tooling facts were read directly from source and are the strongest evidence class. The demo bundle is v0.0.5 (Feb 2025); the Early Access build (2026-08-13) may differ internally.

Cross-reference convention: bare §0–§8 and "constitution §N" references cite Appendix A (the canonical decision record); §5.x, §6.x, and §7 cite this document's sections.

## Shared core and derivative targets

One engine core (§5.1–§5.6 + §5.7 at crumble tier, §5.10–§5.15, D-series decisions in Appendix A) serves three targets; per-target deltas are specified in §7:

| Target | Scope | Drops | Emphasizes |
|---|---|---|---|
| **T1 — Pixel physics sandbox** | Materials, reactions, heat, destructible terrain | Economy, machines, research | §5.2–§5.7 at full fidelity; brush UX |
| **T2 — Hydrological world sim** | Full closed-mass water cycle, long-horizon stable | Combat, economy | §5.4 expensive tier; mass ledger; 10⁶-tick stability |
| **T3 — Automation layer** | Machines, belts, pipes, separation, recipes, research on the shared pixel field | — | §5.8–§5.9; throughput determinism |

Target stack for every recommendation: single self-contained HTML file, vanilla JS, no build step; typed arrays, struct-of-arrays, zero per-cell allocation; Canvas2D `ImageData` or WebGL2 texture upload; Web Workers with `SharedArrayBuffer`+`Atomics` where COOP/COEP allows, documented degraded path otherwise; seeded xorshift32/PCG-class RNG; headless verification via Node or Playwright.

## 5.1 Simulation substrate

### 5.1.1 Grid topology and coordinates

Single 2D side-view plane per world, no z-layering (D1). Gravity acts in +y (down). Conventions, fixed for every section of this document:

| convention | value | rationale |
|---|---|---|
| origin | top-left, x→right, y→down | matches ImageData / canvas / texel row order — zero-flip upload path (§5.11) |
| linear index | `i = y*W + x` (row-major) (D1) | inner sweep iterates x within y: sequential memory, hardware prefetch; dirty-rect row copies are `set()`/`subarray()` on contiguous spans. Sandspiel uses column-major `x*h+y` [V: Sandspiel source]; row-major wins for us because lateral liquid dispersion (§5.3) and ImageData rows are both x-contiguous |
| neighbors | below `i+W`, above `i−W`, left `i−1`, right `i+1` | — |
| chunk coords | `cx = x >>> 6`, `cy = y >>> 6` (CHUNK=64 → shift 6, D1) | chunk index `c = cy*(W>>>6) + cx` |
| world size constraint | W, H multiples of CHUNK | no partial chunks; note the real demo map 1280×1280 is 20×64 exactly [I: arithmetic] |

Out-of-bounds policy [S]: worldgen bakes a 1-cell BEDROCK (matId 1) ring at the world border so the common single-step kernels (fall 1, slide 1) never bounds-check; only multi-cell trajectories (momentum falls up to MAX_MOVE=8, particle reinsertion §5.13→§5.3) clamp explicitly. Falsifier: any kernel reading `i+W` at `y = H−1` without hitting BEDROCK is a bug the harness (§6.10) catches with a canary pattern outside the ring.

Chunking (D1): CHUNK = 64×64 cells `[S: range 32–128; falsified by profiling, §5.12]`. Per-chunk metadata (awake flag, sleep counter per SLEEP_TICKS, dirty rect, sparse aux-plane pointers per D2/D8) lives in a parallel SoA indexed by chunk index. Chunk sleep/wake protocol is owned by §5.12; movement clamp MAX_MOVE = 8 ≤ CHUNK/2 guarantees a chunk's writes stay within its own cells plus a 1-chunk halo (D3, D4).

### 5.1.2 World extent

Real game: demo world is a fixed 1280×1280 map loaded from blueprint PNGs, identical for every player [V: demo bundle]; community map loader validates custom maps and warns above 3× scale = 3840×3840 [V: mod tooling]; the game's chunkSize is 40 with vertical thread-columns 80 cells wide [V: demo bundle]. No public measurement of the EA world size exists [V: facts digest]; EA generation is hybrid tile-random/procedural (D14).

Our reference extents (D1, user-specified targets `[S]`):

| name | size | cells | chunks (64) | role |
|---|---|---|---|---|
| WORLD_MED | 1024×576 | 589,824 | 16×9 = 144 | single-thread target |
| WORLD_BIG | 4096×2304 | 9,437,184 | 64×36 = 2304 | multithread target (D4/D5) |

Feasibility corrections for these extents (all-active vs partially-active budgets) are owned by §5.12; this section only fixes the address space.

### 5.1.3 Cell storage: packed Uint32 vs SoA planes vs objects

Decision (D2): one packed Uint32 per cell in a single flat `Uint32Array grid` (SharedArrayBuffer-backed when available, D4), plus **static** per-material property tables in SoA form (length-256 typed arrays indexed by `matId`), plus sparse per-chunk auxiliary planes on demand. The shipped game instead stores a plain 2D JavaScript array of cell objects plus a separate particle representation [V: demo bundle]; our packing is a deliberate divergence (§6.11).

Three candidates, argued concretely:

**(a) Object per cell** (what the demo ships [V: demo bundle]). ~50–100 B/cell with pointer + hidden-class overhead [I: V8 object cost]; WORLD_BIG ≈ 0.5–1 GB and a GC-scannable graph of 9.4 M objects. Pointer-chasing per neighbor read defeats the prefetcher. Cannot be shared across workers at all — this is precisely the constraint the developer described ("can't share arbitrary memory between threads") that forced the shipped game's duplicated flat SAB projections [V: dev itch comment] (topology in §5.12). Rejected.

**(b) SoA dense planes** — `mat: Uint8Array`, `temp: Uint8Array`, `misc: Uint8Array`, `flags: Uint8Array` (≈ same 4 B/cell total). Superficially attractive: a 64 B cache line holds 64 cells of one plane, and single-field passes (heat relax, render palette) touch minimal bytes. It loses on the hot path:
- The movement kernel reads `matId + parity + vel` and, on a move, **swaps every field of two cells**. Packed: 2 loads + 2 stores. Four planes: 8 loads + 8 stores across 4 unrelated prefetch streams. Movement dominates the awake-cell budget (§5.12), so the kernel's store count is the figure of merit.
- Cross-plane **tearing under threads**: JS guarantees tear-free access only per element; a reader in another worker can observe plane A's new byte with plane B's old byte — `matId = WATER` paired with a stale LAVA temp. With one Uint32 word, every cross-thread read is a consistent whole cell (aligned 32-bit accesses; use `Atomics.load/store` on the shared array where the D4 phase contract doesn't already order the access). Multi-plane consistency would need locks; Atomics cannot span arrays.
- **Upload path** (D12): the WebGL2 renderer uploads the grid verbatim as an R32UI integer texture via `texSubImage2D` from the very same Uint32Array — zero repack, zero copy beyond the driver's. SoA needs 4 textures and 4 uploads, or a gather pass costing a full extra write of every dirty cell per frame.

**(c) Packed Uint32** (chosen). Costs accepted: single-field update is read-modify-write with shift/mask (2–4 extra ALU ops, ~free next to the load [I]); field widths are hard-capped by the 32-bit budget (§6.1 justifies each). A 64 B line holds 16 cells — a row sweep touches one line per 16 cells visited. Per-material *constants* (density, dispersion, flammability… §6.2) stay out of the word entirely: they are immutable per matId, so length-256 SoA tables give O(1) lookup and stay resident in L1 (a few KB total).

Comparandum: Sandspiel's cell is likewise a packed 4-byte struct `{species, ra, rb, clock}` [V: Sandspiel source]; The Powder Toy keeps a per-pixel `pmap` of (index,type) words [V: TPT source]. Packed small words are the genre norm; the shipped game's object-array choice is the outlier and is implicated in its own multithreading contortions (§5.12).

### 5.1.4 The cell word

Exact layout owned jointly with §6.1 (full bit-range table, masks, accessors there). Field names used document-wide: `matId`, `variant`, `aux`, `temp`, `vel`, `parity`, `life` (D2, constitution §2). One line, once: **the shipped game's actual per-cell packing is unknowable without decompiling beyond what the bundle exposes; every width below is [S] design informed by the [V]/[I] anchors cited.**

Width justifications (table in §6.1; reasoning here):

- `matId` 8 bits (0–255): the demo alone has 30 cell types + 20 particle types = 50 species [V: demo bundle] and the EA taxonomy adds dozens more [V: official wiki]; our canonical set (§3, §6.2) uses ~30 + the reserved MACHINE band 240–255 (D10). 6 bits (64) would already be tight for T1+T3 derivatives sharing one core; 8 bits costs nothing in a 32-bit word and makes the machine-band test a single mask (§6.1).
- `variant` 4 bits (3 for LIQUID/GAS classes — bit 11 is their first-class flowDir field, §5.3.4/§6.1): the ONLY per-cell color storage (D12) — 16 jitter values (8 for fluids, visually free since fluid texture derives from position hash), set once at creation from the RNG (§5.1.7), never persisted (D15, regenerated from position hash on load). More would be wasted: remaining visual texture is derived in-shader from position hash (D12).
- `aux` 4 bits: per-material multiplexed payload (D2, D8): moisture 0–15 with SAT_CAP=16 units = exactly one full water cell absorbed (§5.4); latent-heat progress 0→15 at phase boundaries (D8); growth stage for alive materials (§5.5); dissolved cargo for liquids. 4 bits is the smallest width that makes 16ths-of-a-cell the document-wide moisture quantum (D11 mass closure counts aux in 1/16-cell units).
- `temp` 8 bits, `T_K = temp×8`, 0–2040 K, step 8 K (D8): ceiling clears every phase point in §3 (highest: sand→glass 1873 K `[S]`) with lava pinned at LAVA_TEMP_K = 1500 K (§5.6.4); 8 K resolution is far below the smallest gap between adjacent phase thresholds (50 K, oil 523 / wood 573 `[S]`), so quantization can never merge two phase behaviors [I]. 8 bits also makes the temp plane droppable/reconstructible at the cheap persistence tier (D15).
- `vel` 3 bits (0–7): falling-momentum counter — extra fall attempts granted this tick, so effective fall speed is 1+vel ≤ 8 = MAX_MOVE cells/tick (D3), which is the halo-correctness cap (D4). The grid never stores 2D velocity; anything ballistic leaves the grid for the particle list (D9) which carries Float32 vx,vy. The real game integrates GRAVITY = 0.06 cells/tick² on its particle representation [V: demo bundle]; at 60 Hz a 3-bit counter saturates after ~2 s of freefall — beyond that matter should be a particle anyway [I].
- `parity` 1 bit: updated-this-tick when `parity == tick & 1` (D3). One bit replaces an O(N) clear pass; identical trick to Sandspiel's `clock == generation` guard [V: Sandspiel source].
- `life` 4 bits (0–15): decay counter for ephemerals (FIRE, SMOKE, SPARK-class). Expected lifetimes beyond 15 ticks are realized by stochastic decrement (probability p per tick → mean 15/p ticks) rather than wider fields; decrement policy per material is §5.2/§5.5's table.

Zero-word invariant [S]: `0x00000000` decodes as AIR, variant 0, aux 0, temp 0, vel 0, parity 0, life 0. AIR's stored temp is defined as "no thermal mass — reads ambient field" (§5.6), so the all-zero word is a *valid* AIR cell. Consequences: `new Uint32Array(n)` is a legal empty world; RLE of cleared regions is maximal (D15); `grid.fill(0)` is bulk-erase. Falsifier: if §5.6 ever gives AIR per-cell heat capacity, AIR words must be initialized to ambient and this invariant dies — flagged as a cross-section constraint.

### 5.1.5 Update discipline: in-place, single buffer, bias defeat

Decision (D3): in-place update, single buffer, parity-bit updated flag, sweep bottom-up (`y = H−1 … 0`), horizontal direction alternating per tick (even tick L→R, odd R→L), gases in the same sweep, per-cell movement clamped to MAX_MOVE = 8.

Why bottom-up: processing the lowest cells first lets each vacated cell be immediately claimable by the cell above *within the same tick*, so a suspended column compacts naturally and every grain in a freefalling column advances every tick. A top-down sweep blocks each cell on its not-yet-moved lower neighbor — only the bottom grain of a column moves per tick, and columns fall at 1/height speed [I: standard falling-sand result]. Gases rising in the same bottom-up sweep are protected from double-update by the parity bit (a gas moved up lands in not-yet-scanned territory and would be revisited; `parity == tick&1` skips it) (D3).

Why not double-buffering, and why the other bias-killers lose:

| scheme | verdict | reason |
|---|---|---|
| **double buffer** (read A, write B) | rejected | 2× grid memory (+37.75 MB at WORLD_BIG, §5.1.8); two source cells can claim one destination → needs a conflict-arbitration pass or per-cell claim flags; kills same-tick vacate-chaining, so columns fall slowly (see above); swap semantics (displacement, D2/§3) become two-buffer merges. Noita is single-buffered at scale [V: Noita GDC] |
| **cell-checkerboard passes** (update black cells, then white) | rejected | doubles pass count and memory traffic; still breaks vacate-chaining (a black cell can't fall into a white hole opened this pass until the next pass); solves a threading problem we solve at *chunk* granularity instead (D4's 4-phase chunk checkerboard) where it costs 4 barriers/tick, not a per-cell pattern |
| **randomized scan order** (seeded permutation per tick) | rejected | statistically unbiased but destroys sequential access — random walks over a 37.75 MB array thrash cache/TLB; needs a 4 B/cell permutation table (a whole second plane); breaks bottom-up chaining so fall speed becomes stochastic; determinism is retainable (seeded shuffle) but at ~10× kernel cost [I] |
| **per-tick horizontal flip** (chosen, D3) | accepted | zero memory, zero extra passes, preserves row-major locality both directions; L→R's rightward preference in ties (equal left/right options) is exactly cancelled on the next tick — bias period 2 ticks ≈ 33 ms, below perceptual threshold at 60 Hz [I]. Sandspiel ships the same generation-parity scan flip [V: Sandspiel source] |
| **per-tick vertical flip / column sweep** | rejected | gravity breaks the symmetry argument: up-sweep ticks would stall falling columns (top-down problem above); column-major sweeps stride W×4 B between consecutive cells — cache-hostile in row-major layout |

Residual artifacts of the chosen scheme, stated honestly: (1) within one tick, lateral dispersal has a directional preference — visible only in single-tick stills, not at 60 Hz [I]; (2) a cell moved laterally *against* the scan direction re-enters scanned territory and is frozen by parity until next tick — this is the intended "one update per tick" semantics, not a bug; (3) intra-row ties between two simultaneously-eligible movers are resolved by scan order, which the per-tick flip alternates. Randomization of individual choices (left-vs-right when both open) is additionally decided by the keyed RNG (§5.1.7), not by scan order, so the flip only has to kill *residual* ordering bias, not carry the whole load [S].

MAX_MOVE = 8 is the contract between this section and threading: no cell influence propagates farther than 8 cells per tick, so D4's phase-disjoint chunks (never 8-adjacent within a phase) and D5's halo bands (width MAX_MOVE) are race-free by construction. Any new kernel that moves matter must clamp to it; the harness asserts it (§6.10).

### 5.1.6 Tick vs frame

Fixed TICK_HZ = 60 sim `[I: matches observed cadence; range 30–120]` (D7); the demo runs 60 fps rAF-driven with a 20 ms frame-delta clamp, lockFps false [V: demo bundle]. Render is decoupled (rAF), no interpolation — at 60/60 the phases align and interpolation would buy nothing while requiring a second position state (D7). Catch-up is capped at CATCHUP_MAX = 2 sim ticks per frame [value per D7; name introduced here], after which the remaining time debt is *dropped* — simulation time dilates (slow motion) instead of spiraling (each extra catch-up tick makes the frame longer, which demands more catch-up ticks — the classic death spiral) (D7). The demo's 20 ms clamp is the degenerate form of the same policy: at most ~1.2 ticks of debt honored per frame, everything beyond dilates [I: from clamp value].

```js
const STEP_MS = 1000 / TICK_HZ;         // 16.667
let acc = 0, last = performance.now();
function frame(now) {
  acc += Math.min(now - last, FRAME_CLAMP_MS);   // FRAME_CLAMP_MS = 50 [S: range 20–100;
  last = now;                                    // too low = dilation on every hiccup,
  let steps = 0;                                 // too high = post-tab-switch fast-forward]
  while (acc >= STEP_MS && steps < CATCHUP_MAX) { simTick(++tick); acc -= STEP_MS; steps++; }
  if (acc >= STEP_MS) acc = STEP_MS * 0.999;     // drop debt → slow-motion, no spiral (D7)
  render();                                      // rAF-paced, reads grid directly (§5.11)
  requestAnimationFrame(frame);
}
```

`tick` is the global monotonically increasing sim-tick counter — it feeds the parity test (D3) and the RNG key (D6). Headless verification (constitution §0) drives `simTick` in a plain loop with no accumulator; determinism (§5.1.7) guarantees identical worlds either way.

### 5.1.7 Deterministic RNG under multithreading

Decision (D6): stateless keyed RNG for all simulation randomness; sequential PRNG only inside single-owner fixed-order subsystems.

**Why sequential PRNG breaks.** A sequential generator (xorshift32, PCG stream) defines randomness by *call order*: the n-th draw gets the n-th output. Under D4, chunks are pulled from a work queue by whichever worker is free; the number of draws a chunk consumes depends on its contents (only stochastic decisions draw). Therefore the mapping cell→stream-position depends on (a) worker count, (b) OS scheduling of the queue, (c) world state of every previously processed chunk. Change any — run the same save on a 4-core laptop instead of an 8-core desktop — and every cell sees different random numbers: divergent worlds, unreproducible bugs, broken replays. Per-worker streams don't fix it (chunk→worker assignment still varies with count and scheduling); per-chunk streams fix ordering but make save files carry one stream position per chunk and still break if intra-tick kernel order ever changes. The stateless form has no position: the value is a pure function of *where, when, and why* it is asked for.

```js
// D6, verbatim. All Math.imul → 32-bit wrapping multiply; >>> 0 → uint32.
function lowbias32(x) {            // hash-prospector "lowbias32" pre-scramble
  x ^= x >>> 16; x = Math.imul(x, 0x7FEB352D);
  x ^= x >>> 15; x = Math.imul(x, 0x846CA68B);
  x ^= x >>> 16; return x >>> 0;
}
function mix32(h) {                // xorshift-multiply finalizer (murmur3 fmix32)
  h ^= h >>> 16; h = Math.imul(h, 0x85EBCA6B);
  h ^= h >>> 13; h = Math.imul(h, 0xC2B2AE35);
  h ^= h >>> 16; return h >>> 0;
}
function rand32(x, y, tick, streamId) {
  const key = (Math.imul(x, 0x9E3779B1) ^ Math.imul(y, 0x85EBCA77)
             ^ Math.imul(tick, 0xC2B2AE3D) ^ streamId) >>> 0;
  return mix32((SEED ^ lowbias32(key)) >>> 0);   // 32 uniform bits
}
// uniform [0,1):        rand32(...) * 2.3283064365386963e-10   // 1/2^32
// Bernoulli(p):         rand32(...) < Math.min(4294967295, Math.round(p * 4294967296)) >>> 0   // unsigned threshold; the |0 form breaks every p ≥ 0.5
```

Discipline:
- `streamId` separates *purposes* at the same (x,y,tick) so two kernels never correlate. Registry `[S]` — the ONE registry; kernels must use these names and values (no local re-declarations): STREAM_MOVE=1, STREAM_DISPERSE=2, STREAM_REACT=3, STREAM_PHASE=4, STREAM_EVAP=5, STREAM_GROWTH=6, STREAM_DECAY=7, STREAM_MACHINE=8, STREAM_PARTICLE=9, STREAM_WORLDGEN=10, STREAM_WATER_COARSE=11, STREAM_WICK=12 (§6.5.2), STREAM_TIEBREAK=13, STREAM_SWAP=14, STREAM_GRAV=15, STREAM_GAS=16, STREAM_LIFE=17, STREAM_WISP=18, STREAM_JITTER=19 (§5.3.0), STREAM_HEAT=20, STREAM_FIRE=21, STREAM_FIRE2=22, STREAM_FIRE3=23, STREAM_FIRE4=24, STREAM_SMELT=25 (§5.6). New kernels claim the next integer; ids are part of the save-compat surface (changing one changes every outcome).
- One draw = 32 independent bits; a kernel needing several small decisions for one cell in one tick slices bit-fields from a single `rand32` call rather than re-keying [I: mix cost ~12 int-ops per draw vs ~4 for raw xorshift — amortize].
- Coordinates are *world* coordinates, never chunk-local — a chunk-repartition (CHUNK retune, D1) must not change outcomes.
- Sequential xorshift32 is permitted only where one owner consumes in fixed order (D6): worldgen streams per chunk keyed `mix32(SEED ^ chunkIndex)` (§5.10), per-chunk particle spawners. Never in shared movement/reaction kernels.
- Bitwise determinism across worker counts is thereby achievable — plainly stated (D6): under D4, phases write disjoint cell sets and intra-chunk sweep order is fixed, so the tick's final grid is scheduling-independent; under D5, the seam-ownership schedule is a fixed function of tick parity, same conclusion. The harness runs identical seeds at 1, 2, 8 workers and diffs grids (§6.10).

The shipped demo has no seed and no visible determinism machinery — fixed map, no Atomics, seams resolved by cross-thread reporting [V: demo bundle]; determinism is our requirement (headless verification, T2's 10⁶-tick runs), not an emulation target (§6.11).

### 5.1.8 Memory math

Per-cell dynamic state is exactly 4 B (one Uint32). No second buffer exists (D3). All numbers decimal MB; `[I: arithmetic]` throughout.

| allocation | formula | WORLD_MED 1024×576 | WORLD_BIG 4096×2304 |
|---|---|---|---|
| grid (Uint32) | W×H×4 | 2.36 MB | 37.75 MB |
| ambient temp field (Float32, 8×8 coarse, D8) | (W/8)×(H/8)×4 | 0.037 MB | 0.59 MB |
| humidity field (u8 coarse, D11/§5.4) | (W/8)×(H/8) | 0.009 MB | 0.147 MB |
| chunk metadata (D1, ~32 B/chunk [S]) | (W/64)×(H/64)×32 | 4.6 KB | 73.7 KB |
| particle list (D9: 4×f32 + u32 = 20 B) | PARTICLE_CAP×20 | 0.33 MB | 0.33 MB |
| material property tables (§6.2 SoA) | 256 × ~20 fields | ~6.5 KB (MAT_TABLE_BYTES, §5.2.5) | ~6.5 KB |
| mass ledger (D11, per worker) | 256×8 B×workers | 2 KB | 16 KB (8 workers) |
| **resident total** | | **≈ 2.8 MB** | **≈ 39 MB** |
| double buffer avoided (D3) | W×H×4 | −2.36 MB | −37.75 MB |

Whole-substrate conclusions: WORLD_MED fits in L2/L3 of anything modern — the sim is compute-bound, not memory-bound [I]; WORLD_BIG's 37.75 MB grid exceeds L3, so chunk sleep (§5.12) is what keeps the working set — awake chunks only — cache-sized: at ≤10% awake, ~3.8 MB touched per tick [I: arithmetic]. The single SAB allocation for the grid plus small SABs for coarse fields and the work queue is the entire shared surface under D4; compare the shipped game's five-plus w×h SAB byte planes duplicating projections of per-worker object state [V: demo bundle] (§5.12).

## 5.2 Material model

Shipped-game numeric property values (densities, temperatures, rates) are unknowable without decompiling the EA build; only material names, class vocabulary, and reaction behaviors are [V]. Everything numeric below is our [S] design calibrated to those behaviors.

### 5.2.1 One classed grid, not two matter tiers

The demo engine splits matter into 30 static **cell** types and 20 moving **particle** types (terrain/machines = cells; sand/water/steam = particles) [V: demo bundle]. Our engine collapses both tiers into one grid of matIds (D2) plus the freefall particle list (D9); "is this static or moving" becomes the per-material `class` byte below. Divergence recorded in §6.11. Rationale: one movement kernel, one persistence path, one render path; the demo's split forces duplicate representations across the SAB planes (§5.12).

### 5.2.2 Class taxonomy and the movement contract

`class` is a Uint8 enum; the movement engine (§5.3) dispatches on it and is allowed to assume exactly the contract below — nothing else. Class assignments per material are [I] (from observed game behavior + genre necessity); the enum itself is [S].

| enum | class | falls | lateral behavior | swap contract with §5.3 | heat/react | examples |
|---|---|---|---|---|---|---|
| 0 | EMPTY | — | — | universal move target; never scanned as a mover; parity never set | ambient only | AIR |
| 1 | IMMOVABLE | no | none | never moves, never displaced; movers treat as wall; leaves grid only via mining (§5.14) or transform (§5.5/§5.6) | yes | BEDROCK, STONE, ORE_VEIN, DIRT*, SCORIA, FLUXITE |
| 2 | POWDER | +y | diagonal slip when drop ≥ `repose`; FLAG_WISP adds ±x drift while falling | may displace LIQUID/GAS/EMPTY below via P_swap(ρ) (§3 displacement rule, RHO_SCALE); `vel` momentum counter (§5.1) | yes | SAND, GRAVEL, GOLD_DUST, SNOW, SEED |
| 3 | LIQUID | +y | diagonal, then lateral scan up to `dispersion` cells; skips whole move attempt with P = `viscosity`/255 | displaces lighter LIQUID/GAS/EMPTY via P_swap; stratifies by ρ | yes | WATER, OIL, ACID, LAVA |
| 4 | GAS | −y (UPFLOW) | lateral scan up to `dispersion`; buoyancy order by ρ inverted | displaces heavier GAS/EMPTY above; FLAG_EPHEMERAL decays via `life` (§5.1) | yes | STEAM, SMOKE, CLOUD, FIRE |
| 5 | RIGID | as body | none in-grid | static to the CA; on damage, connectivity recheck (§5.7) detaches components into rigid chunks / D9 particles; re-inserted as cells on rest | yes | ICE, GLASS, WOOD |
| 6 | ALIVE | no | none | static to the CA; growth driven by reaction table using `aux` growth stage (§5.1, §5.5); dies to POWDER/EMPTY | yes | FUNGUS, (SEED after germination) |
| 7 | MACHINE | no | none | immovable except at declared ports; intake deletes cells, output emits (D10); CA never swaps into the footprint | conducts, never transforms | 240–255 band |

\* DIRT is IMMOVABLE while supported terrain, but converts to its powder form when undermined — modeled as DIRT being IMMOVABLE with an unsupported→POWDER demotion rule owned by §5.3 [I: game terrain classes are diggable ground that does not pour, while dug spoil does; the wiki's terrain-vs-solid split is exactly this distinction [V: official wiki]].

Flags byte (`flags`, Uint8 bitset) [S]:

| bit | flag | meaning | set on |
|---|---|---|---|
| 0 | WISP | drifts ±1 x with P=0.5 per fall step [S: P range 0.2–0.8; observable: snow falls in visible zigzag [V: official wiki wisp class]] | SNOW, SPORE |
| 1 | EPHEMERAL | `life` field decrements; 0 → decay product (§5.5) | FIRE, SMOKE |
| 2 | FLAMMABLE | eligible for ignition check (§5.6) | COAL, WOOD, OIL, SLAG, FUNGUS, SEED, SPORE |
| 3 | POROUS | `satCap` > 0; participates in moisture wicking (§5.4) | SAND, DIRT, ASH, WOOD, SEED, SPORE, FUNGUS, GRAVEL |
| 4 | EMISSIVE | shader adds `emissive` glow (§5.11) | LAVA, FIRE, FLUXITE, ACID |

### 5.2.3 Mapping the game's own taxonomy

The game classifies matter as terrain / solid / liquid / gas / slushy / wisp [V: official wiki]. Mapping to engine classes [I]:

| game class | engine mapping | note |
|---|---|---|
| terrain (Dirt, Stone, Scoria, Fluxite…) | IMMOVABLE | diggable ground; yields powder on mining |
| solid (Sand, Gold, Seed, Residue…) | POWDER | falling granular |
| liquid (Water, Lava…) | LIQUID | |
| gas (Steam, Depleted Steam…) | GAS | |
| slushy (Wet Sand, Wet Seed, Residue) | POWDER with high `repose` + moisture in `aux` | wet intermediates; WET_SAND repose 8 makes it sculptable [V: official wiki — wet sand holds shape] |
| wisp (Snow, Amethelis) | POWDER or GAS + FLAG_WISP | "drift side-to-side while falling" [V: official wiki] |

### 5.2.4 Property → reader matrix (and dead weight)

Every property column, its storage, units, and the systems that actually READ it. Anything with reader "—" is dead weight: it exists because falling-sand folklore says it should, and must be cut or wired in before shipping.

| property | store | units | read by | status |
|---|---|---|---|---|
| `class` | Uint8 | enum | movement §5.3, mining §5.14, rigid §5.7, persistence §5.13 | live |
| `flags` | Uint8 | bitset | movement, heat §5.6, water §5.4, rendering §5.11 | live |
| `density` | Float32 | kg/m³ | movement §5.3 (P_swap), particles D9 (mass on reinsertion) | live; unread for IMMOVABLE/MACHINE except when converted to debris |
| `viscosity` | Uint8 | P_skip/255 per tick | movement §5.3 (liquids only) | live |
| `dispersion` | Uint8 | cells/tick lateral budget | movement §5.3 (liquids+gases) | live |
| `repose` | Uint8 | min height drop (cells) before diagonal slip | movement §5.3 (powders) | live |
| `hardness` | Uint8 | dig-ticks at tool power 1; 255 = unminable | mining/tools §5.14, digger drones §5.8 | live |
| `ignitionT` | Uint8 | K/8 (0 = non-flammable) | heat §5.6, reactions §5.5 | live |
| `burnRate` | Uint8 | P/255 per tick fuel-consume while burning | reactions §5.5 | live |
| `conductivity` | Uint8 | /255 multiplier on AMBIENT_RELAX | heat §5.6 (D8 relaxation) | live |
| `heatCap` | Uint8 | relative, water=255 | — | **DEAD** under D8 (relaxation is conductivity-only). Keep only if §5.6 expensive tier adopts energy-conserving exchange; else cut |
| `hotT`,`hotMat` | Uint8×2 | K/8, matId | heat §5.6 (phase up-transition, aux latent counter D8) | live |
| `coldT`,`coldMat` | Uint8×2 | K/8, matId | heat §5.6 (phase down-transition) | live |
| `satCap` | Uint8 | moisture units (1/16 cell) | water cycle §5.4 (wicking, drying, mass ledger D11) | live |
| `corrodeRes` | Uint8 | /255 survival weight vs ACID | reactions §5.5 | live (T1 only; dead in a build without ACID) |
| `color` | Uint32 | 0xAARRGGBB | rendering §5.11 palette texture | live |
| `jitterAmp` | Uint8 | ±channel units across variant 0–15 | rendering §5.11 (D12) | live |
| `emissive` | Uint8 | glow strength /255 | rendering §5.11 WebGL2 path only; Canvas2D fallback ignores | half-dead by design; keep (degraded path documented) |

Friction is deliberately NOT a separate column: `repose` (powders) and `viscosity` (liquids) are the only friction-like quantities any system reads; a distinct friction table was prototyped and had zero readers — pre-cut [S].

Melting/boiling/freezing points are not three columns; they are the two directed transitions (`hotT/hotMat`, `coldT/coldMat`). One material = max one up- and one down-transition; chains (ICE→WATER→STEAM) emerge from following the graph. This removes the classic dead columns ("boiling point of stone").

### 5.2.5 Property storage layout

SoA, indexed by matId (cell word bits 0–7, §5.1), fixed length 256 (D2). Built at load from one JSON block (same hot-reload mechanism as the reaction table, D13); read-only after compile; copied to every worker at init (6.5 KiB — no SAB needed, no false sharing).

```js
const MAT = {
  class:        new Uint8Array(256),   // 256 B
  flags:        new Uint8Array(256),   // 256 B
  density:      new Float32Array(256), // 1024 B
  viscosity:    new Uint8Array(256),   // 256 B
  dispersion:   new Uint8Array(256),   // 256 B
  repose:       new Uint8Array(256),   // 256 B
  hardness:     new Uint8Array(256),   // 256 B
  ignitionT:    new Uint8Array(256),   // 256 B
  burnRate:     new Uint8Array(256),   // 256 B
  conductivity: new Uint8Array(256),   // 256 B
  heatCap:      new Uint8Array(256),   // 256 B  (DEAD — cut unless §5.6 tier-2)
  hotT:         new Uint8Array(256),   // 256 B
  hotMat:       new Uint8Array(256),   // 256 B
  coldT:        new Uint8Array(256),   // 256 B
  coldMat:      new Uint8Array(256),   // 256 B
  satCap:       new Uint8Array(256),   // 256 B
  corrodeRes:   new Uint8Array(256),   // 256 B
  jitterAmp:    new Uint8Array(256),   // 256 B
  emissive:     new Uint8Array(256),   // 256 B
  color:        new Uint32Array(256),  // 1024 B
};
// 18 × 256 B (Uint8) + 2 × 1024 B = MAT_TABLE_BYTES = 6656 B ≈ 6.5 KiB [I: arithmetic]
// Entire table set fits in L1d alongside the hot grid window — property reads are
// effectively free next to the grid-word load itself.
```

Hot-loop access pattern (§5.3 inner loop):

```js
const w = grid[i];
const m = w & 0xFF;                       // matId
const cls = MAT.class[m];
if (cls === EMPTY || cls >= RIGID) continue;   // static early-out
// POWDER/LIQUID/GAS paths read density/repose/dispersion/viscosity as needed
```

MatIds 30–39 are the reserved T3 extension band (allocation table §5.9.2: BURNT_SLAG=30 … LIQUID_GOLD=39) — §6.2-style property rows compiled per target build; all-zero EMPTY rows in builds without the band. Unused matIds 40–239 have `class = EMPTY`, all-zero rows. The corruption assert (§6.10) fires on any matId outside the compiled table's registered set, not on a hardcoded range.

## 5.3 Movement rules

The shipped game's exact neighbor rules are unknowable without decompiling per-particle update functions; the demo bundle proves a two-tier scheme (static cell matrix + free particles with continuous velocities, `gravity 0.06 cells/tick²`, `upflow −0.36 cells/tick` [V: demo bundle]) rather than a pure-CA mover. Everything below is our [S] grid-CA design, tuned to reproduce the observed behaviors ([V] anchors: wiki taxonomy solid/liquid/gas/slushy/wisp, steam/condense timings, density-driven separation) on the §2 cell word under the D3 sweep.

### 5.3.0 Class dispatch, write discipline, budgets

Movement dispatch is a compile-time DERIVED VIEW of §5.2.2's canonical (class, flags) taxonomy — §5.2.2 owns it; `CLASS[matId]` (u8) is built when the material table compiles by lowering class+flags to a dispatch code: CL_STATIC ≡ {IMMOVABLE, RIGID, ALIVE, MACHINE} for movement purposes (RIGID detachment is §5.7's, ALIVE growth is §5.5's — neither moves in the sweep); CL_WISP = POWDER + WISP flag; CL_EPHEM = GAS + EPHEMERAL where §5.5 owns spread (FIRE); SMOKE keeps CL_GAS dispatch, its EPHEMERAL decay riding stepGas.

| dispatch code | lowered from (§5.2.2) | members (§3 IDs) | mover? |
|---|---|---|---|
| CL_STATIC | IMMOVABLE + RIGID + ALIVE + MACHINE | BEDROCK, STONE, DIRT (demotes to CL_POWDER when undermined, §5.2.2 footnote), ORE_VEIN, SCORIA, FLUXITE (IMMOVABLE terrain, §6.2.1) · ICE, GLASS, WOOD (RIGID, §5.7) · FUNGUS, germinated SEED (ALIVE, §5.5) · MACHINE band 240–255 | no |
| CL_POWDER | POWDER, no WISP flag | SAND, WET_SAND (slushy: high REPOSE), GRAVEL, ORE_POWDER, GOLD_DUST, SLAG, COAL, ASH, SEED (+ undermined DIRT) | yes |
| CL_WISP | POWDER + WISP flag | SNOW, SPORE | yes (powder + drift) |
| CL_LIQUID | LIQUID | WATER, OIL, ACID, LAVA | yes |
| CL_GAS | GAS (EPHEM life decay in stepGas) | STEAM, SMOKE, CLOUD | yes |
| CL_EPHEM | GAS + EPHEMERAL, §5.5-owned | FIRE (life-driven, §5.5 owns its spread) | partial |
| — | EMPTY | AIR (matId 0): free space, fast-path skip | no |

Shared field helpers on the §2 word (all pseudocode below uses these):

```js
// §2 cell word accessors. tickBit = tick & 1 (D3).
const M    = w => w & 0xFF;
const AUX  = w => (w >>> 12) & 0xF;
const VEL  = w => (w >>> 24) & 0x7;
const PAR  = w => (w >>> 27) & 1;
const LIFE = w => (w >>> 28) & 0xF;
const WITH_VEL  = (w, v) => (w & ~(7 << 24)) | (v << 24);
const WITH_PAR  =  w     => (w & ~(1 << 27)) | (tickBit << 27);

// The ONLY mutation primitive. Stamps parity, marks dirty/wakes (§5.12).
function put(i, w) { grid[i] = WITH_PAR(w); wake(i); }         // wake() contract in 5.3.6c
```

**Write discipline (D3-consistent, load-bearing):**
1. A cell is visited once per sweep; visit is skipped when `PAR(w) === tickBit` (already moved/written this tick).
2. Every mutation goes through `put()` → stamps parity. A cell written *into* mid-sweep (a mover landing ahead of the scan, a displaced fluid) is therefore skipped when the scan reaches it. No clearing pass exists; the stamp IS the flag (D3).
3. A cell that attempts to move and fails is **not rewritten** — no parity stamp, no dirty mark. Settledness is emergent (no writes → chunk sleep counter runs, §5.12). Exception: field-only bumps (impact `vel` transfer, 5.3.2) write the field **without** touching parity, so the recipient still gets its own turn.
4. Per-cell per-tick displacement ≤ **MAX_MOVE = 8** (D3): fall chain ≤ `1+vel` ≤ 8 ✓; lateral disperse ≤ `DISPERSION_*` ≤ 5 ✓; a cell does vertical motion **or** lateral dispersion in one tick, never both [S: simplifies the budget proof for D4 halos; observable if wrong: liquids feel "sticky" rounding corners — acceptable, spreads next tick].

**Sweep body** (single-thread whole-world, or one D4 chunk job with `x0..x1, y0..y1` = chunk rect):

```js
for (let y = y1; y >= y0; y--) {                    // bottom-up (D3)
  const ltr = (tick & 1) === 0;                     // alternate horizontal dir (D3)
  for (let k = 0; k <= x1 - x0; k++) {
    const x = ltr ? x0 + k : x1 - k;
    const i = y * W + x, w = grid[i];
    if ((w & 0xFF) === 0) continue;                 // AIR fast path
    if (PAR(w) === tickBit) continue;               // updated this tick (D3)
    switch (CLASS[M(w)]) {
      case CL_POWDER: stepPowder(i, w); break;
      case CL_WISP:   stepWisp(i, w);   break;
      case CL_LIQUID: stepLiquid(i, w); break;
      case CL_GAS:    stepGas(i, w);    break;      // same sweep; parity prevents double-move (D3)
      case CL_EPHEM:  stepEphemeral(i, w); break;   // §5.5
      // CL_STATIC: falls through — reactions/heat only (§5.5, §5.6)
    }
  }
}
```

All stochastic branches use the D6 keyed RNG, `rnd(x, y, stream)` ∈ [0,1) = `mix32(SEED ^ lowbias32(x*0x9E3779B1 ^ y*0x85EBCA77 ^ tick*0xC2B2AE3D ^ stream)) / 2³²`. Stream IDs used in this section (registered in the ONE §5.1.7 registry; ids are save-compat surface): `STREAM_TIEBREAK=13, STREAM_SWAP=14, STREAM_GRAV=15, STREAM_GAS=16, STREAM_LIFE=17, STREAM_WISP=18, STREAM_JITTER=19`. Keying on the **destination** coordinate for swaps and the **mover** coordinate for direction picks keeps results independent of sweep direction.

### 5.3.1 Displacement by density — the one P_swap rule

Constitution §3: a falling/moving cell entering an occupied cell swaps iff the occupant is a **fluid** (liquid or gas) and

```
P_swap = clamp((ρ_mover − ρ_occupant) / RHO_SCALE, 0, 1),   RHO_SCALE = 2000  (§3 [S])
```

**AIR is exempt**: moving into matId 0 is unconditional [I: engineering necessity — AIR ρ=1 would give sand P_swap≈0.8 into empty space, making everything stutter-fall 20% slow; AIR models vacancy, not a displaceable fluid]. `P_swap` governs only occupied-fluid displacement. Solids/powders/machines are never displaced by movement (only by reactions §5.5, tools §5.14, explosions D9).

```js
// Try to move word wSrc from src into dst. True ⇒ wSrc now at dst.
function tryMoveInto(src, dst, wSrc) {
  const wDst = grid[dst], mDst = M(wDst);
  if (mDst === 0) { put(dst, wSrc); put(src, AIR_WORD); return true; }   // vacancy
  const cd = CLASS[mDst];
  if (cd !== CL_LIQUID && cd !== CL_GAS) return false;                   // never displace solids
  const dRho = RHO[M(wSrc)] - RHO[mDst];
  if (dRho <= 0) return false;                                           // buoyant block
  if (rnd(X(dst), Y(dst), STREAM_SWAP) >= dRho / RHO_SCALE) return false; // stochastic settling
  put(dst, WITH_VEL(wSrc, Math.min(VEL(wSrc), DRAG_CAP[mDst])));         // fluid drag, 5.3.2
  put(src, wDst);                                                        // occupant takes vacated cell
  return true;                                                           // both cells parity-stamped
}
```

The displaced occupant's turn is consumed (parity stamp on `src`) — it moved involuntarily this tick; without the stamp, a lateral sweep could re-visit it and re-swap, producing same-tick oscillation.

One rule, all the observed behaviors [V-anchored: "heavy gold sinks, light residue floats" — JP guide + wiki]:

| mover → medium | Δρ (§3) | P_swap/tick | mean ticks per cell | emergent read |
|---|---|---|---|---|
| SAND → WATER | 600 | 0.30 | 3.3 | sand rains through water, visibly settling |
| GOLD_DUST → WATER | 18300 | 1.0 (clamped) | 1 | gold plummets — separation basis (§5.8) |
| SLAG → WATER | 1500 | 0.75 | 1.3 | slag sinks faster than sand |
| GRAVEL → WATER | 800 | 0.40 | 2.5 | — |
| OIL → WATER | −100 | 0 | ∞ | oil never enters water downward → floats |
| WATER → OIL | 100 | 0.05 | 20 | water drizzles slowly down through oil; oil ends on top |
| SNOW, SEED → WATER | <0 | 0 | ∞ | float; ICE is RIGID — static in the CA, buoyant only as a §5.7 detached body (§5.4.9) |
| WATER → STEAM | 999.4 | 0.50 | 2 | rain falls through steam plumes |

Sand-sinks and oil-floats are the same branch: sign of Δρ. The *stochastic* part (not instant sorting) is what makes shaker-style agitation separation work — repeated randomized swap trials sort a mixed column over seconds, not one tick (§5.8; RHO_SCALE falsifier per §3).

**Density-inversion wakefulness**: a resting denser-cell-above-lighter-fluid only re-tests `P_swap` when visited, so an unresolved inversion must keep its chunk awake: any *failed* swap where `dRho > 0` counts as activity (bumps the chunk's active counter without writing the cell) [I: otherwise a sand layer over water freezes mid-sink when the chunk sleeps; observable: pause-then-resume stratification glitch]. Cost bounded: inversions resolve, then the chunk sleeps (§5.12).

### 5.3.2 Momentum — `vel` counter semantics

Grid `vel` (3 bits, §2) is a **falling-momentum counter**: current fall speed in cells/tick, so a cell attempts `1 + vel` downward steps per tick, hard-capped by MAX_MOVE=8 (`1+7=8` — the field width is chosen to saturate exactly at the D3 clamp [I]). Grid stores no 2D velocity; anything needing a real vector leaves the grid as a particle (D9).

- **Acceleration**: a cell that completed its full fall budget this tick (unobstructed freefall) gains `+1 vel` with `p = GRAVITY = 0.06` [V: demo bundle, adopted §4] via `rnd(x,y,STREAM_GRAV)` — stochastic integration of 0.06 cells/tick², E[time to vel 7] ≈ 117 ticks ≈ 2 s of freefall.
- **Terminal velocity**: `vel ≤ 7` by field width (≈ 8 cells/tick ≈ 480 cells/s). Per-material caps go in §6.2 (`VEL_CAP[m]`, default 7; WISP cap 1, see 5.3.3).
- **Drag**: entering a liquid clamps `vel` to `DRAG_CAP[liquid] = VEL_DRAG_LIQUID = 1` [S: range 0–2; too high → powder columns punch through ponds without settling — observable: no splash-and-drift when dumping sand into water]. `DRAG_CAP[gas] = 7` (no drag).
- **Impact transfer (the liquefaction rule)**: when a fall is blocked with residual speed `v = VEL(w) ≥ IMPACT_LIQUEFY_VEL = 2` [S: range 1–4; falsifier: single grains dropped from ~30 cells should visibly crater a settled pile; at 1, walking powder churns constantly; at 4, piles feel cemented], momentum spreads to the 5 support-adjacent cells:

```js
function impact(i, v) {                       // mover at i, fall just blocked at speed v
  if (v < IMPACT_LIQUEFY_VEL) return;
  const half = Math.min(7, v >> 1);
  for (const j of [i - 1, i + 1, i + W, i + W - 1, i + W + 1]) {   // L, R, below, diag-below
    const wj = grid[j];
    if (CLASS[M(wj)] === CL_POWDER && VEL(wj) < half) {
      grid[j] = WITH_VEL(wj, half);           // field-only write: parity untouched (5.3.0 rule 3)
      wake(j);                                // recipient keeps its own turn this tick
    }
  }
}
```

A powder cell with `vel > 0` while supported is **liquefied**: it runs its repose check with effective REPOSE = 1 (slips like gravel) and decays `vel −1` per tick it fails to move (5.3.3). This is the whole impact model: momentum in → temporary fluidization → crater rims, landslide chains (each slipping cell re-impacts downslope), and shaker agitation (§5.8 injects `vel` the same way). Writes reach ≤ 1 cell — inside the D4 halo bound. High-speed impact into liquid additionally ejects droplet particles (threshold and counts owned by §5.14 / D9).

### 5.3.3 Powder

Order per visit: fall chain → impact → repose slip. Stacking is implicit: `tryMoveInto` fails on solids/powders, and Δρ ≤ 0 blocks sinking into denser/equal fluids.

```js
function stepPowder(i, w) {
  // 1) FALL CHAIN: 1+vel attempts straight down, chained swaps (≤ MAX_MOVE)
  const attempts = 1 + VEL(w);
  let fell = 0, cur = i;
  while (fell < attempts && Y(cur) + 1 < H) {
    if (!tryMoveInto(cur, cur + W, grid[cur])) break;   // re-read: drag may have edited vel
    cur += W; fell++;
  }
  if (fell === attempts) {                              // full budget → still in freefall
    if (rnd(X(cur), Y(cur), STREAM_GRAV) < GRAVITY)     // accelerate (5.3.2)
      grid[cur] = WITH_VEL(grid[cur], Math.min(VEL_CAP[M(w)], VEL(grid[cur]) + 1));
    return;
  }
  if (fell > 0) { impact(cur, VEL(grid[cur])); return; }  // landed after moving; slip next tick

  // 2) blocked in place: impact residue?
  const v = VEL(w);
  if (v >= IMPACT_LIQUEFY_VEL) impact(i, v);
  const repose = v > 0 ? 1 : REPOSE[M(w)];              // liquefied ⇒ slips like gravel

  // 3) REPOSE SLIP: down-diagonal, keyed random tiebreak (D6)
  const dl = canSlip(i, -1, repose, w), dr = canSlip(i, +1, repose, w);
  let dx = 0;
  if (dl && dr) dx = rnd(X(i), Y(i), STREAM_TIEBREAK) < 0.5 ? -1 : +1;
  else if (dl) dx = -1; else if (dr) dx = +1;
  if (dx !== 0) { tryMoveInto(i, i + W + dx, w); return; }

  // 4) settled: decay liquefaction; otherwise NO WRITE (lets chunk sleep)
  if (v > 0) { grid[i] = WITH_VEL(w, v - 1); wake(i); }
}

// Slip legal iff side open (pinch rule 5.3.6a), diag open, and the drop under the
// side column exceeds the repose step height.
function canSlip(i, dx, repose, w) {
  const side = i + dx, diag = i + W + dx;
  if (!passableFor(w, side) || !passableFor(w, diag)) return false;
  let d = 1;                                            // diag itself is 1 cell of drop
  while (d <= Math.min(repose, MAX_MOVE - 1) && passableFor(w, diag + d * W)) d++;   // depth scan clamped: deepest read ≤ MAX_MOVE rows (D5 halo bound, 5.3.6e)
  return d > repose;                                    // stable step ≤ REPOSE cells
}
// passableFor(w, j): M(grid[j])===0, or fluid with RHO < RHO[M(w)] (i.e. tryMoveInto could succeed)
```

**Angle of repose.** `REPOSE_m` = maximum stable step height in cells (rise per 1 cell of run) before slip — the §4 value ordering (WET_SAND 8 > SAND 2 > GRAVEL 1) forces the rise-per-run reading [I]. Resulting stable slopes: GRAVEL 1:1 = 45°, SAND 2:1 ≈ 63°, WET_SAND 8:1 ≈ 83° — wet sand holds sandcastle cliffs [V-anchored: wet sand is the game's slushy stable builder]. The depth scan is clamped to MAX_MOVE−1 rows (a repose-8 WET_SAND treats an exactly-8-deep drop as stable — indistinguishable in play), so its deepest read is ≤ MAX_MOVE rows and never leaves the D4 phase-isolation region or the D5 exchanged halo. Because a settled cell that fails its slip test writes nothing, a finished pile is zero-cost and its chunk sleeps (§5.12); only impact `vel` injection (rule above) or a neighbor's departure (wake contract, 5.3.6c) re-animates it.

**Wisp variant** (SNOW, SPORE — "drift side-to-side while falling" [V: official wiki]):

```js
function stepWisp(i, w) {
  // vel capped at VEL_CAP=1: wisps never accelerate.
  if (rnd(X(i), Y(i), STREAM_WISP) < WISP_DRIFT_P) {          // drift step
    const dx = rnd(X(i), Y(i), STREAM_TIEBREAK) < 0.5 ? -1 : +1;
    if (passableFor(w, i + dx) && tryMoveInto(i, i + W + dx, w)) return;  // diag-down drift
  }
  stepPowder(i, w);                                            // else plain powder fall
}
```

`WISP_DRIFT_P = 0.5` [S: range 0.2–0.8; falsifier: snowfall should land in a spread ≈ fall-height/2 cells wide; 0 degenerates to sand-like columns]. Low ρ (SNOW 300, SPORE 200, §3) makes wisps float on every liquid via 5.3.1 unchanged.

### 5.3.4 Liquid

**Why naive spread produces the flat-sheet artifact.** The textbook rule — "each tick pick L or R with p=0.5, move up to N cells that way" — has three compounding failures: (1) every surface cell moves (or coin-flips) every tick, so surface cells never satisfy any quiet test → chunks containing any liquid surface never sleep, destroying the §5.12 budget; (2) with dispersion N the surface performs an N-step random walk at 60 Hz — a poured blob relaxes to a perfectly level 1-px film almost instantly (variance grows N² per tick), so liquids read as sheets with no wave propagation, no directional current, no pooling dynamics; (3) cells that reached equilibrium keep oscillating L/R forever — a standing pool's surface shimmers at 60 Hz (alternating variant/lighting per cell) and generates permanent dirty rects. The artifact is not cosmetic; it is a performance and determinism defect.

**The fix (adopted): persistent flow-direction bit + dispersion raycast.** Each liquid cell remembers its horizontal flow direction and keeps it until obstructed; lateral motion is a single raycast of ≤ `DISPERSION_m` cells in that direction, preferring the first cell with a hole beneath it. Direction flips only on obstruction; two consecutive blocked directions ⇒ settled, no write, chunk may sleep. Fronts advance coherently (streams, not sheets), equilibrium is reached and then *left alone*.

**Storage — decision**: bit 11 of the cell word is the first-class **`flowDir` field** for LIQUID/GAS-class cells (`FLOW_DIR_BIT = 11` [S]; SH_FLOW/M_FLOW, table §6.1): 0 = left, 1 = right. Fluid classes therefore carry a 3-bit `variant` (bits 8–10); all other classes keep 4 variant bits. Rejected alternative — stealing an `aux` bit — because `aux` is fully claimed for liquids as dissolved-cargo (§2; §5.4 moisture chemistry, §5.5 solutes) and halving cargo resolution engine-wide costs real mechanics. Liquid `variant` is by contrast visually near-free: D12 derives liquid surface texture from position-hash jitter over a flat palette, so dropping fluid variants 16→8 is invisible [S; falsifier: A/B screenshot diff of a large pool shows banding]. D15 never persists `flowDir` — it is zeroed at save AND at load (§5.13.2, §6.10 I7 — keeps round-trips byte-exact), so flow direction resets to "left" on load; one-tick re-equilibration, accepted.

```js
const FLOW = w => (w >>> FLOW_DIR_BIT) & 1;                    // 0=left, 1=right
const WITH_FLOW = (w, f) => (w & ~(1 << FLOW_DIR_BIT)) | (f << FLOW_DIR_BIT);

function stepLiquid(i, w) {
  // 0) VISCOUS SKIP — the §5.2.4/§6.2.1 visc column, read here (its only reader):
  if (rnd(X(i), Y(i), STREAM_MOVE) < VISC[M(w)] / 255) return;   // no write — settled-equivalent this tick (LAVA 230/255 ≈ 90% skip)
  // 1) FALL CHAIN — identical to powder steps 1–2 (shared code path, incl. GRAVITY
  //    accel and P_swap through lighter fluids). If it fell at all: return (no lateral
  //    same tick, 5.3.0 rule 4).
  if (fallChain(i, w)) return;

  // 2) DOWN-DIAGONAL — like powder but repose fixed at 1 (liquids hold no slope),
  //    keyed tiebreak on first descent, thereafter prefer FLOW dir for coherence:
  if (tryDiag(i, w)) return;

  // 3) LATERAL DISPERSION RAYCAST
  let dir = FLOW(w) ? +1 : -1;
  for (let attempt = 0; attempt < 2; attempt++) {              // current dir, then flipped
    const target = castRay(i, dir, DISPERSION[M(w)], w);
    if (target !== 0) {
      // move ≤ DISPERSION cells in one jump; ray traversed AIR only, so no tunneling
      put(i + dir * target, WITH_FLOW(w, dir > 0 ? 1 : 0));
      put(i, AIR_WORD);
      return;
    }
    dir = -dir;                                                 // obstructed: flip and retry once
  }
  // 4) both directions blocked, supported below ⇒ SETTLED: no write, chunk may sleep.
  //    (If dir flipped vs stored bit and we settled, do NOT write just to store the
  //     flip — a settled cell's flow bit is meaningless until it moves again.)
}

// Scan k=1..budget through AIR cells in direction dir. Returns distance to commit to,
// or 0 if the very first cell is blocked.
function castRay(i, dir, budget, w) {
  let farthest = 0;
  for (let k = 1; k <= budget; k++) {
    const j = i + dir * k, mj = M(grid[j]);
    if (mj === 0) {
      farthest = k;
      if (passableFor(w, j + W)) return k;      // hole beneath → commit here, fall next tick
    } else if (CLASS[mj] === CL_GAS) {
      farthest = k;                             // may end on gas (swap at commit); keep scanning
    } else break;                               // liquid/solid/powder wall: stop
  }
  return farthest;                              // 0 ⇒ immediately blocked
}
```

Ray semantics: traversal is through AIR (and gas) **only** — a liquid slides along its own free surface; it never teleports through its own body or another liquid (interior leveling happens via fall + diagonal at each free surface, U-tubes equalize over seconds, not instantly — matches the "no pressure model" tier; hydrostatic upgrade lives in §5.4). Committing onto a gas cell uses `tryMoveInto`'s swap so the gas takes the vacated cell. Budgets: `DISPERSION_WATER=5, DISPERSION_OIL=3, DISPERSION_LAVA=1` (§4) — lava's budget 1 plus the visc-230 skip gate (step 0) and its high ρ give the observed creeping tongue. Max lateral displacement 5 < MAX_MOVE ✓.

Result vs naive: a poured stream keeps direction and hugs the leading edge (front advances DISPERSION cells/tick); a wave reflecting off a wall flips direction wall-first, propagating a coherent bounce; a full basin goes write-silent within ~2 ticks of the last inflow. Determinism is unaffected — direction is state, tiebreaks are keyed (D6).

### 5.3.5 Gas

Buoyancy is density-relative but cannot reuse `P_swap` upward (Δρ between gases ≈ 0.1–0.5 → probabilities ~1e-4 through RHO_SCALE). Instead the game-verified rise rate is used directly: `P_RISE_GAS = 0.36` [I: = |UPFLOW| = 0.36 cells/tick [V: demo bundle], reinterpreted as per-tick rise probability — same mean vertical speed].

```js
function stepGas(i, w) {
  // 1) LIFE / DISSIPATION (life nibble, §2): ticks ONLY when trapped (see below).
  // 2) BUOYANT RISE: up-cell must be strictly less dense — rises through denser gas,
  //    AIR 1 > CLOUD 0.7 > STEAM 0.6 (§6.2), and (rarely) liquids via P_swap-inverse.
  const up = i - W, wUp = grid[up];
  const canRise = j => {
    const mj = M(grid[j]);
    return (mj === 0 || CLASS[mj] === CL_GAS || CLASS[mj] === CL_LIQUID)
        && RHO[mj] > RHO[M(w)];                       // strictly denser above ⇒ buoyant
  };
  if (canRise(up) && rnd(X(i), Y(i), STREAM_GAS) < P_RISE_GAS) {
    swapCells(i, up); return;                         // put() both, parity-stamped
  }
  // 3) DIAGONAL-UP, keyed tiebreak, same pinch rule as powder (mirrored):
  const dl = canRise(up - 1) && passableGas(i - 1), dr = canRise(up + 1) && passableGas(i + 1);
  if (dl || dr) {
    const dx = (dl && dr) ? (rnd(X(i), Y(i), STREAM_TIEBREAK) < 0.5 ? -1 : 1) : (dl ? -1 : 1);
    if (rnd(X(i), Y(i), STREAM_GAS) < P_RISE_GAS) { swapCells(i, up + dx); return; }
    return;                                           // buoyant but skipped this tick: no write
  }
  // 4) CEILING: lateral crawl — persistent flowDir field (bit 11, shared LIQUID/GAS field §6.1),
  //    raycast budget DISPERSION_GAS, hunting a cell whose UP-cell is risable
  //    (inverse of the liquid hole-seek). Flip on obstruction, one retry, else trapped.
  if (ceilingCrawl(i, w)) return;                      // mirror of castRay with j−W test
  // 5) TRAPPED: random 1-cell jitter keeps plumes billowing…
  if (rnd(X(i), Y(i), STREAM_JITTER) < P_GAS_JITTER) { tryJitterLR(i, w); }
  // …and life decays: p = P_GAS_LIFE per trapped tick; life 0 ⇒ terminal transform
  if (rnd(X(i), Y(i), STREAM_LIFE) < P_GAS_LIFE) {
    const l = LIFE(w);
    if (l === 0) { terminalGasTransform(i, w); }       // life0 terminals per §6.3: STEAM→WATER (steam_trapped), SMOKE→AIR (smoke_die)
    else put(i, (w & ~(0xF << 28)) | ((l - 1) << 28));
  }
}
```

- **Ceiling behavior**: steam pools under ceilings and spreads laterally [V: official wiki]. The crawl raycast (budget = the per-material `disp` column, §6.2.1 — STEAM 4, SMOKE 3, CLOUD 2, FIRE 2; DISPERSION_GAS = 4 [S: range 2–8] is the ceiling cap, §6.7.2) moves toward the nearest escape; the persistent flow bit prevents the same L/R shimmer artifact as liquids (5.3.4 argument applies verbatim, inverted).
- **Dissipation timing**: life starts at 15; decrement probability `P_GAS_LIFE = 1/120 ≈ 0.0083` per *trapped* tick [I: 15 steps / (CONDENSE_TRAPPED_S × TICK_HZ) = 15/1800 — derived so mean trapped lifetime = 30 s, matching the verified condensation rule [V: official wiki, §4 CONDENSE_TRAPPED_S]]. Life only ticks when rise+crawl both failed; free-rising steam lives until the cloud layer (§5.4). No reset on successful rise [S: forgiving brief obstructions would need a reset; falsifier: steam under a 1-cell lip condensing far slower than 30 s].
- **Density layering falls out**: SMOKE 0.5 rises through STEAM 0.6 (Δρ > 0 for the smoke) but not vice versa → smoke strata sit above steam under a shared ceiling — same single rule as sand/water, mirrored.
- Buoyant rise through a **liquid** (bubble escape from submerged steam) uses the same `canRise` branch: WATER ρ1000 above STEAM → rises with p 0.36, displaced water takes the vacated cell — bubbles for free.

### 5.3.6 Edge cases

**(a) Diagonal pinch.** Two solids touching only at a corner — e.g. blocker at `(x−1, y)` and `(x, y+1)`, gap at `(x−1, y+1)`:

```
 S P        S = solid, P = powder/liquid mover, . = open
 . S        may P slip to the .?  →  NO
```

Decision: **diagonal moves require the orthogonal side cell to be passable too** (`canSlip` checks `side` before `diag`; gas mirrors with the side cell at `i±1`). Grains, liquids, and gases do **not** pass through corner-touching solids [S policy; range: allow/deny; observable: an hourglass with a diagonal-corner neck either flows or jams — test in-game]. Rationale: 1-px diagonal walls are player-built containment (tanks, hoppers, §5.8 machine frames); corner leakage reads as a bug and makes checkerboard bedrock porous. Consequence: any 8-connected solid chain is a perfect seal for all mover classes — a property §5.7 (rigid outlines) and §5.15 (leak audits) rely on.

**(b) Cell claimed twice in one sweep — parity resolution.** Within one thread the sweep is sequential and in-place: the first mover to claim a destination writes it; any later mover re-reads the grid and sees it occupied — there is no claim conflict by construction (D3). The parity stamp closes the remaining holes: (i) a cell that *moved against the sweep* (gas rising into unswept rows, lateral moves ahead of the scan) carries `parity == tickBit` and is skipped on arrival — one move per cell per tick; (ii) a *displaced* occupant (5.3.1) is stamped at its new position so it can't also run its own step; (iii) cells moving *with* the sweep land in already-visited territory and are never revisited regardless — the stamp is then redundant but harmless. Across threads: D4 phases keep concurrently-updated chunks ≥ CHUNK−MAX_MOVE apart, so no two threads can reach the same destination cell in a phase; D5 seam columns are serialized by alternating-tick ownership (§5.12). Field-only writes (impact `vel`, 5.3.2) deliberately skip the stamp so recipients keep their turn.

**(c) Moving into a sleeping chunk — the wake contract.** `put()` is the single funnel: every write calls `wake(i)`, which (i) marks the containing chunk awake and expands its dirty rect, and (ii) if `i` lies within `WAKE_MARGIN = 1` cell of a chunk edge [I: a neighbor's rules read at most 1 cell across the border before it is itself woken by subsequent motion], wakes the adjacent chunk(s) too — so a pile whose supporting cell just left, sitting in a chunk that skipped this tick, is visited next tick. Sleeping chunks are skipped wholesale (§5.12); therefore *writes are the only wake channel*, and every rule above that mutates state already routes through `put()`/`wake()` — including impact field-bumps and displaced-fluid placement. A mover may enter a sleeping chunk mid-fall-chain freely: the destination write wakes it; MAX_MOVE ≤ CHUNK/2 guarantees the chain cannot cross a whole sleeping chunk unseen (D1, D3). Counters and sleep threshold (`SLEEP_TICKS`) are owned by §5.12.

**(d) World border.** Out-of-bounds reads resolve as BEDROCK (immovable, ρ ∞) [S]; the bottom row therefore supports everything; gas reaching the top row holds (ceiling-crawls) unless §5.4's cloud-layer exchange or the OCEAN boundary reservoir (§5.4) claims it. No mover is ever deleted by the border — mass closure per D11.

**(e) Budget audit (D4 halo proof obligation).** Per tick per cell, worst cases: powder/liquid fall chain 8 (= MAX_MOVE); liquid lateral 5; gas rise 1 + crawl 4; slip 1; impact writes reach 1 past the landing cell (a fall that used its full budget returns without impact, so fall-plus-impact ≤ 8); repose scan reads clamped ≤ 8 rows (5.3.3). All reads/writes ≤ MAX_MOVE = 8 cells from the visited cell ≤ the D5 halo width and ≪ CHUNK/2 = 32 — within the D4 phase-isolation guarantee.

## 5.4 Water cycle

### 5.4.0 Ground truth vs design

Verifiable game behavior (existence claims, all `[V]`): ice melts to water when heated; water boils to steam which rises; steam that reaches the sky comes back down as rain [V: Steam page]. Steam that cannot rise condenses after 30 s and falls as rain; steam pools at ceilings and spreads laterally [V: official wiki]. Unsettled water despawns after 45 s [V: official wiki]. Sand + water → 2 wet sand ("sand absorbs surrounding water") [V: official wiki]. Snow + water → ice; snow + lava → scoria (snow consumed); burned snow → steam — called "the only renewable source of Water in the game besides duplication" [V: official wiki]. Water on lava → steam with lava not consumed (catalytic) [V: official wiki]. Underground water pockets exist as authored map content (`FogWater` blueprint regions) and a `NascentWater` generator-ish cell type exists [V: demo bundle]; pumping subsurface pools through pump→pipe→vent is a core loop, and pumps cannot move lava [V: official wiki].

The internal mechanism — whether rain comes from a cloud entity, a humidity field, or per-cell timers — is unknowable from outside: no cloud, humidity, or droplet type appears in any datamined cell/particle enum [V: demo bundle], so everything below beyond the [V] behaviors is our [S] machinery built to reproduce those observables under D11 mass closure.

Design stance: the shipped game treats ambient evaporation as a pure despawn sink and duplication as a sanctioned source (both [V] above). Our engine reproduces both as **game-parity mode** (explicitly ledgered sources/sinks) and replaces both in **closed-mass mode** (T2, constitution §8) with conserving equivalents. Every mechanism in this section is classified per D11 as (a) in-place rewrite, (b) swap, or (c) ledgered store transfer.

### 5.4.1 States, stores, units

Canonical unit: **u = 1/16 cell** of water. Every condensed or gaseous water-phase cell carries exactly 16 u; densities (§6.2) affect movement only, never mass — 1 SNOW cell = 1 ICE cell = 1 WATER cell = 16 u by definition [S: cell-count mass model; the alternative (density-weighted mass) makes every §5.5 reaction non-integer and is rejected]. All ten constitution §5 states:

| state | representation | store | u per unit | in closure eq as | notes |
|---|---|---|---|---|---|
| WATER | cell, matId 15 | grid | 16/cell | 16·N_WATER | includes RAIN- and AQUIFER-labeled cells |
| STEAM | cell, matId 19 | grid | 16/cell | 16·N_STEAM | gas class, UPFLOW rise (§5.3) |
| CLOUD | cell, matId 21 | grid | 16/cell | 16·N_CLOUD | sky-band gas; our [S] material — no game counterpart [V: demo bundle enums] |
| RAIN | **label**: falling WATER/SNOW — D9 particle carrying a water-family cell word, or grid cell with vel>0 | particle list / grid | 16/word | 16·N_wetParticles (grid part counted under its matId) | never a matId (constitution §5) |
| SNOW | cell, matId 13 | grid | 16/cell | 16·N_SNOW | powder + WISP flag (§5.2) |
| ICE | cell, matId 23 | grid | 16/cell | 16·N_ICE | rigid (§5.2); ρ 917 (§3) — buoyant only as detached body/particle (§5.4.9) |
| MOIST | bound moisture: `aux` 0–15 of POROUS cells; WET_SAND (matId 5) ≡ 16 u with `aux` freed | grid aux | aux (or 16) | Σ aux over porous non-WET_SAND + 16·N_WET_SAND | encoding below |
| HUMID | coarse vapor field, u8 per 8×8 coarse cell (D8 geometry) | `humid[]` | value in u | Σ humid[c] | HUMIDITY_MAX = 255 u ceiling |
| AQUIFER | **label**: WATER cells in a flooded connected component below the terrain skyline | — | — | (inside N_WATER) | reclassification only, never a transform |
| OCEAN | reservoir counter (Number, integer u) | `oceanU` | — | oceanU | boundary store (D11) |

Plus two non-state stores that the closure equation must include (D11): **machine/pipe buffers and item inventory** (D10: 1 water item = 1 cell = 16 u) and the **despawn/boundary sinks** (ledger lines, not stores).

MOIST encoding (binds §5.1 `aux` and §6.2 `satCap`): a porous cell holds `m` u where `m = aux` (0–15); adding the 16th unit to SAND flips matId 4 → 5 (WET_SAND), which *means* 16 u and frees `aux` for the latent-heat counter (D8). Materials without a dedicated wet matId cap at `capEff = min(satCap, 15)` — the nominal satCap 16 of DIRT/SEED (§6.2.3) is storable only as 15 u plus the drip-gather rule below; closure always counts *stored* aux, so the −1 u quantum is a capacity nuance, not a leak [I: forced by the 4-bit aux width, §5.1]. WET_SAND is the only wet matId in the canonical set; adding WET_DIRT etc. is a §6.11-listed extension.

Auxiliary planes owned by this section [S]:

| plane | type | per | WORLD_BIG size [I: arithmetic] | maintained by |
|---|---|---|---|---|
| `humid` | Uint8 | 8×8 coarse cell | 512×288 = 147,456 B | evap/condense kernels + coarse pass |
| `cloudCount` | Uint8 | coarse cell | 147 KB | rebuilt during each awake chunk's sweep (exact, no incremental drift) |
| `airFrac` | Uint8 | coarse cell | 147 KB | same rebuild; gates HUMID diffusion through terrain |
| `skyline` | Uint16 | column | 4096×2 = 8 KB | topmost solid y; O(1) update hooks on terrain edits (§5.7/§5.14) |
| `waterTop` | Uint16 | column | 8 KB | topmost WATER y of the surface pool in this column; lazily rebuilt for dirty columns |
| `oceanU` | Float64 | world | 8 B | coarse pass |

A coarse cell (8×8) lies entirely inside one 64×64 chunk (8 | 64), so under D4 every coarse cell has exactly one owning chunk and therefore one owning worker per phase — HUMID mutations from cell kernels are race-free without Atomics by construction; the serialized coarse pass (below) is the only other writer and runs between tick barriers (§6.4 order).

Tick-order placement (details §6.4; listed here because every audit argument in §5.4.10 leans on it):

1. Chunk phases (parallel, D4): cell sweep — movement plus this section's per-cell micro-kernels (phase/latent step, boil, ambient evap, absorb, wick, drip, compaction; trapped-steam condensation lives in §5.3.5's stepGas, not here). Then a per-chunk coarse sub-pass: rebuild `cloudCount`/`airFrac` for the chunk's 64 coarse cells; drain this chunk's pending water-event queue (re-validating each event).
2. Serialized coarse climate pass, every HEAT_SUBSTEP = 4 ticks (§4), on one worker between barriers: HUMID diffusion/advection (flux-limited), buoyant vapor transport, nucleation/dew triggers (enqueued as per-chunk events) plus wake pokes — including cloudCount ≥ RAIN_DENSITY decks; precipitation itself fires inside the chunk's own coarse sub-pass (§5.4.5), never from this pass, ocean exchange, sleeping-chunk slow processes (below), water-table equalization or pressure solve per tier.
3. Machine phase (§5.8): pump intake, vent emission — the only kernels that touch buffers.
4. Ledger merge at the end-of-tick barrier (D11).

Sleeping-chunk rule [S, load-bearing for T2]: settled ponds must keep evaporating and soil must keep drying while their chunks sleep. The serialized pass may mutate sleeping chunks directly (no worker contention exists between barriers): using `waterTop[x]`/`skyline[x]` it removes surface WATER cells (evaporation), decrements surface aux (soil drying), and deposits dew without waking anything — chunks are marked render-dirty only. A mutation that could destabilize the configuration (removal exposing an unsupported cell, any deposit) instead wakes the chunk. Consequence: the climate keeps cycling at coarse cost even when ~100% of the world sleeps — this is what makes 10⁶-tick T2 runs affordable. Falsifier: if profiling shows sleeping-chunk surface edits corrupting dirty rects or sleep bookkeeping, demote to wake-on-touch (costs ~2× awake fraction in rainy epochs). Under D5 the manager owns this pass but not the grid: it emits these slow-process edits as compare-guarded ops into the stripe owners' F1 inboxes (applied at tick start, render-dirty only, no wake), accepting one tick of latency — direct mutation is the D4-only fast path (§6.4.1).

### 5.4.2 Evaporation

**Surface detection.** A WATER cell is *surface* iff the cell above is AIR (`matOf(grid[i−W]) === 0`). One load + compare, and the movement kernel has usually loaded the neighbor already — marginal cost ~1 op [I]. No wider "exposure" scan at base tier: pool-edge cells do not evaporate faster (the coarse humidity gradient already differentiates open coasts from enclosed pits); the expensive tier adds a wind/fetch multiplier (§5.4.11). Sleeping-chunk surfaces are found via `waterTop[x]` in the coarse pass, not by scanning.

**Temperature dependence.** Rate doubles every EVAP_T_DOUBLE = 16 K [S: range 8–32 K; falsifier: pools beside lava should visibly shrink ~2× faster per +16 K of water temp — measure two instrumented ponds in the harness; if solar-temp ponds vanish in minutes, raise]. Implemented as a 256-entry LUT over the temp byte (no transcendentals in-kernel), storing Bernoulli thresholds in the §5.1.7 u32 form:

```
EVAP_LUT[t8] = floor( P_EVAP_BASE * 2^((t8*8 − 300)/EVAP_T_DOUBLE) * 2^32 ),  clamped at t8 ≥ 47 (376 K)
```

P_EVAP_BASE = 0.002 per surface cell per tick at 300 K, dry air (§4). At/above 376 K the deterministic boil transition (§6.2 WATER hot row) owns the cell — the LUT clamp prevents double-dipping.

**Humidity saturation throttle.** Effective probability `P = EVAP_LUT[t8] × (HUMIDITY_MAX − h) / HUMIDITY_MAX` where `h = humid[c8]` of the cell's own coarse cell. As h → 255 evaporation stops; a sealed hot room reaches vapor equilibrium instead of boiling itself dry — physically correct and the negative feedback that makes P_EVAP_BASE's absolute value non-critical (equilibrium humidity, not raw rate, is what the player sees) [I].

**Skip-when-full (mass closure, normative).** The conversion moves a whole cell = 16 u into a u8 field. If `h > HUMIDITY_MAX − 16` (h > 239) the evaporation is **skipped entirely** — never performed-then-clamped. `min(h+16, 255)` silently destroys up to 15 u per event and is the single most common conservation bug in field-coupled falling-sand code (§5.4.10 L1).

**The two implementations and which tier uses which:**

| route | mechanics | ledger | used for | tiers |
|---|---|---|---|---|
| (a) WATER cell → STEAM cell, 1:1 | in-place matId rewrite 15→19 (D11 type a), temp preserved | none needed (cell↔cell conserves by construction) | **boiling** (T ≥ 376 K, latent counter §5.4.9) and any heat-driven flash (lava contact, §5.5) | all tiers — steam must be visible; boil loop is [V: Steam page] |
| (b) WATER cell → +16 HUMID u | cell deleted, 16 u credited to own coarse cell (D11 type c) | LC_EVAP +16 | **ambient sub-boil evaporation** from surfaces, per the LUT above | medium/expensive only |

Rationale for the split: ambient evaporation via route (a) would fill the sky with visible steam cells over every pond (wrong look — the game shows no such thing [I: absence of any steam-over-ponds behavior in wiki/store materials]), keep sky chunks permanently awake (each gas cell is a mover), and cost O(cells); route (b) is invisible, O(coarse), and feeds the condensation side of the cycle. The cheap tier has **no ambient evaporation at all** — only boil — plus, in game-parity mode, the 45 s despawn:

**Despawn (game-parity sink).** Unsettled water — defined as: this cell moved this tick or has an open fall/diagonal [I: matches "does not encounter a depression to settle into" [V: official wiki]] — despawns with P_DESPAWN = 1/(DESPAWN_WATER_S × TICK_HZ) = 1/2700 ≈ 3.70e-4 per tick [I: arithmetic; exponential with mean 45 s approximating the game's stated fixed 45 s — sharpness unknown, Open Questions]. Ledgered as SNK_DESPAWN (never silent). T2 closed-mass mode either disables it (default) or redirects the 16 u to `oceanU` as a ledgered transfer — constitution §4's "replaces it with a ledgered sink" admits both; the redirect keeps the game's anti-puddle-clutter function without opening the mass balance [S].

```js
// Ambient evaporation — inside the cell sweep, WATER cell i at (x,y), word w already loaded
if (matOf(grid[i - W]) === 0) {                       // surface test (AIR above)
  const c8 = coarse(x, y), h = humid[c8];
  if (h <= HUMIDITY_MAX - 16) {                       // skip-when-full — no clamp, ever
    // (HUMIDITY_MAX - h) * EVAP_LUT[t] / HUMIDITY_MAX without division:
    const thr = Math.imul(EVAP_LUT[tempOf(w)] >>> 8, HUMIDITY_MAX - h);   // [I: 24-bit headroom]
    if (rand32(x, y, tick, STREAM_EVAP) >>> 8 < thr) {
      grid[i] = CELL_AIR;
      humid[c8] = h + 16;
      led[LC_EVAP] += 16;                             // store transfer: cells → HUMID
    }
  }
}
```

**Soil evaporation (MOIST → HUMID).** A porous cell with AIR above and m > 0 dries: same LUT × EVAP_SOIL_MULT = 0.25 [S: range 0.05–1; falsifier: beaches should stay damp for ~minutes after a flood recedes, not seconds], moving min(WICK_QUANTUM, m) = ≤4 u per event (sub-cell quanta are legal for field targets); requires `h ≤ HUMIDITY_MAX − 4` (same skip rule, room ≥ 4). WET_SAND dries stepwise: 16 u → emits 4 u, drops to SAND(aux 12) on first event [S]. Ledger LC_SOIL_EVAP.

### 5.4.3 Steam

Movement is §5.3's (GAS class, ρ 0.6, rise at UPFLOW = −0.36 cells/tick [V: demo bundle], lateral dispersion 4 §6.2); this section owns its thermodynamics and exits. Ceiling pooling + lateral spread under obstructions is emergent from gas movement and matches [V: official wiki].

**Cooling with altitude.** Per-cell temp relaxes toward the ambient field (D8) at κ_STEAM/255 × AMBIENT_RELAX = 30/255 × 0.05 ≈ 0.0059/tick (§6.2, §4). Ambient carries the lapse LAPSE = 0.5 K per 8 cells of altitude (§4) plus biome baseline (§5.6). Fresh steam at ~376 K in ~BASELINE_K = 290 K ambient (§5.6.2) loses ≈ 0.5 K/tick initially [I: arithmetic] — it crosses its condensation point 368 K (§6.2 STEAM cold row) after ~16 ticks, plus 16 latent ticks (§5.4.9): ≈ 32 ticks ≈ 12 cells of rise at |UPFLOW| [I: arithmetic]. The **condensation ceiling** is therefore ≈ skyline + 10–30 cells — steam visibly converts shortly after clearing terrain, not at the world top.

**Exit transitions (three, mutually exclusive, checked in this order):**

1. **Trapped condensation → WATER** [V: official wiki, 30 s]: owned and executed by §5.3.5's stepGas life decay — when the three upward neighbors (up, up-left, up-right) are all non-passable (solid/liquid/machine) this tick, `life` decrements at P_GAS_LIFE = 1/120 per trapped tick; 15 steps exhaust the nibble (Erlang-15, mean 1800 ticks = 30 s [I: arithmetic; already far sharper than an exponential — if in-game measurement (EXP-2) shows a hard cutoff, switch to a deterministic counter, Open Questions]), then the §6.3 steam_trapped life0 row fires (p 1.0). Product: WATER in place (in-place rewrite; it then falls = RAIN label). Also fires on **contact condensation**: T ≤ 368 K with a solid/liquid 4-neighbor (ceiling droplets, cold-wall condensers) via the latent counter — this is the [V] "steam pools then rains" loop in shafts and the T3 condenser-machine hook (§5.8).
2. **Sky condensation → CLOUD**: T ≤ 368 K (latent counter complete) AND above the skyline (`y < skyline[x] − CLOUD_BASE`). §6.2's STEAM coldMat = WATER is **specialized here** (that table's note defers the rain path to §5.4): the product is CLOUD when sky-open, WATER otherwise. CLOUD_BASE = 16 cells [S: range 0–64; falsifier: ground fog hugging every pond → raise; clouds only at world top → lower].
3. **Absorption → HUMID**: an isolated cooled wisp (≤ 1 STEAM 8-neighbor, T ≤ 368 K, not sky-open — i.e. dispersing indoors) dissolves: P_STEAM_ABSORB = 0.01/tick [S: range 0.001–0.05; falsifier: thin steam trails should fade in ~1–2 s, not linger for minutes], requires h ≤ 239 (skip-when-full), 16 u to HUMID, ledger LC_ABSORB. Keeps stray gas cells from pinning chunks awake forever — a performance transition as much as a physical one [I: engineering necessity].

Lava contact (WATER + LAVA → STEAM, lava persists [V: official wiki]) is a §5.5 reaction-table entry whose product enters this machine at state STEAM; the catalytic heat bookkeeping is §5.5/§5.6's, the water mass is conserved 16 u → 16 u here.

### 5.4.4 Humidity field and clouds

**HUMID transport (coarse pass, every HEAT_SUBSTEP = 4 ticks).** Discrete diffusion over the coarse grid with per-face conductance gated by terrain openness: flux across faces `F = HUMID_DIFF × min(airFrac_a, airFrac_b)/255 × (h_a − h_b)`, HUMID_DIFF = 0.05 per pass [S: range 0.01–0.2; falsifier: a sealed cave reaching outdoor humidity in seconds → too high; canyon air staying bone-dry beside a lake for minutes → too low]. Vertical transport is buoyancy-biased: upward flux multiplied by HUMID_BUOY = 2.0 [S: range 1–4; falsifier: clouds nucleating at pond level instead of aloft → raise] — this is what carries vapor from surfaces to the cloud deck without simulating gas cells. Expensive tier adds horizontal advection by a world wind `WIND_MAX = 0.2` coarse cells/pass, sinusoidal in time and seeded per world [S: range 0–0.5; falsifier: rain always falling straight back into its source lake → raise for weather variety]. All fluxes are **flux-limited** so no destination exceeds 255 and no source goes negative — excess stays put (the field-side analog of skip-when-full; §5.4.10 L16). The pass is serialized (one worker, fixed row-major order) so it is deterministic and race-free by construction (D6, D4).

Initialization: worldgen (§5.10) sets `humid = HUMID_INIT = 64` u (25% saturation) in sky/air coarse cells, 0 in fully solid ones [S: range 0–128; pure initial-condition choice — equilibrates within ~10³ ticks].

**Cloud nucleation (HUMID → CLOUD).** During the coarse pass: a sky-open coarse cell (its columns reach above skyline) with `h ≥ CLOUD_SPAWN = 192` (§4) enqueues one nucleation event to its owning chunk (plus a wake poke if asleep). At drain time — inside that chunk's next update, owner-exclusive — the event **re-validates** `h ≥ CLOUD_SPAWN` against the live field, picks a target cell inside the coarse cell by keyed RNG (`rand32(cx8, cy8, tick, STREAM_WATER_COARSE)`), and only if that cell is AIR and above `skyline[x] − CLOUD_BASE`: `h −= 16`, write CLOUD cell, ledger LC_NUCLEATE. Decide-then-apply without the re-check is audit row L2 (duplication). After one nucleation h = 176 < 192 — the threshold gap self-pulses cloud formation as vapor refills [I].

**Cloud behavior.** CLOUD is gas class ρ 0.7, dispersion 2 (§6.2): it rises (lighter than air 1.0) and drifts; the world-top BEDROCK ring (§5.1) stops ascent, so clouds accumulate into a deck under the world ceiling and under any high overhangs — the deck altitude is emergent, not scripted. Cold flip CLOUD → SNOW at T ≤ 264 K (§6.2 cold row) covers deep-cold decks independently of precipitation. `cloudCount[c8]` (exact, rebuilt per sweep) is the precipitation input. A becalmed deck may sleep its chunks; the coarse pass pokes awake any coarse cell with `cloudCount ≥ RAIN_DENSITY` so rain cannot be frozen out by the sleep system (§5.4.10 L20).

**Dew (HUMID → WATER).** When `h ≥ DEW_THRESHOLD = CONDENSE_DEW × HUMIDITY_MAX = 0.8 × 255 = 204` u [I: arithmetic from §4 constants] and the coarse ambient T ≤ 288 K [S: range 278–298 K; falsifier: humid caves never misting/dripping → raise], the coarse pass enqueues a dew event: at drain, pick a keyed-random AIR cell adjacent to a solid face within the coarse cell; if claimable, `h −= 16`, spawn a WATER cell there (it drips/beads), ledger LC_DEW. This is the underground return path — caves saturated by lake seepage above rain from their own ceilings, closing the loop where sky nucleation can't reach (nucleation requires sky-open; dew requires the opposite? no — dew requires only saturation + coolness, and in practice fires underground because sky cells vent to clouds first) [S].

**Cloud dissolution (CLOUD → HUMID).** A CLOUD cell in a coarse cell with `h < CLOUD_SPAWN/2 = 96` and `cloudCount < RAIN_DENSITY` re-absorbs: P_CLOUD_DISSOLVE = 0.002/tick [S: range 1e-4–0.01; falsifier: orphan cloud puffs persisting for minutes after humidity collapses → raise], requires h ≤ 239 (skip-when-full), ledger LC_DISSOLVE. Prevents immortal decorative clouds from pinning sky chunks awake.

### 5.4.5 Precipitation

**Trigger.** During a chunk's coarse sub-pass: for each of its coarse cells with `cloudCount ≥ RAIN_DENSITY = 6` (§4), convert **one** CLOUD cell per RAIN_PERIOD = 4 ticks [S: range 1–16; falsifier: storms dumping their whole deck in <1 s (cloudburst) → raise; imperceptible drizzle that never empties a deck → lower] — a steady rain rate of 15 drops/s per saturated coarse cell at 60 Hz [I: arithmetic]. The consumed cell is chosen keyed-random among the coarse cell's own CLOUD cells; tallies are disjoint by construction (`c8 = (y>>>3)*(W>>>3) + (x>>>3)` — every cloud belongs to exactly one coarse cell), killing the double-count hazard L3.

**Warm/cold branch.** Sample ambient at the consumed cell: T_amb > 264 K → raindrop (WATER word); T_amb ≤ 264 K → snowflake (SNOW word) [value from §6.2 CLOUD cold row; falsifier chain documented in §6.2.6 — interacts with LAPSE: at BASELINE_K = 290 K (§5.6.2) the rain/snow boundary sits ≈ 416 cells above the surface [I: (290−264)/0.5×8], so tall worlds snow from high decks and WORLD_MED mostly rains]. Hail is not modeled (no hail material, no [V] evidence — adds audit surface for nothing).

**Droplet spawn: particles (D9) vs cells.**

| implementation | mechanics | cost profile | tier |
|---|---|---|---|
| cells | CLOUD → WATER in place; liquid falls through air via §5.3 | every transited chunk wakes; a 1000-cell fall keeps a whole column awake for ~17 s [I: 1000 cells / (1+7) cells·tick⁻¹ / 60] | cheap (only source of rain there is trapped-condense, which is short-fall anyway) |
| particles | CLOUD cell deleted; particle appended: `{x, y, vx: 0, vy: 0, cellWord: makeCell(WATER…)}`; gravity 0.06 cells/tick² [V: demo bundle, adopted §4] integrates; speed capped RAIN_VMAX = 3.0 cells/tick [S: range 1–8; falsifier: rain visibly slower than falling sand → raise]; grid untouched until landing | intermediate chunks never wake; ~2k airborne drops ≈ 40 KB list churn, <0.05 ms [I: arithmetic] | medium/expensive |

The particle's cell word IS the mass (16 u travels inside the word — closure counts the particle list, §5.4.10 L7). Landing (RAIN → WATER/SNOW cells) reinserts via the D9 claim path: find the first non-passable cell along the trajectory, claim the AIR cell above it; on claim failure (occupied this tick) the particle survives to next tick — never dropped. Landing on WATER with impact vy ≥ 2 spawns 1–2 short-lived splash particles (WATER words — still counted; pure feel, §5.14). Landing on dry porous ground routes straight into the absorb kernel (§5.4.6) — rain visibly wets ground before puddling [I: matches wet-sand-first observations]. Raindrops crossing into the ocean region convert to `oceanU` in flight (T26).

**In-flight phase change (expensive tier only):** a drop crossing into T_amb ≤ 264 K flips its word WATER→SNOW; a flake into T_amb ≥ 280 K flips SNOW→WATER [S]. Word swap, mass unchanged. Buys virga/altitude-melt looks; costs one ambient probe per particle per tick.

**Snow accumulation and compaction.** Flakes land as SNOW cells (POWDER + WISP: ±1 x drift at P 0.5 per fall step — §5.2 flags; wisp class is [V: official wiki]). Piles obey repose 4 (§6.2). Compaction to ICE [S — no game evidence either way, Open Questions]: a SNOW cell with ≥ SNOW_COMPACT_DEPTH = 12 [S: range 6–24] SNOW cells contiguously above (upward scan, capped at depth, only run for cells with SNOW above AND below — rare) converts 1:1 to ICE at P_COMPACT = 0.01/tick [S: range 1e-3–0.1; falsifier: drifts deeper than ~20 never glaciating → raise; surface dustings turning to ice sheets → check depth test]. 1:1 because cells are the mass unit — the physical ~3:1 density ratio is deliberately not reproduced (a 3:1 rule would destroy 32 u per event or need fractional cells). Also SNOW + WATER → 2 ICE, the reaction-table sibling (§5.5): direction [V: official wiki], the 2-cell output count is [S] mirroring the verified sand+water→2-wet-sand pattern (the wiki does not state the ice count — Open Questions). Note the audit asymmetry: SNOW + WATER → 2 ICE **conserves exactly** (16 + 16 u in, 2×16 u out — both inputs are water-phase), whereas SAND + WATER → 2 WET_SAND **duplicates** (+16 u: one water cell in, 32 bound u out, sand carries none). Two rules with identical 2-in/2-out shapes, opposite mass behavior — which is why every reaction is audited in u, never in cells (§5.4.10 L14).

### 5.4.6 Infiltration and soil moisture

Two reconciled mechanisms: the game's verified instant rule and our conserving quantized model.

**Game-parity rule** [V: official wiki]: WATER + SAND (4-adjacent) → 2 WET_SAND. Cell-count conserving, water-mass **duplicating** in our units: inputs 16 u (water) + 0 u, outputs 2 × 16 u bound = +16 u created. Runs as a §5.5 reaction-table entry; every firing ledgers SRC_PARITY_DUP += 16 (D11 makes the game's own sanctioned duplication [V: official wiki calls duplication a water source] visible instead of silent). Default in T1/T3 game-parity mode.

**Conserving rule (T2 default) — whole-cell absorb, multi-neighbor, skip-if-insufficient-room:** a WATER cell adjacent to porous cells distributes its 16 u across up to 4 neighbors (priority down, left/right by tick parity, up) *only if total available room ≥ 16*; otherwise it stays liquid — **ponding on saturated ground is the emergent skip branch**, which is exactly the observable hydrology wants [I]. No partial water cells ever exist (D11: cells are whole or absent).

```js
// T19 — absorb. WATER cell i at (x,y); all writes within MAX_MOVE, D4-safe.
function tryAbsorb(i, x, y) {
  const n = [i + W, (tick & 1) ? i - 1 : i + 1, (tick & 1) ? i + 1 : i - 1, i - W];
  const take = [0, 0, 0, 0];
  let room = 0;
  for (let k = 0; k < 4 && room < 16; k++) {
    const w = grid[n[k]], m = matOf(w);
    if (MAT.flags[m] & F_POROUS) {
      take[k] = Math.min(capEff(m) - moistOf(w), 16 - room);   // capEff: 16 if wet-form exists (SAND), else min(satCap,15)
      room += take[k];
    }
  }
  if (room < 16) return false;                 // ponding — refuse partial absorb (mass closure)
  for (let k = 0; k < 4; k++) if (take[k]) addMoist(n[k], take[k]);  // SAND aux 15 + 1 → WET_SAND(aux 0)
  grid[i] = CELL_AIR;
  led[LC_WICK_IN] += 16;                       // diagnostics transfer: free → bound
  return true;
}
```

`addMoist` implements the §5.4.1 encoding: incrementing SAND past aux 15 rewrites matId to WET_SAND with aux 0 (the 16th unit is the matId flip). Absorb fires with P = 1 when eligible — instant wetting matches game feel [V: "sand absorbs surrounding water"].

**Capillary redistribution (MOIST ↔ MOIST), WICK_QUANTUM = 4 u per transfer (§4):**

```js
// T20 — wick. Porous cell i with m = moistOf(w) > 0. Priority: drain down, then lateral, then capillary rise.
function wickStep(i, x, y, m) {
  const down = i + W, up = i - W;
  const lat  = (tick & 1) ? i - 1 : i + 1;                    // per-tick flip kills lateral bias (D3)
  if (porousRoom(down) > 0) {                                  // gravity drainage — full quantum
    transfer(i, down, Math.min(WICK_QUANTUM, m, porousRoom(down)));
  } else if (porousRoom(lat) > 0 && m - moistOf(grid[lat]) >= 2) {   // equalize wetter→drier only
    transfer(i, lat, Math.min(WICK_QUANTUM >> 1, m, porousRoom(lat)));
  } else if (m >= WICK_UP_MIN && porousRoom(up) > 0 &&
             rand32(x, y, tick, STREAM_WICK) < P_WICK_UP_U32) {      // capillary RISE — against gravity
    transfer(i, up, Math.min(WICK_QUANTUM, m - WICK_UP_MIN + 4, porousRoom(up)));
  }
}
```

WICK_UP_MIN = 12 u [S: range 8–15] and P_WICK_UP = 0.25 [S: range 0.05–0.5]: rise only from near-saturated cells, stochastically. Resulting capillary fringe above a pool line in sand: upward flux ≈ 0.25 × 4 = 1 u/tick vs downward 4 u/tick → damp band ~2–4 cells high [I: flux-balance arithmetic; falsifier: whole beach saturating above waterline → lower P_WICK_UP; no visible damp line at all → raise]. Wicking runs only on cells with m > 0 — the damp-cell subset, typically 1–5% of awake cells [I: estimate].

**Drainage re-emission (MOIST → WATER) — drip-gather.** The bottom of a saturated column over a cavity re-emits free water. Condition: porous cell with AIR below, `m == capEff`, and the cell can *gather* 16 u from itself plus up to DRIP_GATHER = 4 [S: range 1–8; hard cap ≤ MAX_MOVE for D4 halo safety] contiguous porous cells directly above. Gate P_DRIP = 0.05/tick [S: range 0.01–0.25; falsifier: cave ceilings under lakes should start dripping within ~seconds of saturation and drip steadily — a stalactite-timescale drip means raise, a shower means lower].

```js
// T21 — drip-gather. Cell i saturated (m == capEff(mat)), AIR below, roll P_DRIP passed.
function tryDrip(i, x, y) {
  let have = moistOf(grid[i]), top = i;
  for (let k = 1; k <= DRIP_GATHER && have < 16; k++) {        // gather budget from the column above
    const j = i - k * W, w = grid[j], m = matOf(w);
    if (!(MAT.flags[m] & F_POROUS) || moistOf(w) === 0) break;
    have += moistOf(w); top = j;
  }
  if (have < 16) return false;                                  // column too dry — hold (no partial cells)
  if (!claimAir(i + W)) return false;                           // claim-or-defer (§5.4.10 L11)
  let need = 16;
  for (let j = i; j >= top && need > 0; j -= W) need -= drainMoist(j, need);  // self first, then upward
  grid[i + W] = makeCell(M_WATER, rand32(x, y, tick, STREAM_WICK) & 15, tempOf(grid[i]), tick);
  led[LC_DRIP] += 16;
  return true;
}
```

The gather clause is load-bearing: materials with capEff < 16 (DIRT 15, GRAVEL 4) can never bank 16 u alone; gathering from the wet column above lets any porous stack percolate into caves (gravel column: 4×4 = 16 ✓). A lone damp cell over a void correctly holds its moisture forever — 12 u is not a water cell. Limitation stated once: an isolated satCap-4 layer with nothing wet above it is a capillary dead end (transmits down, never re-emits); keep satCap ≥ 8 for any material expected to drain [S].

**Flash-dry venting (MOIST → STEAM).** WET_SAND at T ≥ 376 K (§6.2 hot row) flips to SAND only by venting its 16 u as a STEAM cell into an adjacent claimable AIR cell; **no vent → no flip** (the cell stays wet at the boundary with the latent counter held — physically: trapped pore moisture). Deleting the moisture on a blocked flip is audit row L10. Ledger LC_FLASH_DRY (bound → cell is a store transfer).

### 5.4.7 Aquifers and the water table

AQUIFER is a label, not a material: WATER cells belonging to a flooded connected component whose free surface is below `skyline` (subsurface pool). Labeling matters for pump UX, minimap tinting (§5.11), and the equalization passes below; it never changes mass accounting (already inside N_WATER).

**The problem.** Pure-CA water (dispersion 5, §4) finds its level only through connected open paths at ~dispersion cells/tick; a U-tube with 100-cell arms connected by a 1-cell duct equalizes in O(10³–10⁴) ticks, and pressure never propagates through porous plugs at all. Acceptable for a sandbox, wrong for a hydrology sim. Three options FOR THIS SUBSYSTEM (system-wide tier table in §5.4.11):

| option | state | algorithm | cost @ WORLD_BIG [I: arithmetic, §6 op-rate anchors] | behavior bought | artifacts |
|---|---|---|---|---|---|
| cheap: none | — | CA only | 0 | puddles, gravity flow | U-tubes equalize slowly or never; no artesian flow; pumps drain only what CA delivers |
| medium: per-column water table | `waterTop[x]` u16 (8 KB) + interval union-find labels, rebuilt lazily for dirty columns | adjacent columns in one component with surface Δy ≥ 2: teleport one surface WATER cell high→low, ≤ TABLE_EQ_RATE = 1 cell/component/tick [S: range 1–8; falsifier: visible stair-stepped pool surfaces persisting >2 s → raise; water audibly "snapping" flat → lower] | ~0.05–0.1 ms amortized (only dirty components) | flat pool surfaces, U-tube leveling in O(Δvolume) ticks, communicating basins | teleports are non-local (render pop at the surface only); no flow *through* porous media |
| expensive: coarse pressure solve | head field over water-bearing coarse cells | nodes = coarse cells with water fraction > 0; Dirichlet h = free-surface elevation at surface nodes; Gauss–Seidel PRESSURE_ITERS = 12 [S: range 4–40] on ∇·(K∇h) = 0; face permeability K = open-water 1.0, porous satCap/16, solid 0 [S]; resulting face fluxes move whole cells (rate-limited ≤ MAX_MOVE) | ~10k wet nodes × 12 iters ≈ 0.15M relaxations ≈ 0.2–0.5 ms | pressure through porous plugs, artesian wells (node head > overlying terrain + open bore → surface emission), correct drawdown cones | coarse (8-cell) resolution of head; flux quantization jitter at low gradients |

**Pumping drawdown and refill.** A pump intake (PORT_IN, D10) deletes WATER cells at R_pump (value owned by §5.8/§6.7) crediting the machine buffer (16 u/cell, ledger LC_PUMP_IN). Local surface dips → inflow is bounded by the narrowest connected aperture: sustainable yield ≈ min(R_pump, DISPERSION_WATER × A) cells/tick where A = aperture cross-section in cells [I: flux ceiling of the CA; the medium/expensive tiers raise it toward the true head-driven flux]. When drawdown exposes the intake (AIR at intake port), the pump starves and duty-cycles — observable sputter that telegraphs an emptying pocket [S: design intent]. Refill paths: percolation from above (T21 drip), table equalization from connected basins, ocean connection (below). The demo's authored `FogWater` pockets [V: demo bundle] are finite-by-default; whether EA pockets recharge is unknown (Open Questions) — our default: recharge only via the simulated cycle, no hidden emitters; a `NascentWater`-style authored emitter cell exists as an opt-in worldgen prefab that draws from `oceanU` (ledgered, bounded) rather than from nothing [S; anchored by the demo's NascentWater cell type [V: demo bundle]].

### 5.4.8 Runoff and the ocean boundary

**Runoff** needs no dedicated mechanism: rain landing on saturated or impermeable ground stays liquid (the absorb skip branch, §5.4.6), flows laterally via §5.3 dispersion (DISPERSION_WATER = 5), and collects in depressions — streams and pooling are emergent. What runoff *needs* is a place to end, or every valley eventually fills: that is the OCEAN store.

**OCEAN reservoir (D11).** `oceanU`: one integer-valued Number in u. A worldgen-designated ocean region (§5.10; typically an edge sea or bottom trench; OCEAN_LEVEL, the intended sea-surface y, is a per-map worldgen parameter, not an engine constant [S]) exchanges with it:

- **Capture (T26)**: any WATER cell or water-word particle entering the region is deleted, `oceanU += 16`, ledger LC_OCEAN_IN.
- **Emission (T27)**: shore maintenance in the coarse pass — an AIR cell in the region below OCEAN_LEVEL adjacent to the region's water body: claim, spawn WATER, `oceanU −= 16` (only while `oceanU ≥ 16`), ledger LC_OCEAN_OUT. The visible sea surface self-repairs toward OCEAN_LEVEL; a drained ocean (oceanU exhausted) visibly drops — the counter is finite, never magic.
- **Reservoir evaporation (T28)**: the ocean's virtual surface (its coarse columns at OCEAN_LEVEL) evaporates from the counter directly using the standard §5.4.2 formula per coarse column (temp from ambient, same humidity throttle and skip-when-full), `oceanU −= 16` per event into coastal HUMID cells, ledger LC_OCEAN_EVAP. Cost O(coast width), zero cells simulated.

**Modes.**

| mode | boundary behavior | ledger consequence | target |
|---|---|---|---|
| closed-mass | world edge is the D1 BEDROCK ring; ocean region optional but recommended (it is the cycle's flywheel: capture ≈ emission + evaporation at equilibrium); despawn off (or redirected to `oceanU`, §5.4.2); duplication rules replaced by conserving variants | U_total invariant to the u, 10⁶-tick soak asserts drift = 0 (§5.4.10) | T2 |
| open-boundary sandbox | edge cells delete outgoing matter (ledger SNK_BOUNDARY); despawn on (SNK_DESPAWN); parity duplication on (SRC_PARITY_DUP); ocean optional as an infinite-feel source bounded by a large initial `oceanU` | ledger still balances every tick — the equation gains explicit source/sink terms; nothing is ever silent | T1, T3 |

The ocean is what keeps T2's cycle *bounded*: without a reservoir, closed-mass worlds drift toward pathological end-states (all water in one basin, or all airborne); the counter plus emission-toward-OCEAN_LEVEL is a restoring force with zero simulation cost [I: engineering argument; falsifier: a 10⁶-tick T2 soak ending with >50% of world water in `oceanU` means the emission/evaporation balance is mistuned].

### 5.4.9 Ice, latent heat, freeze fronts

Phase points (§6.2, §3): WATER ≤ 272 K → ICE; ICE ≥ 280 K → WATER; WATER ≥ 376 K → STEAM; STEAM ≤ 368 K → WATER/CLOUD; SNOW ≥ 272 K → WATER; CLOUD ≤ 264 K → SNOW. Freeze/melt existence is [V] (ice melts when heated [V: Steam page]; ice blocks flow until melted [V: official wiki]; Cryoblaster freezes water [V: demo bundle]); every threshold value is [S] per §6.2.

**Latent heat via the aux nibble (D8).** At a phase boundary the cell's `aux` becomes a 0→15 progress counter; the material flips only when the counter would pass 15 — i.e. 16 consecutive driven ticks, ≈ 0.27 s at 60 Hz [I: arithmetic]:

Implementation: §5.6.5's `phaseStep` is the single shared function — this section owns only the rationale. Load-bearing properties restated: the counter decays by 1 per undriven tick (integrate, don't sample), and each increment debits/credits ambient by L/16 (§5.6.5). Cell→cell 16u→16u flips carry no ledger (D11 type a); WET_SAND flash-dry instead routes §5.4.6 venting.

**Why this kills 273 K flicker.** Naive instant flipping oscillates: a cell near the boundary relaxes toward ambient (D8), thermal noise of one temp quantum (8 K, §5.1) crosses the threshold repeatedly, and two adjacent cells alternately freeze/melt each other through conduction feedback — visible strobing at up to 30 Hz, plus reaction-table churn and ledger noise. Two mechanisms close it (both required):

1. **Hysteresis gap**: freeze at ≤ 272 K, melt at ≥ 280 K (one 8 K quantum apart, §6.2 note) — a cell sitting exactly at the boundary is inside the dead band and does nothing.
2. **Latent integration**: the counter is a 16-tick low-pass filter — a flip needs 16 net driven ticks, and the decay-when-undriven term means zero-mean noise random-walks the counter without crossing it. Only a sustained one-sided gradient — an actual freeze/melt front — accumulates to 16. This is also the latent-heat model: the 16 driven ticks are the enthalpy of fusion/vaporization paid in time [S: mapping; the ambient debit/credit of L/16 per increment (§5.6.5) IS the base-tier energy accounting].

**Front propagation speed.** A cold source at T_src against water at T_w: per-tick relaxation pulls the interface cell toward source at rate κ_ICE/255 × AMBIENT_RELAX ≈ 0.011/tick (§6.2 κ=55); with ΔT ≈ 40 K that is ≈ 0.44 K/tick → ≈ 18 ticks to cross one 8 K quantum, then 16 latent ticks → the front claims ≈ 1 cell per ~35 ticks ≈ **1.7 cells/s** [I: arithmetic chain; falsifier: measured front speed in the §6.10 freeze-tank scenario outside 0.5–5 cells/s at default constants means κ_ICE, AMBIENT_RELAX, or the latent width needs retuning]. Boil fronts compute identically with κ_WATER = 50 → ≈ 2.5 cells/s [I: arithmetic] — a lava-floored pool steams steadily instead of flashing whole pools per tick, which is the [V]-observed steady steam column.

**Nucleation shortcut.** SNOW + WATER → 2 ICE (§5.4.5) bypasses the latent counter — snow provides nuclei; instant ice sheets when snowing onto ponds (flakes float at ρ 300 vs 1000 via §5.3 displacement, then react) — emergent match for the [V] snow-to-ice chain. The Cryoblaster tool (§5.14) writes temp hard and spawns SNOW, so player freezing feels instant while ambient freezing creeps.

ICE mobility, stated once: ICE is RIGID (§5.2.2) — ICE formed in place stays static and never runs the §5.3 mover; the ρ 917 float property acts only when ICE re-enters motion as a §5.7 detached body or D9 particle, which float via density there. §5.3.1's mover table deliberately excludes ICE.

**Deliberate omissions (one line each):** sublimation (ICE/SNOW → HUMID) is not modeled — no [V] evidence, adds audit surface for nothing. Freezing of bound moisture (frozen WET_SAND) is not modeled — moisture in cold ground simply sits (no mass impact). Freezing expansion (9% volume) is not modeled — 1 cell in, 1 cell out; ICE ρ 917 floating [§3, deliberate] carries the gameplay signal instead.

### 5.4.10 Mass-conservation audit

Every place the naive implementation leaks or duplicates, and the closing rule. "Sign": − loss, + duplication, ± either.

| # | naive defect | concrete scenario | sign | closing rule (normative) |
|---|---|---|---|---|
| L1 | evaporate-into-full-field clamp | `humid[c] = min(h+16, 255)` with h = 250 destroys 11 u | − | **skip-when-full**: pre-check room ≥ quantum, else skip the event entirely (§5.4.2); applies to every field credit (T8, T9, T10, T13, T28) |
| L2 | condense-from-stale-coarse-data | coarse pass decides "nucleate at h=200"; by drain time cells/evap changed h to 60; applying anyway mints 16 u the field no longer holds; worse: two queued events both apply | + | decide-then-apply forbidden: events **re-validate at drain** inside the owning chunk (owner-exclusive read-modify-write), decrement h in the same operation (§5.4.4) |
| L3 | cloud tally double-count at borders | a CLOUD cell adjacent to a coarse boundary counted by both cells' tallies; both trigger precipitation from the same 6 clouds | + | tally strictly by home coarse cell `(x>>>3, y>>>3)`; precipitation consumes only own-cell clouds (§5.4.5) |
| L4 | two creations claim one AIR cell | rain reinsertion and vent emission (or drip and dew) target the same AIR cell in one tick; second write overwrites the first — 16 u vanish | − | **claim-or-defer**: every creation goes through `claimAir(i)` (AIR + not parity-stamped this tick → write + stamp); a failed claim defers (particle stays in flight, buffer holds, drip retries). No kernel ever blind-writes a product into a cell it did not claim or own |
| L5 | reaction product overwritten by mover | phase kernel writes STEAM at i; later in the same sweep a neighbor liquid moves into i via a rule that ignored parity | − | products are parity-stamped on write (D3); movement treats a stamped cell as settled-this-tick; displacement swaps are exempt (swaps preserve both words). Harness asserts "no unstamped overwrite" in debug sweeps (§6.10) |
| L6 | wet-sand nibble truncation on save | a "lean" save drops the aux plane; SAND(aux 12) reloads dry — MOIST evaporated by the serializer | − | aux is **mandatory-sparse** for water-bearing cells (D15); the save header stores U_total; the loader recomputes it and reconciles any mismatch as ledger SRC_REPAIR/SNK_REPAIR + loud warning — drift is surfaced, never silent |
| L7 | particle in flight at save/unload | save during a storm: 2k raindrops live only in the particle list; a loader that rebuilds from grid alone deletes the storm | − | the D9 particle list is part of the save (words + kinematics, D15); closure counts it (§5.4.1). Streaming variant: a particle whose landing chunk is not resident freezes into that chunk's pending-insert queue, which is itself persisted |
| L8 | pump credit/delete split | intake deletes the WATER cell in the CA phase but credits the buffer in the machine phase (or vice versa); a save barrier or crash between them double-counts or loses 16 u | ± | intake is **one op in one phase** (machine phase, §5.4.1 order): stamp + rewrite AIR + `buffer += 1` in the same owner's same operation; saves occur only at tick boundaries (§6.4), never between phases |
| L9 | vent emits into blocked outlet | vent decrements buffer, emission cell occupied, water discarded | − | emit only on successful claim (L4 protocol); on failure the buffer keeps the item — backpressure is the visible symptom [I: matches game pipes stalling] |
| L10 | flash-dry with no vent | WET_SAND → SAND at 376 K with no adjacent AIR; 16 u deleted | − | no vent → no flip; the cell stays WET_SAND with latent counter held (§5.4.6) |
| L11 | drip into concurrently-filled cavity | drip's target AIR cell is filled by lateral CA flow the same tick | − | drip uses claim-or-defer; on failure moisture stays bound (§5.4.6) |
| L12 | absorb across phase boundary | multi-neighbor absorb writes a neighbor in an adjacent chunk being updated by another worker | ± | absorb's writes are ≤ 1 cell — inside the MAX_MOVE halo contract, legal under D4 phase discipline (never 8-adjacent) and D5 halo rules; no additional mechanism needed — *documented so nobody "optimizes" the phase check away* |
| L13 | unledgered sinks | 45 s despawn and open-edge deletion just delete cells | − | every sink is a named ledger line (SNK_DESPAWN, SNK_BOUNDARY); T2 disables or redirects to `oceanU` (§5.4.2, §5.4.8) |
| L14 | unledgered parity duplication | SAND+WATER→2 WET_SAND mints 16 u silently; a 10-minute wetting farm creates thousands of u of phantom water | + | SRC_PARITY_DUP ledger line per firing (§5.4.6); closed-mass mode swaps in the conserving absorb rule. SNOW+WATER→2 ICE needs no entry (conserving — §5.4.5) |
| L15 | double conversion of one cell | boil kernel converts WATER→STEAM; ambient-evap kernel, running later in the same visit, also fires on the stale word and credits HUMID +16 | + | kernel order fixed (phase → evap) and evap re-reads the live word / skips parity-stamped cells; one cell, one conversion per tick (D3 parity is the guard) |
| L16 | field transport clamp | HUMID diffusion computes fluxes from a snapshot; sum into a destination exceeds 255, clamped | − | flux limiter: per-face flux capped so destination ≤ 255 and source ≥ 0 evaluated in fixed face order (serial pass) — excess stays at source (§5.4.4) |
| L17 | ocean shore double-exchange | capture and emission both fire on the same shore cell in one pass (capture a cell, then emit into the hole) | ± | single pass, fixed order, per-cell exclusivity: a cell touched by capture is skipped by emission that pass; both ops ledgered individually so even a future bug shows as a loud pair, not drift |
| L18 | stale cloudCount in sleeping chunk | deck chunk sleeps; cloudCount stays ≥ RAIN_DENSITY forever; coarse pass keeps triggering precipitation from ghost clouds | + | precipitation consumes actual CLOUD cells at drain (re-validated, L2 rule) — zero cells found = zero rain; plus wake poke on `cloudCount ≥ RAIN_DENSITY` refreshes the tally (§5.4.4) |
| L19 | latent counter misread as mass | save/telemetry summing aux over ALL cells counts WET_SAND's latent progress or ICE's melt progress as moisture | + | closure sums aux only for porous non-WET_SAND matIds; WET_SAND contributes the constant 16; phase-boundary aux of non-porous materials is never mass (§5.4.1 boundUnits definition) |
| L20 | item-side loss | mining WET_SAND yields a "sand" item — 16 bound u vanish at the pixel→item boundary | − | D10 duality preserves species: WET_SAND item carries its 16 u; item inventories are a closure term (§5.4.1); any machine recipe that transforms water-bearing items ledgers the delta (§5.8) |

**The ledger (D11, concrete).** Per worker: `Float64Array` of per-matId create/destroy counters (2×256) plus named water channels — all in integer u:

```js
const LC = { EVAP:0, SOIL_EVAP:1, ABSORB:2, NUCLEATE:3, DEW:4, PRECIP:5, DISSOLVE:6,
             WICK_IN:7, DRIP:8, FLASH_DRY:9, OCEAN_IN:10, OCEAN_OUT:11, OCEAN_EVAP:12,
             PUMP_IN:13, VENT_OUT:14, TRAP_CONDENSE:15, COMPACT:16,
             SRC_PARITY_DUP:17, SRC_TOOL:18, SRC_REPAIR:19,
             SNK_DESPAWN:20, SNK_BOUNDARY:21, SNK_REPAIR:22 };   // [S] registry; grows append-only
// xfer(chFrom→chTo) helpers are the ONLY sanctioned mutation API for water stores:
// every store mutation is syntactically adjacent to its ledger delta — grep-enforceable
// review rule; a raw `humid[c] +=` or `oceanU -=` outside the helpers fails CI (§6.10).
```

Workers' ledgers merge at the end-of-tick barrier (D11). Channels 0–16 are store *transfers* (diagnostic — they localize a broken kernel to one arrow of §6.5); channels 17–22 are the only true sources/sinks.

**Closure equation** (the D11 water invariant, checked by §6.10):

```
U(t) = 16·( N_WATER + N_STEAM + N_CLOUD + N_ICE + N_SNOW + N_WET_SAND )     // grid cells
     + Σ aux over POROUS cells, matId ≠ WET_SAND                            // MOIST
     + Σ humid[c] over coarse cells                                         // HUMID
     + 16·( water-family words in the D9 particle list + pending-insert queues )   // RAIN etc.
     + oceanU                                                               // OCEAN
     + 16·( water items in machine/pipe buffers + player/drone inventory )  // D10 stores

INVARIANT:  U(t) − U(0) = Σ_{t'≤t} [ SRC_PARITY_DUP + SRC_TOOL + SRC_REPAIR
                                   − SNK_DESPAWN − SNK_BOUNDARY − SNK_REPAIR ]
```

**Why it stays closed over 10⁶ ticks** (the T2 acceptance bar, constitution §8): (1) all quanta are integers in u — there is no floating-point accumulation anywhere in the water path; (2) Float64 holds integers exactly to 2⁵³, and the worst-case ledger magnitude over 10⁶ ticks (~10⁴ events/tick × 16 u ≈ 1.6×10¹¹) is 4×10⁴ times below that bound [I: arithmetic]; (3) every mutation is owner-exclusive (D4 phases / serialized pass) with claim-or-defer at destinations — the race classes L2/L4/L5 cannot occur by construction, not by luck; (4) D6 determinism makes any residual violation reproducible: the harness recomputes U by full scan every AUDIT_EVERY = 3600 ticks [S: range 600–36000; pure overhead/latency trade] against the running ledger total, and on mismatch bisects the tick and replays it single-worker. Proof obligation and soak spec (WORLD_MED, T2 config, 10⁶ headless ticks ≈ 33 min wall at 2 ms/tick [I: arithmetic], assert drift ≡ 0 exactly, plus a 1-worker vs 8-worker grid diff) are §6.9 milestones (run under the §6.10 harness); the design claim here is that every known leak class has a structural, not statistical, exclusion.

### 5.4.11 Fidelity tiers — water system

Costs are for WORLD_BIG at ≤10% chunks awake, 8 workers (the §6 multithread envelope); derivations [I: arithmetic against §6's 15–40 M cell-visits/s class anchor; must be re-measured at M1 per §5.12].

| tier | simulated | explicitly absent | cost/tick [I] | what visibly improves |
|---|---|---|---|---|
| cheap (T1/T3 default) | boil→STEAM + steam rise/pool; trapped-condense rain (30 s [V]); contact condense; melt/freeze/boil latent counters + hysteresis; SAND+WATER→2 WET_SAND parity rule (+ledger); 45 s despawn sink (+ledger); pump/vent buffers; full ledger + closure over the stores that exist | HUMID, CLOUD, ambient evaporation, wicking beyond the parity rule, drip, water table, OCEAN | ≈ 0.1–0.3 ms (water branches ride the existing sweep: ~2 extra ops on water-family cells ≈ 10–20% of awake) | the [V] game loops: kettle→ceiling-rain, ice dams, lava steaming, wet-sand crafting |
| medium (T2 baseline, T1 option) | + HUMID field (diffusion, buoyant transport) + ambient evap route (b) + soil evap + dew + CLOUD nucleation/dissolve + RAIN_DENSITY precipitation via D9 particles + snow branch + snow compaction + conserving absorb/wick/drip + per-column water table + OCEAN counter + sleeping-chunk climate + closed-mass mode | pressure heads, wind advection, in-flight phase | + ≈ 0.3–0.7 ms (coarse pass 147k cells / 4 ticks ≈ 0.1–0.2 ms serialized; wick on 1–5% damp subset ≤ 0.1 ms; ~2k drops ≤ 0.05 ms; table amortized ≤ 0.1 ms) | weather exists: rain returns evaporated water, droughts end, caves drip, beaches wick, ponds freeze over, decks drift and pulse; T2's 10⁶-tick closure holds |
| expensive (T2 full) | + coarse pressure solve (artesian wells, drawdown cones, flow through porous plugs) + wind advection of HUMID + in-flight freeze/melt + cave dew emphasis + fetch/wind evaporation multiplier + online per-tick closure assert | per-cell vapor pressure, energy-conserving latent heat (see §5.6 expensive tier) | + ≈ 0.5–1.5 ms (GS solve ~10k wet nodes × 12 iters ≈ 0.2–0.5 ms; advection 0.15 ms; audit 0.05 ms) | aquifers behave like aquifers: wells draw down and recover, sealed basins pressurize, springs emerge at slope toes; weather has direction |

Budget check: the full expensive stack (≈ 1–2.5 ms) fits inside the §6 multithread envelope (1.5–4 ms sim total) only because the coarse passes are serialized on one worker while cell work parallelizes — T2 accepts water as its dominant cost center; T1/T3 stay at cheap/medium [I: budget arithmetic, re-measured at M1].

## 5.5 Reaction system

Scope: all material↔material transforms driven by adjacency, temperature, catalysts, and chance — the data schema (D13), the compiler, the runtime evaluator, its ordering guarantees under D3/D4/D5, and hot-reload. The shipped game's reaction machinery is unknowable without decompiling the EA build; the demo bundle shows per-particle-type update methods and no evidence of either a data-driven rule table or a per-cell temperature scalar — heat interactions there appear to be direct type-pair rules (Water+Lava→Steam) [I: demo bundle particle-type list carries no temperature state]. Everything below is our [S] design; it reduces exactly to the game's observed pair rules when a rule's temperature window spans the full range.

Division of labor with §5.2/§5.6: the per-material *unary temperature-threshold* transitions live in the §6.2 columns `hotT/hotMat`, `coldT/coldMat`, `ignitionT`, `burnRate` and are executed by §5.6 — but they are **lowered by this section's compiler into the same compiled rule pool** (as priority-0 unary rules), so there is exactly one evaluation engine and one hazard analysis. §6.3 owns everything the columns cannot express: pair/triple rules, catalysts, product distributions (ore→gold yield), absence conditions, and life-0 terminals (trapped-steam condense §5.3.5, fire/smoke death).

### 5.5.1 Rule model

A rule is one of three kinds:

| kind | shape | example |
|---|---|---|
| unary | `self → prodSelf`, conditions on self + optional context | ORE_POWDER smelt yield; trapped-steam condense |
| pair | `self + other(adj) → prodSelf + prodOther` | SAND+WATER → 2 WET_SAND [V: official wiki] |
| triple | `self + other(adj) + third(adj2) → prodSelf + prodOther (+third KEEP or AIR)` | SEED+WATER+DIRT(below) → FUNGUS |

Roles are positional: `self` is the **initiator** (the cell whose sweep visit evaluates the rule, §5.5.3); `other`/`third` are neighbors. Fields per rule:

| field | domain | semantics |
|---|---|---|
| `reactants` | 1–3 matIds / material-class names (§6.2) | class names expand at compile into per-material rules |
| `adjacency` | `any8, any4, below, above, lateral, below3, above3` | direction set from self to other (below3 = down + both down-diagonals); triple carries a second one |
| `temp` | `{min, max, of: "self"\|"pairMax"}`, Kelvin | quantized to u8 K/8 at compile (D8); default full range 0–2040 K |
| `aux` | `{min, max}` on self's aux nibble | growth stages, saturation, burn progress |
| `catalyst` | matId | must be 8-adjacent to self; never consumed, never product-written |
| `absent` | `{mat, adjacency}` | rule fires only if NO cell of `mat` in that direction set (rules gated on a missing neighbor) |
| `field` | `{name: "humidity", min, max}` | coarse-field condition (§5.4 HUMID plane). `"pressure"` is a reserved name: the base engine has no dense pressure field (§5.6 has only coarse ambient); compiling a pressure condition without the T1 pressure extension flag is error V14 [S] |
| `p` | (0,1] | per-tick fire probability, semantics §5.5.4 |
| `products` | matIds or `KEEP`, or weighted distribution | `KEEP` = partner untouched except parity (catalytic pair); distributions §5.5.5 |
| `auxOp` | enum §5.5.5 | moisture split/absorb, count-up-flip (latent, D8), growth |
| `dT` | Kelvin, ±1016 in 8 K steps [S: packing, §5.5.9] | energy delta written to product cell temps + ambient |
| `priority` | 0–255, higher wins | arbitration among rules of the SAME canonical pair; ties = compile error V4 |
| `ledger` | sink/source tag | required when the rule is not mass-closed (V6/V7); D11 classes |
| `trigger` | `"contact"` (default) or `"life0"` | life0 rules fire from §5.3's ephemeral decay when `life` hits 0, not from the contact scan |

### 5.5.2 Authoring schema (D13)

JSON in a `<script type="application/json" id="reactions">` block. Representative instance (schema-by-example; field table above is normative):

```json
{
  "version": 1,
  "rules": [
    { "id": "wet_sand",
      "reactants": ["SAND", "WATER"], "adjacency": "any8",
      "p": 1.0,
      "products": ["WET_SAND", "WET_SAND"], "auxOp": "parityDup",
      "ledger": { "source": "SRC_PARITY_DUP", "waterUnits": 16 },
      "dT": 0, "priority": 20 },

    { "id": "water_lava_steam",
      "reactants": ["WATER", "LAVA"], "adjacency": "any8",
      "p": 0.9,
      "products": ["STEAM", "KEEP"],
      "dT": 96, "priority": 40 },

    { "id": "steam_trapped", "trigger": "life0", "reactants": ["STEAM"],
      "p": 1.0, "products": ["WATER"], "dT": 40, "priority": 25 },

    { "id": "ore_smelt_yield",
      "reactants": ["ORE_POWDER"],
      "temp": { "min": 1472, "max": 2040, "of": "self" },
      "p": 1.0, "shadows": "column",
      "products": [ { "dist": [ ["GOLD_DUST", 0.25], ["SLAG", 0.75] ] } ],
      "auxOp": "countUpFlip", "dT": 0, "priority": 10 },

    { "id": "seed_germinate",
      "reactants": ["SEED", "WATER", "DIRT"],
      "adjacency": "any8", "thirdAdjacency": "below3", "thirdKeep": true,
      "temp": { "min": 272, "max": 336, "of": "self" },
      "p": 0.1,
      "products": ["FUNGUS", "AIR", "KEEP"],
      "ledger": { "sink": "biomass", "waterUnits": 16 },
      "dT": 0, "priority": 15 },

    { "id": "burn_template",
      "template": "combustion",
      "expand": { "WOOD": "ASH", "COAL": "ASH", "SLAG": "ASH",
                  "FUNGUS": "ASH", "SPORE": "ASH", "SEED": "ASH", "OIL": null } },

    { "id": "fire_die", "trigger": "life0", "reactants": ["FIRE"],
      "products": [ { "dist": [ ["SMOKE", 0.6], ["AIR", 0.4] ] } ] }
  ]
}
```

Template `combustion` does NOT emit runtime RX rules: the compiler lowers each expansion to per-material combustStep parameters (BURN_P = burnRate[m]/255, IGNITE_K = ignitionT[m], HEAT_YIELD, SMOKE_P, ASH_P → byproduct) executed by §5.6.6's combustStep in the same visit — ONE combustion engine, burn progress in `life`, never `aux` (aux stays moisture on POROUS fuels); `null` byproduct (OIL) lowers to direct consumption with no residue [S]. Numbers stay owned by §6.2's columns; the template owns only the rule shape.

### 5.5.3 Canonicalization and the initiator rule

The sweep (D3) visits every awake cell once per tick. Naive symmetric evaluation ("each cell scans all 8 neighbors for any matching rule") produces the hazard family in §5.5.7. The three resolution rules, applied at compile and runtime:

1. **Only the parity-eligible cell initiates.** A cell may evaluate rules only when `parity != tick & 1` (it has not yet acted this tick, D3). The *partner* is matched by its current matId regardless of its parity — otherwise any cell that already moved this tick would be reaction-invisible and interfaces inside flowing liquid would starve (hazard H2).
2. **Canonical ordering by matId.** For a pair rule on materials (a, b), the compiler stores the rule only under key `min(a,b)`, remapping roles and mirroring the adjacency direction if the author wrote it the other way. At runtime a cell initiates only against partners with `matId >= own matId`; for a == b, only against partners at higher linear index `j > i`. Exactly one cell of any adjacent pair can initiate a given rule per tick.
3. **A firing consumes both parities.** On fire, both (all three) product cells get `parity = tick & 1`. Neither product moves, reacts again, or initiates later this tick. A partner that had already moved and is then transformed has acted "twice" (one transport + one rewrite) — accepted, deterministic, bounded at one rewrite [I: engineering necessity].

Within one initiator visit: at most **one** rule fires. Neighbors are scanned in a fixed order (down, down-left/down-right swapped by tick parity to match the sweep's horizontal alternation, left/right likewise, up-diagonals, up [S]); for each neighbor, that pair's rule bucket is walked priority-descending; first satisfied rule wins. Priority therefore arbitrates only among rules of the *same* pair; across different neighbor materials, neighbor scan order arbitrates. This is deliberate (single pass, no candidate buffering) and deterministic given (tick, x, y).

### 5.5.4 Probability semantics under keyed RNG (D6)

Each compiled rule owns a `streamId` (u16) = `fnv1a32(rule.id) & 0xFFFF`; collision at compile = error V2 (author renames). Column-lowered rules hash synthetic ids (`"col:8:hot"`). Fire test:

```js
r = mix32(SEED ^ lowbias32(x*0x9E3779B1 ^ y*0x85EBCA77 ^ tick*0xC2B2AE3D ^ streamId));  // D6
fire = (r & 0xFFFF) < rule.p16;      // p16 = min(65535, round(p * 65536)); p16 == 65535 compiles as unconditional fire (p = 1.0 exactly); p16 == 0 with p > 0 is error V9
```

keyed on the **initiator's** coordinates. Consequences, stated as the normative semantics:

- One draw per (initiator, rule, tick). The draw is identical for every neighbor tested (same key), so success selects the *first eligible neighbor in scan order*; failure means the rule cannot fire from this initiator this tick at all. Rate does **not** scale with an initiator's contact count; it scales with the number of initiator cells on the interface (surface-area scaling preserved).
- Independence across rules via streamId, across ticks via tick, across cells via (x, y). No sequential state → bitwise identical under any worker count or chunk schedule (D4/D5, D6).
- Distribution products draw a second value `r2 = mix32(r ^ RX_DIST_SALT)`, RX_DIST_SALT = 0xB5297A4D [S: arbitrary odd salt], walked against cumulative 16-bit thresholds.
- Quantization: smallest nonzero p16 = 1 → p ≈ 1.5e-5 (mean ≈ 18 min at TICK_HZ=60). Conversion for tuning: half-life t½ = ln 2 / (p·TICK_HZ).
- Timer-flavored [V] behaviors are modeled as matching-mean stochastic processes: the 45 s despawn as a geometric roll (P_DESPAWN, §5.4.2); the 30 s trapped-steam rule as §5.3.5's Erlang-15 life decay (P_GAS_LIFE = 1/120 per trapped tick — NOT a table probability; §6.3's steam_trapped row is its life0 terminal) [S: the game's fixed timer would show zero variance; measure variance in-game to falsify — see Open Questions].

### 5.5.5 Compiled runtime form

All tables rebuilt atomically from JSON (+ §6.2 column lowering) at load and on hot-reload:

```js
// per-material neighbor-keyed flat arrays — the entire runtime reaction state
initMask   : Uint8Array(256)          // 1 if matId can initiate anything (unary or canonical pair)
pairMask   : Uint32Array(256 * 8)     // bit b of word (a*8 + (b>>5)): canonical pair (a<=b) has rules
pairIndex  : Uint32Array(65536)       // [a<<8 | b] -> offset<<6 | count   (256 KiB, dense, cache-hot)
unaryIndex : Uint32Array(256)         // [a]        -> offset<<6 | count
termIndex  : Uint32Array(256)         // life0 terminals: [a] -> distOffset (0 = none), read by §5.3 decay
rulePool   : Uint32Array(nRules * RX_RULE_WORDS)   // RX_RULE_WORDS = 4 [S], buckets sorted priority-desc
prodDist   : Uint32Array(...)         // weighted products: threshold16 | prodSelf8 | prodOther8 per word
ledgerPlan : per-rule [(matId, ±count)...] + waterUnits delta + sink/source tag   // applied on fire (D11)
```

Bucket count ≤ RX_PAIR_MAX_RULES = 63 per pair [I: 6-bit count in the packed index word]. Rule word packing:

| word | bits | field |
|---|---|---|
| w0 | 0–7 / 8–15 | tMin / tMax (u8, K/8, D8) |
| w0 | 16–23 | catalystId |
| w0 | 24–26 | adjacency enum |
| w0 | 27 / 28 | hasCatalyst / tempMode (0 self, 1 pairMax) |
| w0 | 29–30 / 31 | kind (0 unary, 1 pair, 2 triple) / hasAbsent |
| w1 | 0–15 / 16–31 | p16 / streamId |
| w2 | 0–7 / 8–15 | prodSelf / prodOther (0xFF = KEEP sentinel — legal because matId 255 is never a product, V10) |
| w2 | 16–19 / 20–27 | auxOp / dT biased (value−128, in 8 K steps → ±1016 K) |
| w2 | 28–31 | ledgerPlan index low bits (extended table lookup) |
| w3 | 0–7 / 8–10 / 11 | thirdMat *or* absentMat / its adjacency / thirdKeep |
| w3 | 12–15 / 16–19 | auxMin / auxMax |
| w3 | 20–31 | distOffset into prodDist (0 = none) |

auxOp enum [S]: `0 NONE` (products aux=0) · `1 PARITY_DUP` (pair products both born FULL at 16 u each — the SAND+WATER→2 WET_SAND game-parity rule; +16 u minted, rule must declare ledger source SRC_PARITY_DUP; closed-mass mode compiles the §5.4.6 absorb T19 instead — §5.4.6/§6.5 S1; an 8 u WET_SAND is unrepresentable since WET_SAND ≡ 16 u by encoding, §5.4.1) · `2 ABSORB15` (15 units to self aux, remainder 1 unit credited to coarse HUMID — canonical resolution of the 16-unit cell vs 15-max nibble seam, D11) · `3 COPY_SELF` · `4 COPY_OTHER` · `5 COUNT_UP_FLIP` (aux++ each firing; product applied only at aux==15, then aux=0 — the D8 latent-heat ramp; burn progress lives in `life` via combustStep §5.6.6, not here) · `6 GROW` (self aux+1; other becomes prodOther with aux = self.aux+1) · `7 SET_MAX` (aux=15).

Compilation:

```js
function compile(spec, MAT /* §6.2 tables */) {
  const rules = [];
  for (const r of spec.rules) rules.push(...expandTemplates(expandClasses(r, MAT)));
  lowerColumns(rules, MAT);           // hotT/hotMat, coldT/coldMat -> unary countUpFlip rules,
                                      // p16 = 65536, priority 0, streamId = fnv1a("col:"+m+":hot"|":cold")
  for (const r of rules) {
    resolveMatIds(r);                                     // V1: unknown name
    if (r.kind === "pair" && r.reactants[0] > r.reactants[1]) {
      swapRoles(r); mirrorAdjacency(r);                   // canonicalize: initiator = lower matId
    }
    r.streamId = fnv1a32(r.id) & 0xFFFF;
    r.p16 = Math.min(65535, Math.round(r.p * 65536));   // 65535 ⇒ unconditional fire
    quantizeTemps(r);                                     // K -> u8 K/8, D8
    r.ledgerPlan = massBalance(r);                        // V6/V7, throws unless closed or declared
  }
  checkStreamCollisions(rules);                           // V2
  checkDuplicatesAndOverlaps(rules);                      // V3, V4 (error), V5 (warn unless "shadows")
  const buckets = groupBy(rules, r => bucketKey(r));      // pair: a<<8|b ; unary: a ; life0: term:a
  for (const b of buckets.values()) b.sort((x, y) => y.priority - x.priority);  // runtime = first match
  return packFlatArrays(buckets);                         // emit the arrays above; pure, no side effects
}
```

### 5.5.6 Runtime evaluation

Hook `RX` runs at each awake cell visit **before** movement (§6.4 order; rationale H5):

```js
function react(i, x, y, w) {                       // returns true if fired (cell consumed this tick)
  const a = w & 0xFF;
  if (!initMask[a]) return false;                  // 1-load reject for AIR/STONE/etc.
  const selfT = (w >> 16) & 0xFF, selfAux = (w >> 12) & 0xF;

  let hood = 0 | gatherNeighborMats(i);            // 8 matIds, one pass; reused for catalyst/absent tests

  const ub = unaryIndex[a];
  if (ub && tryBucket(ub, i, x, y, /*other*/ -1, hood)) return true;

  const row = a << 3;
  for (let d = 0; d < 8; d++) {                    // fixed order, tick-parity mirrored (§5.5.3)
    const dir = NEIGHBOR_ORDER[tick & 1][d];
    const b = hood.mat[dir];
    if (b < a) continue;                           // canonical: only lower matId initiates
    if (a === b && i + OFF[dir] < i) continue;     // same-material tie-break: higher index is partner
    if (!(pairMask[row + (b >> 5)] & (1 << (b & 31)))) continue;
    const pb = pairIndex[(a << 8) | b];            // offset<<6 | count
    if (pb && tryBucket(pb, i, x, y, dir, hood)) return true;
  }
  return false;
}

function tryBucket(pb, i, x, y, dir, hood) {
  let o = (pb >>> 6) * RX_RULE_WORDS; const n = pb & 63;
  for (let k = 0; k < n; k++, o += RX_RULE_WORDS) {         // priority-descending
    const w0 = rulePool[o];
    if (dir >= 0 && !(ADJ_DIRS[(w0 >>> 24) & 7] & (1 << dir))) continue;
    if (!tempOK(w0, i, dir) || !auxOK(rulePool[o+3], i)) continue;
    if ((w0 >>> 27 & 1) && !hoodHas(hood, (w0 >>> 16) & 0xFF)) continue;      // catalyst
    if ((w0 >>> 31)     &&  hoodHasIn(hood, absentMat(o), absentAdj(o))) continue;  // absence
    if (kind(w0) === TRIPLE && (thirdDir(o, hood)) < 0) continue;             // second neighbor
    const r = keyedRand(x, y, tick, rulePool[o+1] >>> 16);                    // D6
    if ((r & 0xFFFF) >= (rulePool[o+1] & 0xFFFF)) continue;
    applyRule(o, i, dir, r);          // products (dist via r ^ RX_DIST_SALT), auxOp, dT (§5.5.9),
    return true;                      // ledgerPlan counters (D11), parity set on ALL touched cells
  }
  return false;
}
```

Cost: awake non-initiator cells pay 1 extra load (`initMask`); initiator cells pay the 8-neighbor gather (already partly paid by movement) + mask tests. Reaction reach is 1 cell — far inside the MAX_MOVE=8 halo guarantee, so all cross-chunk writes are covered by D4/D5's existing safety argument (§5.5.8).

### 5.5.7 Ordering hazards and resolutions

Non-commutativity is the central correctness problem: the sweep visits A before B, and "A scans B" is not "B scans A". Full hazard table with the applied resolution:

| # | hazard | symptom without fix | resolution |
|---|---|---|---|
| H1 | double-fire: symmetric rule evaluated from both ends | non-consuming/idempotent rules fire at up to 2× the authored p; consuming rules get order-dependent effective p = 1−(1−p)² | canonical initiator (lower matId; index tie-break for a==b): exactly one evaluation per pair per tick (§5.5.3-2) |
| H2 | no-fire starvation: requiring parity-eligibility of *both* reactants makes moved cells reaction-invisible | interfaces in flowing water react at a rate dependent on sweep geometry, → ~0 in the worst case | only the initiator needs parity eligibility; partner matched by current matId (§5.5.3-1) |
| H3 | asymmetric products: which cell of Seed+Water becomes the seed and which becomes AIR flips with visit order / sweep direction | product placement flickers with the D3 L→R/R→L alternation | roles are fixed by canonical order, not visit order: product mapping defined on (initiator=lower matId, partner); placement deterministic |
| H4 | same-pair-both-orders duplication in authored JSON: `[WATER,SAND]` and `[SAND,WATER]` both present | silent 2× rate | compiler canonicalizes both to the same key; identical duplicates = error V3; overlapping windows at equal priority = error V4 |
| H5 | reaction vs movement race inside one visit | a pair in contact at tick start may separate by movement before either reacts, or react then also move | fixed intra-visit order: react **then** move; a firing consumes the cell's action (parity), so a cell moves XOR reacts per tick. Consequence: reactions win ties against separation — authored p is per *contact-tick sampled before movement*; deterministic |
| H6 | initiator acts, partner had already moved this tick | partner is transformed after transporting (two effects in one tick) | accepted: one transport + one rewrite max, deterministic; forbidding it re-creates H2 |
| H7 | triple/neighbor ambiguity: several valid partners or third cells | nondeterministic pick under threading | fixed neighbor scan order keyed only on (tick, x, y); one RNG draw per rule (§5.5.4) makes the pick order-stable |
| H8 | duplicate initiators across chunks targeting one partner cell | lost update / double transform | impossible under D4: same-phase chunks are never 8-adjacent, reach 1 < chunk gap 64; sequential within a chunk; phases barrier-separated |

### 5.5.8 Cross-chunk-phase timing (D4) and seam timing (D5)

Under D4 a pair straddling a chunk boundary reacts during the *initiator's* chunk's phase. If the partner's chunk runs a later phase this tick, the partner is sampled pre-update (mid-tick state); if earlier, post-update. This is a fixed function of position (phase = (cx&1)+2·(cy&1)) — deterministic, identical for every worker count, with a bounded artifact of ≤1 tick timing skew at phase boundaries [I: same argument as Noita's 4-pass scheme, §5.12]. Writing products into the neighbor chunk is safe by the D4 disjointness argument (reach 1 ≤ MAX_MOVE = 8, same-phase chunks ≥ 64 cells apart). Parity set on the partner during phase k correctly suppresses the partner's own action when its phase runs later — parity is the cross-phase mutex bit, no Atomics required beyond the phase barrier.

Under D5, seam-band cells simulate on alternating ticks (30 Hz effective, D5). Reactions in the 2×MAX_MOVE seam band therefore sample contacts at half rate → effective p ≈ p/2 there. NOT compensated (doubling p in the band would diverge from D4 output and break cross-scheme determinism); accepted artifact. Falsifier/measure: dye-line experiment — a vertical SAND|WATER interface laid across a seam wets visibly slower in the band; harness asserts the ratio ≈ 0.5 ± 0.1 (§6.10).

Hot-reload activation is tick-aligned in both schemes (§5.5.10): a table swap mid-tick would let phases 0–3 of one tick run different rule sets.

### 5.5.9 Energy delta application

On fire, `dT` (signed, ±1016 K range in 8 K steps [S: 8-bit biased packing, w2]) is added to the `temp` field of every product cell, saturating at 0/255; additionally `dT × DQ_AMBIENT_FRAC` is deposited into the 8×8 coarse ambient cell (D8, §5.6), DQ_AMBIENT_FRAC = 0.25 [S: range 0–0.5; too high → reactions visibly heat whole chunks, too low → exotherms never self-sustain; falsified by the coal-pile self-sustain test §6.10]. Endotherms (boiling via water_lava_steam quench, fire_water extinguish) carry negative dT. Latent heat is NOT in dT: it is the COUNT_UP_FLIP aux ramp (D8) — a phase boundary cell spends up to 15 firing ticks absorbing/releasing before the matId flips, which is what kills boundary flicker together with §6.2's hysteresis offsets.

### 5.5.10 Hot-reload and compile-time validation

Flow: edit JSON block → `compile()` (pure; throws on any error below, old tables untouched) → publish. Publication: main thread writes the new arrays into the inactive half of a double-buffered table region (SAB under D4; transferable copies via postMessage under D5), then sets `{generation, activateTick = currentTick + RX_ACTIVATE_LAG}` with RX_ACTIVATE_LAG = 2 ticks [S: ≥1 required so every worker observes the pointer at a tick boundary, never mid-phase]. Workers check the generation word once per tick, before phase 0. streamIds are id-hashes, so unchanged rules keep bit-identical random streams across a reload — replay divergence is confined to edited rules.

Validation at compile (errors abort the swap; warnings log):

| # | check | class |
|---|---|---|
| V1 | every reactant/product/catalyst name resolves to a §6.2 matId or class | error |
| V2 | streamId (fnv1a of id) collision between two rules | error |
| V3 | two rules identical after canonicalization | error |
| V4 | same canonical pair + overlapping adjacency set + overlapping temp window + **equal priority** | error (ties are unresolvable, §5.5.1) |
| V5 | same, but different priorities — higher shadows lower inside the overlap | warn, unless `"shadows"` declared (deliberate, e.g. ore_smelt_yield over the lowered §6.2 column rule) |
| V6 | cell-count balance: #in == #out per rule counting KEEP; AIR products/reactants auto-emit create/destroy ledger entries (D11 class c) | error unless `ledger` sink/source declared |
| V7 | water-class balance (D11): WATER/STEAM/CLOUD/ICE/SNOW cells = 16 units each, ± auxOp moisture flows (PARITY_DUP +16 with declared SRC_PARITY_DUP source, ABSORB15 15+1→HUMID), Δ must be 0 | error unless declared sink (`biomass`, `despawn`) or source |
| V8 | dT within ±1016 K; temp window valid after u8 quantization (min ≤ max) | error |
| V9 | p16 == 0 while p > 0 (quantized to never-fires) — any p ≥ 1/65536 must yield a firing threshold | error |
| V10 | product in MACHINE band 240–255 (D10 owns machine cells) — also guarantees 0xFF stays a free KEEP sentinel | error |
| V11 | triple: third adjacency set disjoint from primary when thirdMat == otherMat (else self-partner ambiguity) | error |
| V12 | catalyst equals a reactant or product | error |
| V13 | KEEP product on a rule whose ledgerPlan assigns the partner a class change | error |
| V14 | `field: "pressure"` without T1 pressure extension | error |

## 5.6 Heat

The shipped game's heat model is unknowable from outside: no temperature scalar, conductivity, or diffusion constant appears anywhere in the demo bundle config, and every observed thermal behavior (water+lava→steam, flamethrower burning, cryoblaster freezing, snow→scoria) is expressible as contact reactions between adjacent cell/particle types [I: the demo bundle cell+particle enumerations contain no thermal fields]. Everything below is therefore our [S] engineering design per (D8), built so that the contact-reaction behaviors the game verifiably has ([V: official wiki] reaction list, §5.5) fall out as special cases of a real temperature field — which T1 needs for fidelity and T2 needs for climate.

### 5.6.1 Representation: per-cell vs coarse — cost/benefit at WORLD_BIG

WORLD_BIG = 4096×2304 = 9,437,184 cells (D1). Coarse ambient cell = **COARSE = 8**×8 fine cells [S: fixed by (D8); range 4–16; falsifier: visible blocky thermal gradients at 4, sluggish lava-cavern warm-up at 16] → coarse field 512×288 = 147,456 values = 1/64 of cell count. **CELLS_PER_COARSE = 64** [I: COARSE², arithmetic]. Per 64×64 chunk: 8×8 = 64 coarse values (matches D8's "64 values/chunk").

ms figures below are memory-bandwidth estimates: a full-grid pass streams the whole plane through cache; assume 8–15 GB/s effective single-thread streaming in JS typed-array loops [I: class estimate consistent with §5.12's 15–40 M cell-visits/s; measure in M1].

| scheme | extra bytes @WORLD_BIG | diffusion cost | fidelity | verdict |
|---|---|---|---|---|
| A. dense Float32 temp plane, explicit diffusion every tick, all cells | 37.75 MB [I: 9.44M×4B] | ~75 MB traffic/pass (read 5-pt + write) ≈ 5–10 ms/tick [I: bandwidth est.] | best | unaffordable: doubles grid memory (violates D2 cheap tier), eats half the 16.7 ms budget on heat alone |
| B. per-cell u8 temp in cell word, full-grid diffusion pass | 0 (packed, D2) | still touches all 37.75 MB of `grid` + RMW ≈ 5–10 ms/tick [I] | good, but 8 K quantum makes pure per-cell diffusion stall (Δ<8 K rounds to 0) | cost same as A; quantization kills gradients |
| C. coarse-only (no per-cell temp) | 576 KB [I: 147,456×4B] | ~1 MB traffic ≈ 0.05–0.15 ms/substep [I: cache-resident] | poor: one lava cell cannot superheat one adjacent sand cell; phase changes smear over 8×8 blocks | cheap but breaks per-pixel phase changes (melt fronts, glass veins) |
| **D. hybrid (D8): u8 per-cell in word + coarse Float32 ambient** | 576 KB [I] | coarse substep ~0.05–0.15 ms every HEAT_SUBSTEP=4 ticks ≈ **0.01–0.04 ms/tick amortized** [I]; per-cell relax free-rides on the movement visit (+2–4 ops/awake visited cell ≈ 2–5% of movement pass [I]) | per-cell sharpness where matter is awake; smooth large-scale gradients; sleeping regions analytic | **adopted (D8)** |

Defense of D: the two costs of temperature — (1) large-scale transport and (2) per-pixel phase decisions — have opposite locality. Transport is smooth and slow (diffusion length √(αt)), so 1/64 resolution loses nothing observable; phase decisions are sharp but only matter where the CA is already visiting cells (awake chunks). The hybrid puts each cost where it is already paid: transport on a cache-resident coarse field on a substep, phase state in bits the sweep is touching anyway. Precedent: The Powder Toy runs air pressure/velocity/ambient heat on exactly this pattern — a 4×-coarse 153×96 grid under a 612×384 sim [V: TPT source].

### 5.6.2 Coarse ambient field

Storage: per-chunk `Float32Array(64)` in the chunk's sparse aux-plane block (D2), allocated on first chunk touch; logically one continuous 512×288 field, units Kelvin.

**Kernel.** 5-point explicit Laplacian (FTCS), run every **HEAT_SUBSTEP = 4** ticks (constitution §4), only over awake chunks' coarse cells:

```js
// dimensionless k = AMBIENT_DIFF = alpha*dt/dx^2
Tn = T + AMBIENT_DIFF * (T_up + T_down + T_left + T_right - 4*T)
   + BASELINE_PULL * (T_base(cx, cy) - T);       // radiative/biome pull, see below
```

**AMBIENT_DIFF = 0.15** [S: range 0.05–0.24; falsifier: checkerboard oscillation in the ambient overlay → too high; lava cavern taking minutes to warm 3 coarse cells → too low].

**Stability (explicit CFL).** Von Neumann bound for 2D 5-point FTCS: `alpha*dt/dx^2 ≤ 1/4`. With dx = COARSE = 8 fine cells and dt = HEAT_SUBSTEP/TICK_HZ = 4/60 s:

```
alpha_max = 0.25 * dx^2 / dt = 0.25 * 64 * 15 = 240 cells^2/s   [I: arithmetic]
AMBIENT_DIFF = 0.15  →  alpha = 144 cells^2/s  (60% of bound)   [I]
```

Safety margin covers the BASELINE_PULL term (adds `-BASELINE_PULL*T` to the diagonal; with 0.01 the combined update factor stays inside [0,1]) [I]. Sanity: front crosses one coarse cell in ~dx²/alpha ≈ 0.44 s ≈ heat wavefront ~18 fine cells/s [I: arithmetic] — a lava breach warms a room over seconds, not frames.

Under D4 the substep runs inside each chunk's phase job reading whatever neighbor values currently stand; the fixed 4-phase order + barriers make this a Gauss–Seidel-flavored sweep with a deterministic update order independent of worker count (D6 holds). Gauss–Seidel ordering only adds damping relative to Jacobi, so the CFL bound above remains the worst case [I: standard result].

**Boundary conditions.**
- *World edge:* Neumann zero-flux (mirror ghost: `T_ghost = T_edge`) on all four edges. Heat still leaves the world via BASELINE_PULL, which acts as the radiative loss term everywhere; no separate edge sink needed [S].
- *Chunk seams:* none semantically — the field is continuous; per-chunk storage is tiling. Cross-chunk neighbor reads index into the adjacent chunk's block.
- *Awake/sleeping seams:* a sleeping neighbor's coarse value is read as a Dirichlet value — its analytic-decayed value (§5.6.8) computed on read, without waking it. **Wake-on-gradient:** if `|T_awake − T_sleeping_neighbor| > WAKE_GRAD_K` during the substep, the sleeping chunk is queued to wake — otherwise heat could never propagate into sleeping territory. **WAKE_GRAD_K = 64 K** [S: range 16–128; falsifier: lava pool at a sleeping border fails to melt ice one chunk away → too high; idle map churns awake chunks thermally → too low].
- *Unallocated chunks (never generated):* read as `T_base` (Dirichlet at baseline) [S].

**Altitude lapse coupling.** Baseline field, evaluated per coarse cell:

```js
T_base(cx, cy) = T_biome(cx)                                   // §5.10 worldgen, K at surface
  + (cy > surfCy(cx)
      ? GEOTHERM_LAPSE * (cy - surfCy(cx))                     // below surface: warmer with depth
      : -LAPSE_COARSE  * (surfCy(cx) - cy));                   // above surface: colder with height
```

LAPSE = 0.5 K per 8 cells (constitution §4) = **LAPSE_COARSE = 0.5** K per coarse row [I: unit restatement of LAPSE]. **GEOTHERM_LAPSE = 1.0 K/coarse row** [S: range 0.25–4; falsifier: with 1.0, 2304-cell depth = 288 coarse rows → +288 K at bedrock ≈ 580 K ambient floor — deep rock glows near wood-ignition; if deep biomes should hold lava-adjacent ambient (~1000 K+) raise it, if deep ice biomes exist (Frostbed is a real terrain [V: official wiki]) the biome term must override locally]. **BASELINE_K = 290 K** [S: range 278–300]: the default temperate surface baseline — `T_biome(cx)` defaults to BASELINE_K absent a biome override; §5.10 L9's init profile and §5.4's snow-line/condensation derivations use this same constant, so worldgen init ≡ ambient baseline by construction. BASELINE_PULL couples the dynamic field to this profile: **BASELINE_PULL = 0.01** per substep [S: range 0.002–0.05; falsifier: a heated sealed room drifting back to baseline in <10 s → too high; abandoned burn sites staying hot for minutes → too low]. Time constant: HEAT_SUBSTEP/(BASELINE_PULL·TICK_HZ) ≈ 6.7 s [I: arithmetic].

### 5.6.3 Per-cell relax — energy-conserving coupling

Per-cell `temp` (bits 16–23, T_K = temp×8, D8/§2) is touched **only** during the movement sweep's visit to cells of awake chunks — no dedicated heat pass ever iterates the fine grid. The relax is a *transfer* between cell and ambient, not an assignment, so the pair conserves energy by construction and sources pump ambient automatically:

```js
// inside movement visit, after move resolution; m = matId, c = coarse index of (x,y)
const Ta = ambient[c];
const T  = ((w >>> 16) & 0xFF) * 8;                       // K
const dK = AMBIENT_RELAX * COND[m] * (Ta - T);            // K this tick; AMBIENT_RELAX=0.05 (§4)
// stochastic rounding across the 8 K quantum (else |dK|<8 stalls forever)
const q  = dK / 8;
let   n  = q | 0;
if (rng01(x, y, tick, STREAM_HEAT) < Math.abs(q - n)) n += Math.sign(q);   // D6 keyed RNG
if (n !== 0) {
  w = addTempSteps(w, n);                                 // clamp 0..255
  ambient[c] -= (n * 8) / CELLS_PER_COARSE;               // conservation: debit/credit ambient
}
```

`COND[m] ∈ [0,1]` is the §6.2.2 κ column ÷255 (anchors [S]: STONE ≈ 0.12, WATER ≈ 0.20, GOLD_DUST high, GLASS/WOOD low; AIR has NO per-cell temp — the zero-word invariant (§5.1.4) reads ambient directly, so AIR never relaxes). Settled cells pay one extra compare on the early-out path (`|Ta−T| < 8 → skip`) [I: ~1–2 ops].

Pinned sources rewrite their own temp after relax (see 5.6.4), so each visit leaks `AMBIENT_RELAX·COND·(T_src−Ta)/64` K into ambient — that leak *is* the source model; no separate injection pass.

### 5.6.4 Sources and sinks

| source | per-cell temp behavior | ambient effect |
|---|---|---|
| FIRE cell | pinned at **FIRE_TEMP_K = 1200 K** (temp byte 150) [S: range 900–1600; must exceed sand→glass? No — below 1873 K so open fire alone doesn't vitrify; falsifier: campfires making glass] | pumped via relax leak + combustion HEAT_YIELD (5.6.6) |
| LAVA cell | pinned at **LAVA_TEMP_K = 1500 K** [S: range 1473–2000; must be ≥ ore smelt 1473 K (§3) so in-world smelting works; falsifier: ore sitting in lava never converting] — pinned only in `LAVA_PINNED` mode, see 5.6.7 | pumped via relax leak |
| machines (§5.8 heaters, Thermal-Buffer analog) | write footprint cells' temp + direct ambient add, ledgered | direct |
| water/ice/snow | ordinary matter; quench events (5.6.6) clamp temps to 368 K (u8 46) — STEAM only via real boil ≥ 376 K (u8 47) | latent credits/debits (5.6.5) |
| sky/biome | — | BASELINE_PULL toward T_base |

### 5.6.5 Latent heat and phase boundaries (aux nibble counting, D8)

At a phase boundary the `aux` nibble (bits 12–15) counts 0→15 before the material flips (D8). This gives hysteresis (no flicker at the boundary) and models latent heat as 16 discrete energy quanta.

```js
// phase-boundary visit; runs in the same movement visit, after relax.
// PHASE[m] = { upK, upTo, upLatent, downK, downTo, downLatent } (table §6.2/§5.5)
function phaseStep(w, x, y, c) {
  const m = w & 0xFF, T = ((w >>> 16) & 0xFF) * 8, P = PHASE[m];
  let dir = 0;
  if      (P.upTo   !== undefined && T >= P.upK)   dir = +1;   // melt/boil/smelt
  else if (P.downTo !== undefined && T <= P.downK) dir = -1;   // freeze/condense
  else { const a = auxOf(w); if (a > 0) w = setAux(w, a - 1); return w; }   // left the boundary: decay progress by 1/tick (integrate, don't sample — §5.4.9's anti-flicker argument)

  const L     = dir > 0 ? P.upLatent : P.downLatent;           // cell-K, whole-cell latent heat
  const debit = dir * L / 16 / CELLS_PER_COARSE;               // K on ambient per increment

  // energy gate: melting stalls if ambient has been dragged below the phase point
  const gateK = dir > 0 ? P.upK - LATENT_STALL_BAND : P.downK + LATENT_STALL_BAND;
  if (dir > 0 ? ambient[c] < gateK : ambient[c] > gateK) return setTempK(w, dir>0 ? P.upK : P.downK);

  ambient[c] -= debit;                                         // melt debits, freeze credits
  const aux = auxOf(w) + 1;
  if (aux === 16) {
    w = makeCell(dir > 0 ? P.upTo : P.downTo, variantOf(w));   // flip; aux resets; ledger if species count changes (D11)
    w = setTempK(w, dir > 0 ? P.upK : P.downK);
  } else {
    w = setAux(w, aux);
    w = setTempK(w, dir > 0 ? P.upK : P.downK);                // clamp at phase point while counting
  }
  return w;
}
```

**Energy bookkeeping — yes, latent heat debits ambient.** Each of the 16 increments moves `L/16` cell-K between the cell's phase state and the coarse ambient (debit on melt, credit on freeze), while per-cell temp is clamped at the phase point for the whole transition. Consequences, all observable: a large ice sheet melting under lava self-limits — ambient sinks toward 273 K and the melt front stalls until diffusion resupplies heat (a real Stefan front); freezing water in a Frostbed-analog biome releases heat and slows further freezing. **LATENT_STALL_BAND = 16 K** [S: range 8–64; falsifier: melt/freeze flicker at the boundary → too small].

Latent magnitudes, in cell-K (1 cell-K = energy to change one cell by 1 K at unit heat capacity):

| transition | constant | value [S] | anchor / falsifier |
|---|---|---|---|
| ICE↔WATER | **LATENT_ICE** | 80 | real ratio L_f/c for water = 334/4.18 ≈ 80 K [I: physics]; falsifier: ice melting as fast as snow warms |
| WATER↔STEAM | **LATENT_BOIL** | 240 | real ≈ 540 K-equiv, gameplay-halved so lava boils ponds on visible timescales [S: range 80–540; falsifier: T2 mass-cycle rate wildly off §5.4 targets] |
| ORE_POWDER→melt (smelting gate) | **LATENT_SMELT** | 120 | [S: range 40–300] |
| LAVA↔SCORIA | **LATENT_LAVA** | 160 | [S: range 60–400; falsifier: water instantly skinning a whole lava lake → too low] |

Per-increment ambient hit: LATENT_ICE/16/64 ≈ 0.078 K [I: arithmetic]; melting all 64 cells of one coarse block of ice costs 80 K of ambient — the right order to stall against a ~1000 K lava gradient two coarse cells away [I].

Sand→glass (1873 K, §3) uses the same machinery with no down-transition (glass does not revert) — reaction row owned by §5.5.

### 5.6.6 Combustion

Note on ground truth: fire in the shipped game is tool/hazard-flavored (Flamethrower tool, Fire/Flame demo particle types [V: demo bundle]); burning transforms are discrete (Residue→Burnt Residue via flamethrower/lava/Thermal Buffer [V: official wiki]). COAL/OIL/ASH/SMOKE are not in the game (§5.2) — our combustible set is an [S] T1 extension; the game-faithful subset is the Residue chain: SLAG burns to BURNT_SLAG (matId 30, T3 extension — §6.3 ●slag_burn); the extension-free T1 base set terminates SLAG in generic ASH [S divergence, stated once in §6.3].

combustStep below IS the compiled implementation of §5.5.2's `combustion` template — the reaction compiler lowers burn rows to per-material parameters (BURN_P, IGNITE_K, HEAT_YIELD, SMOKE_P, ASH_P) and emits NO runtime RX rules for them: one engine, one progress nibble (`life`, never `aux`, which stays moisture on POROUS fuels). §6.3 lists the burn rows for the table's completeness only.

**Fuel model — life nibble as fuel gauge.** A combustible cell (`FLAMMABLE[m] ≠ 0`, column §6.2) uses `life` (bits 28–31) as *burn progress counting up* 0→15; the cell is consumed at 15. Counting up (not down from a fuel capacity) means unburned cells need no initialization — `life=0` is the virgin state [I: engineering necessity, life defaults to 0 at creation]. Effective fuel capacity is uniform (16 quanta); per-material burn *rate* differentiates materials.

**Oxidizer — adjacent-AIR count as O2 surrogate.**

```js
// combustion visit: cell is FLAMMABLE, runs during movement visit of awake cells
function combustStep(w, x, y, c) {
  const m = w & 0xFF, T = ((w >>> 16) & 0xFF) * 8;
  if (T < IGNITE_K[m]) return w;                       // §3 phase points: wood 573, coal 673, oil 523, slag 1073
  let o2 = 0;                                          // 4-neighborhood O2 surrogate
  if (mat(x, y-1) === AIR) o2++;
  if (mat(x, y+1) === AIR) o2++;
  if (mat(x-1, y) === AIR) o2++;
  if (mat(x+1, y) === AIR) o2++;
  if (o2 < IGNITE_O2_MIN) {                            // smother: buried fuel cannot burn
    return (rng01(x,y,tick,STREAM_FIRE) < 1/O2_STARVE_TICKS) ? setLife(w, max(0, lifeOf(w)-1)) : w; // cools off
  }
  const p = BURN_P[m] * o2 / 4;                        // burn rate scales with oxygen
  if (rng01(x, y, tick, STREAM_FIRE) < p) {
    w = setLife(w, lifeOf(w) + 1);                     // consume one fuel quantum
    ambient[c] += HEAT_YIELD[m] / CELLS_PER_COARSE;    // exothermic: credit ambient
    w = setTempK(w, Math.max(T, FLAME_K[m]));
    // byproducts into a random adjacent AIR cell (keyed pick, D6):
    if (rng01(x,y,tick,STREAM_FIRE2) < FLAME_SPAWN_P)      emitIntoAir(x, y, FIRE,  15 /*life=TTL*/);
    else if (rng01(x,y,tick,STREAM_FIRE3) < SMOKE_P[m])    emitIntoAir(x, y, SMOKE, 15);
    if (lifeOf(w) === 15) {                            // fuel exhausted → residue
      const ash = rng01(x,y,tick,STREAM_FIRE4) < ASH_P[m];
      w = makeCell(ash ? ASH : AIR, variantOf(w));     // ledger entry either way (D11)
      w = setTempK(w, FLAME_K[m]);
    }
  }
  return w;
}
```

**FIRE cells** (matId 22, the flame itself — gas-class ephemeral, EPHEM flag §5.2.2): occupy former AIR; `life` counts *down* from 15, −1/tick → TTL 15 ticks = 0.25 s per flame cell [I: nibble width / TICK_HZ]; rise per UPFLOW (§4); pinned at FIRE_TEMP_K; on visit, heat 4-neighbors directly: `temp_n = min(FIRE_TEMP_K, temp_n + FIRE_HEAT_STEP)` with **FIRE_HEAT_STEP = 64 K/tick** [S: range 16–128]. At life 0 → SMOKE (p = 0.3 [S]) else AIR.

**Propagation rate (derived, not a free constant):** a cold flammable neighbor at 300 K needs (IGNITE_K−300)/FIRE_HEAT_STEP ticks of flame contact — wood: (573−300)/64 ≈ 4.3 ticks — then starts consuming fuel at BURN_P; a line fire along a wood floor advances ~1 cell per 5–8 ticks ≈ **8–12 cells/s** [I: arithmetic from the above; falsifier for the constants: measured spread outside 2–30 cells/s reads as either inert or explosive].

Per-material combustion parameters (columns live in §6.2's table; exemplar rows [S], each falsifiable by burn-duration measurement — full-O2 burn time = 16/BURN_P ticks):

| m | BURN_P | burn time @o2=4 | HEAT_YIELD (cell-K/quantum) | SMOKE_P | ASH_P |
|---|---|---|---|---|---|
| WOOD | 0.12 [S] | ~2.2 s [I] | 40 [S] | 0.25 [S] | 0.25 [S] |
| COAL | 0.05 [S] | ~5.3 s [I] | 80 [S] | 0.10 [S] | 0.50 [S] |
| OIL | 0.30 [S] | ~0.9 s [I] | 60 [S] | 0.40 [S] | 0.00 [S] |
| SLAG | 0.08 [S] | ~3.3 s [I] | 30 [S] | 0.15 [S] | 1.00 [S] — always residue: BURNT_SLAG 30 in T3 (the Residue→Burnt Residue analog [V: official wiki chain], §6.3 slag_burn), ASH in the T1 base set |
| FUNGUS/SPORE | 0.40 [S] | ~0.7 s [I] | 10 [S] | 0.30 [S] | 0.05 [S] |

Whole-cell heat release: WOOD = 16×40 = 640 cell-K → +10 K on its coarse cell per burned cell [I: /64]; a 10-cell campfire lifts local ambient ~100 K before diffusion/pull — enough to sustain neighbors above 573 K, not enough to melt sand [I].

**Extinguish conditions** (reaction rows owned by §5.5; semantics here):
1. *Water contact:* WATER 4-adjacent to FIRE → FIRE cell → SMOKE (p 0.5 [S]) else AIR; the WATER cell → STEAM **only if** its temp ≥ 376 K (u8 47, the boil threshold) after quench exchange, else it stays WATER; surviving cells' temp clamped to 368 K (u8 46, one step below boil — `withTemp(w, 46)`) and ambient debited LATENT_BOIL/16/64 per steam conversion via the normal phase path [I: keeps D11 water closure — steam only from real boiling, §5.4]. Burning *fuel* cells doused the same way get temp := 368 K (u8 46, < every IGNITE_K), halting progress without erasing it.
2. *O2 starvation:* o2 < IGNITE_O2_MIN (=**1** [S: range 1–2]) → no progress; sustained starvation decays progress ~1 quantum per **O2_STARVE_TICKS = 8** ticks [S: range 4–30] — a smothered ember cools off.
3. *Fuel exhaustion:* life reaches 15 → ASH/AIR as above.
4. *Temp decay:* relax toward a cold ambient drags temp below IGNITE_K → burn halts; re-ignitable.

### 5.6.7 Smelting and slag

Real-game anchors: no furnace exists in the demo — heat paths are Flamethrower, environmental lava, EA Thermal Buffer; an EA Smelter makes Liquid Gold from Gold at ~2:1 [V: official wiki]. The Shaker's split — Wet Sand → 1 Residue + 25% chance of +1 Gold — is the game's only verified ore-refinement ratio [V: official wiki]. Ore→metal split ratios below are [S], anchored to that 25%.

**In-world (lava) path:** ORE_POWDER whose temp reaches 1473 K (§3) runs the 5.6.5 latent count (LATENT_SMELT); on completion:

```js
w = rng01(x,y,tick,STREAM_SMELT) < SMELT_GOLD_P ? makeCell(GOLD_DUST, v) : makeCell(SLAG, v);
```

**SMELT_GOLD_P = 0.25** [S: anchored to the Shaker's 25% gold rate [V: official wiki]; range 0.1–0.5; falsifier: in-world vs in-furnace yield divergence in the §6.10 harness]. Emergent and intended: GOLD_DUST (ρ 19300) sinks through LAVA (ρ 2700) per the §3 displacement rule and pools on the lava floor — dumping ore into lava becomes a crude gravity smeltery whose gold must be dug out hot.

**In-furnace path (T3, §5.8):** furnace machine intakes ORE_POWDER items at PORT_IN (D10), consumes fuel items (COAL: 16×HEAT_YIELD_COAL = 1280 cell-K each [I]) against a per-batch heat budget = 4×(sensible heat to 1473 K + LATENT_SMELT), and outputs deterministically **4 ORE_POWDER → 1 GOLD_DUST + 3 SLAG** [S: expectation-matched to SMELT_GOLD_P; falsifier: none in-game — no such machine exists in the demo [V]]. All in-furnace transforms are ledger entries (D11); in-world ones are cell rewrites. Same expected yield, different variance — furnaces are the "tamed" path, matching the game's chaos→order arc.

**Slag chain:** SLAG ignites at 1073 K (§3) and burns to BURNT_SLAG 30 in T3 (ASH in the T1 base set) with ASH_P=1.0 (table above) — the Residue→Burnt Residue analog; lava contact suffices (LAVA_TEMP_K 1500 > 1073), matching the wiki's lava-filled-Filter residue-burning trick [V: official wiki]. BURNT_SLAG then feeds the Kinetic-Press analog (§5.8, §5.9).

**Lava's own thermodynamics — two modes:**
- `LAVA_PINNED = true` (game-faithful, default for T3): lava temp pinned at LAVA_TEMP_K, never cools; matches "the amount of lava does not decrease" under water contact [V: official wiki]; only the Cryoblaster tool (§5.14) force-converts LAVA→SCORIA.
- `LAVA_PINNED = false` (physical, T1/T2): lava is finite heat; below **SCORIA_K = 976 K** (u8 122 — the §6.2.2 quantized value, single source) [S: range 800–1100; falsifier: lava lakes self-freezing at baseline ambient → too high] it runs the latent count (LATENT_LAVA) → SCORIA; SCORIA reheated past 1072 K (u8 134, §6.2.2 SCORIA hot row — the wide hysteresis gap is deliberate: crusts must not flicker at the freeze point) remelts → LAVA, giving the verified Scoria→Cinder→re-melt transport loop [V: official wiki] a temperature basis. Divergence listed in §6.11.

Snow+Lava→Scoria and Snow+heat→Steam rows: §5.5 [V: official wiki].

### 5.6.8 How heat avoids O(n): the five mechanisms

1. **Resolution**: diffusion runs on 1/64 of the cells (147,456 vs 9.4 M at WORLD_BIG) — 5.6.1 table.
2. **Substep**: coarse pass every HEAT_SUBSTEP=4 ticks → amortized 0.01–0.04 ms/tick [I: 5.6.1].
3. **Piggyback**: per-cell temp is read/written only inside the movement sweep's visit to awake chunks — zero dedicated fine-grid passes; settled cells pay one compare.
4. **Awake-only diffusion**: the coarse substep iterates awake chunks' 64 values only; sleeping neighbors are Dirichlet reads + wake-on-gradient (5.6.2).
5. **Compute-on-wake**: a sleeping chunk's ambient is not simulated at all. Its evolution is closed-form because, absent sources and with diffusion neighbors near the same baseline, each value just relaxes under BASELINE_PULL. On wake at tick `t_w` (slept since `t_s`), applied per coarse value before the chunk's first substep:

```js
const substeps = ((t_w - t_s) / HEAT_SUBSTEP) | 0;
T = T_base(cx, cy) + (T - T_base(cx, cy)) * Math.pow(1 - BASELINE_PULL, substeps);
// equivalently exp(-substeps * BASELINE_PULL) for small BASELINE_PULL [I]
```

The neglected term (inter-coarse-cell diffusion while asleep) is bounded: a chunk only sleeps when quiet — no sources — so its field is already near-baseline-smooth, and any residual seam step against an awake neighbor either stays < WAKE_GRAD_K (cosmetic, smoothed within a few substeps of waking) or triggers the gradient wake [I]. Per-cell temps in a woken chunk are *not* rewritten in bulk: if the chunk slept longer than **TEMP_SNAP_TICKS = 600** (10 s [I: /TICK_HZ]) [S: range 120–3600], the first movement visit lazily snaps each cell's temp to quantized ambient (one branch on the visit path); shorter sleeps keep stored temps and let normal relax reconverge. This also makes D15's cheap-tier "temp plane dropped, reconstructed from ambient" persistence rule (§5.13) exact for any save older than TEMP_SNAP_TICKS.

Budget roll-up at WORLD_BIG, ≤10% chunks awake (§5.12 target): coarse substep ≈ 230 awake chunks × 64 values ≈ 15k values/substep ≈ 0.01 ms; per-cell relax ≈ 2–5% of the movement pass; combustion/phase steps only on cells that are actually at a boundary. Heat total < 0.5 ms/tick worst case [I: sums of above estimates; verify in M1 harness §6.10].

## 5.7 Destructible terrain and rigid bodies

### 5.7.0 Ground truth

The shipped demo does grid-sampled collision, not polygon colliders: the bundle allocates a dedicated `obstacleImageData` SharedArrayBuffer plane sized w×h×4 alongside the frame SAB, plus an `obstacleBreakpoint: 100` config value — an obstacle raster with an alpha/value threshold, shared to whatever consumes collision on the main thread [V: demo bundle]. Player footprint is `playerSize {width:12, height:30}` [V: demo bundle], units are sim cells [I: world is 1280 cells wide and cellSize=4 is a pure render scale, so 12×30 cells = 48×120 screen px, plausible sprite size]. Whether Sandustry has true rigid bodies (rotating detached chunks) is almost certainly NO [I: no physics library in the 2.5 MB bundle, no polygonization/triangulation code found, and all moving matter is expressed as the 20 particle types — detached terrain appears as falling particles, "crumble" style]; Noita, by contrast, verifiably runs marching squares → Douglas-Peucker → triangulation → Box2D per terrain body with full recompute on damage [V: Noita GDC]. We therefore specify two tiers: **Tier A crumble** (Sandustry-faithful, cheap, default for all three derivatives) and **Tier B rigid bodies** (Noita-class, optional T1 fidelity flag, §6.8).

### 5.7.1 Solidity classes — the one collision query

Entity collision needs exactly one predicate per cell, derived from the §5.2 class column, precompiled at load into a 256-entry `Uint8Array collideClass` indexed by `matId`:

| collideClass | value | materials (per §3) | entity behavior |
|---|---|---|---|
| `CC_EMPTY` | 0 | AIR, FIRE, SMOKE, STEAM, CLOUD, SPORE | no collision |
| `CC_LIQUID` | 1 | WATER, OIL, ACID, LAVA | no collision; drag + buoyancy (§5.14 owns feel constants); LAVA also damage |
| `CC_POWDER` | 2 | SAND, WET_SAND, GRAVEL, DIRT, ORE_POWDER, GOLD_DUST, SLAG, SNOW, ASH, COAL, SEED, ICE?, see note | one-way solid from above; wadeable laterally (5.7.3) |
| `CC_SOLID` | 3 | BEDROCK, STONE, ORE_VEIN, GLASS, WOOD, SCORIA, FLUXITE, ICE, MACHINE band 240–255 | hard solid, all directions |

ICE is `CC_SOLID` when generated as terrain, but ICE created by freezing (§5.4) inherits terrain status too — one class per matId keeps the query branch-free; if a derivative needs "ice chunks you can push", give them a distinct matId `[S]`. Query:

```js
const cc = collideClass[grid[y*W + x] & 0xFF]; // matId = low byte (D2, §2)
```

One load + one index — no unpacking of the rest of the cell word. This is the entire "world collider": no polygon extraction is needed for entities at all [I: grid sampling beats maintained colliders whenever entity count is low (1 player + ~dozens of drones) and cells are cheap to read; Noita only polygonizes because Box2D bodies must collide against *something* polygonal — its player is also a Box2D body. Ours is not].

### 5.7.2 Swept-AABB entity collision against the grid

Entities (player 12×30 cells [V: demo bundle], drones ~8×8 `[S: range 4–16]`) are float-positioned AABBs moved with axis-separated sweeps sampled directly on the grid. Per tick: integrate velocity (GRAVITY = 0.06 cells/tick² (§4) [V: demo bundle]), then move X fully, then Y fully. Axis separation is exact for AABB-vs-grid and kills corner-clipping bugs at MAX_MOVE-scale speeds.

```js
const SKIN = 1/64;          // [S] cell fraction kept clear of contacts; range 1/256–1/8
const STEP_UP = 3;          // [S] auto-step height in cells; range 1–4;
                            // falsify: watch the real player mount single-cell ledges vs 3-cell ledges

// solidAt: is any cell in the AABB's leading edge >= threshold class?
function edgeBlocked(x0, x1, y0, y1, minClass) {           // cell-index ranges, inclusive
  for (let y = y0; y <= y1; y++)
    for (let x = x0; x <= x1; x++)
      if (collideClass[grid[y*W + x] & 0xFF] >= minClass) return true;
  return false;
}

function sweepX(e, dx) {                       // e: {x,y,w,h,vx,vy,onGround}
  const dir = Math.sign(dx);
  let remaining = Math.abs(dx);
  while (remaining > 0) {
    const step = Math.min(remaining, 1);        // ≤1 cell per sub-step: no tunneling
    const nx = e.x + dir * step;
    const lead = dir > 0 ? Math.floor(nx + e.w) : Math.floor(nx);        // leading column
    const y0 = Math.floor(e.y), y1 = Math.ceil(e.y + e.h) - 1;
    if (edgeBlocked(lead, lead, y0, y1, CC_SOLID)) {       // powders NOT solid laterally
      // try auto-step: is the column clear if we rise ≤ STEP_UP?
      let stepped = false;
      for (let s = 1; s <= STEP_UP; s++) {
        if (!edgeBlocked(lead, lead, y0 - s, y1 - s, CC_SOLID) &&
            !edgeBlocked(Math.floor(e.x), Math.floor(e.x + e.w), y0 - s, y0 - 1, CC_SOLID)) {
          e.y -= s; stepped = true; break;
        }
      }
      if (!stepped) {                                       // hard contact
        e.x = dir > 0 ? lead - e.w - SKIN : lead + 1 + SKIN;
        e.vx = 0; return;
      }
    }
    e.x = nx; remaining -= step;
  }
}
// sweepY symmetric; downward sweep uses minClass = CC_POWDER when e.vy >= 0
// (one-way powder floors, 5.7.3), CC_SOLID when e.vy < 0 (jump up through powder).
```

Cost: the player sweep touches ≤ (w+h) cells per sub-step, ≤ ~90 cells/tick at typical speeds — noise [I: arithmetic]. Sub-stepping at 1 cell bounds worst case at `|v|·(w+h)` reads; with entity speeds clamped to MAX_MOVE = 8 cells/tick (D3) that is ≤ 720 reads/entity/tick, still negligible for ≤ 64 entities `[S cap: range 16–256]`. Verdict stands: **no polygon world collider, ever, for entities** — swept AABB on `collideClass` is the whole system.

Grapple/projectile rays (§5.14) use integer DDA over the same predicate; identical query, different traversal — not restated here.

### 5.7.3 One-way powder, wading, burial

**One-way floors.** Powder (`CC_POWDER`) blocks an entity only when the entity is moving down (`vy ≥ 0`) AND its feet were at or above the powder surface last tick (`floor(prevY + h) ≤ y_cell`). This makes fresh sand piles walkable while letting the player jump up through a thin falling stream instead of head-bonking on individual grains [I: matches shipped behavior — the player visibly stands on loose sand and moves through falling matter]. Failing the one-way test, powder cells are traversable.

**Wading.** Lateral motion through powder is allowed but displaces it: for each powder cell overlapped by the leading edge during `sweepX`, eject the cell into the D9 particle list with a small velocity away from motion, at most `WADE_DISPLACE = 2` cells per tick per entity `[S: range 0–8; 0 = powder is a hard lateral wall; falsify by walking the real player into a sand pile — they push through slowly, they don't stop dead]`. Displacement exceeding the budget blocks like `CC_SOLID` — deep piles resist, shallow drifts don't. Ledger note: ejection is a grid→particle move, mass-neutral (D11 case b).

**Drag.** Liquid overlap scales entity velocity by a per-class factor and adds buoyancy from §3 densities; constants owned by §5.14.

**Burial (push-out rule).** After both sweeps, count solid/powder cells overlapping the AABB. If any `CC_SOLID` overlaps (terrain grew into the entity: freezing water → ICE, LAVA→SCORIA, machine placed on player):

```js
// once per tick while buried:
// 1. BFS from entity center over cells, radius BURY_SEARCH = 16 [S: range 8–32],
//    seeking nearest position where the full AABB fits (cheap: test candidate anchors
//    on the BFS frontier only).
// 2. Move toward it at BURY_PUSH = 2 cells/tick [S: range 1–4] — smooth extrusion, not teleport.
// 3. If still fully enclosed after BURY_TIMEOUT = 60 ticks [S] → teleport to found
//    position (or last-known-good position if BFS failed). Never kill via geometry. [S policy]
```

Powder-only burial skips the BFS: displace overlapping powder upward via the wading rule at `WADE_DISPLACE` and apply an upward bias `vy -= 0.02` cells/tick² `[S]` — the entity "swims" out of a collapse, which is exactly the failure feel a mining game wants [I: shipped game does not hard-kill buried players per player reports of digging out; exact mechanism unknowable — this is the [S] design]. Drones use the same rule; Digger drones additionally may delete the overlapping cells (they are licensed grid editors, §5.8).

### 5.7.4 Island detection — undermined terrain must fall

Terrain classes (`CC_SOLID` non-machine) are static and never move in the CA — so mining must actively detect disconnected islands or the world fills with floating ledges. Sandustry demonstrably drops undermined matter: terrain "soil" cell types (SandSoil, GoldSoil, SandiumSoil…) convert to their falling particle counterparts when disturbed, and detached matter falls as particles [I: demo bundle's cell/particle split — Sand/Gold/Sandium particles are the mobile twins of the *Soil cell types; plus gameplay: shakers/launchers operate on freed falling pixels]. Whether it does *connectivity* analysis (a floating stone bridge crumbles) or only *local* rules (a cell falls when unsupported below) is unknowable from outside; the local rule is cheaper and consistent with observed pixel-level crumbling [I]. We spec the full connectivity version because T1 needs believable structural collapse; the local rule is its degenerate `ISLAND_BUDGET=0` case.

**Anchoring rule.** A solid component is *anchored* iff it 4-connects to (a) any BEDROCK cell (matId 1), (b) the world edge row/column, or (c) a machine-band cell whose machine is itself anchored (machines are placed structures; treat as anchored `[S policy]`). Unanchored components detach.

**Incremental algorithm** — run only on edits, only near edits. Full-world connected components is O(W·H) and forbidden per tick; instead:

```js
// After any edit that REMOVES solid cells (mining, explosion, melt, acid):
// collect the edited cells' solid 4-neighbors as seeds, dedup, then per seed:
function checkIsland(seedX, seedY) {
  if (visitedThisTick(seedX, seedY)) return;
  const comp = [];                       // cell indices
  const stack = [[seedX, seedY]];
  let anchored = false, n = 0;
  while (stack.length) {
    const [x, y] = stack.pop();
    if (!isStaticSolid(x, y) || visited(x, y)) continue;
    markVisited(x, y); comp.push(y*W + x); n++;
    if ((grid[y*W+x] & 0xFF) === MAT.BEDROCK || x === 0 || x === W-1 || y === 0 || y === H-1)
      { anchored = true; break; }        // early-out: touched an anchor
    if (n > ISLAND_BUDGET) { anchored = true; break; }   // FAIL-SAFE: too big ⇒ assume anchored
    push4Neighbors(stack, x, y);
  }
  if (!anchored) detach(comp);           // Tier A or Tier B, below
}
```

`ISLAND_BUDGET = 8192` cells `[S: range 2048–65536; too low → large genuinely-floating slabs never fall (visible artifact: hovering bridges wider than ~90×90); too high → a single mining stroke under a mountain stalls the tick — falsify with the M-series harness, §6.10]`. The fail-safe direction matters: mis-classifying big islands as anchored is a cosmetic bug; scanning the whole mountain is a frame hitch. Amortization: seeds are queued and processed under a per-tick budget `ISLAND_MS = 0.5 ms` `[S: range 0.2–2]`; a queued seed whose cell got re-edited is re-validated on pop. `visitedThisTick` is a per-tick epoch counter over a scratch Uint32 plane allocated per touched chunk (sparse aux plane, D2) — no clearing pass.

Two refinements for T1 scale `[S]`: (1) chunk-level connectivity cache — per chunk, a label map + boundary-adjacency summary recomputed lazily on chunk dirty, so `checkIsland` traverses chunk summaries (≤ 2304 nodes at WORLD_BIG, D1) instead of cells once a flood leaves the edited chunk's 3×3 neighborhood; (2) edits that only ADD solid cells never require island checks (they can merge, never split).

### 5.7.5 Tier A — detachment by crumbling (Sandustry-style, default)

`detach(comp)` rewrites each cell in place to its *loose* twin, letting the ordinary CA (§5.3) and D9 particles do all the physics:

| static matId | crumbles to | tag |
|---|---|---|
| STONE 2 | GRAVEL 6 | [S] |
| DIRT 3 (as terrain) | DIRT 3 (powder behavior, same id — class flip only in engine terms: DIRT is already a powder; terrain-DIRT variants use ORE_VEIN pattern) | [S] |
| ORE_VEIN 7 | ORE_POWDER 8 | [S; mirrors game's Soil→particle twin pattern [I: demo bundle]] |
| WOOD 25 | WOOD splinters → D9 particles of WOOD, land as WOOD (stackable) | [S] |
| GLASS 24 | GRAVEL 6 + shard particles (cosmetic) | [S] |
| SCORIA 28 | SCORIA as powder-class chunks → maps to CINDER-like GRAVEL; game: Scoria destroyed → Cinders [V: official wiki] | |
| ICE 23 | SNOW 13 | [S: range — could equally stay ICE-as-powder; falsify by shattering real ice terrain] |
| FLUXITE 29 | FLUXITE powder (same id, particle route) | [S] |

Mechanism: for each cell, either flip matId in place (it now participates in the powder sweep next tick — D3 parity already prevents same-tick double-move) or, for `comp` sizes ≤ 512 cells `[S]`, eject straight into D9 particles with `vy = 0, vx = jitter` so the slab visibly *drops* as a coherent shower rather than eroding top-down. Cap ejections at remaining PARTICLE_CAP headroom; overflow stays as in-place matId flips (graceful). Cost: O(|comp|) writes, no geometry, no new data structures. Mass: case (a) in-place rewrites, ledgered per material (D11). All three derivatives ship this tier; T3 machines rely on it (undermining a gold vein feeds the shaker line, §5.8).

### 5.7.6 Tier B — true rigid bodies (optional, T1 fidelity flag)

For props and "the tower cracks and topples as one piece". Pipeline per detached component (and per placed prop), directly following the verified Noita recipe [V: Noita GDC] minus Box2D:

1. **Capture.** Copy `comp`'s cell words into a body-local pixel map `{x0, y0, w, h, cells: Uint32Array}` (tight bounding box, AIR = 0 elsewhere); clear the grid cells to AIR. Reject `|comp| > BODY_MAX_CELLS = 4096` `[S: range 1024–16384]` → fall back to Tier A crumble. Cap simultaneous bodies at `BODY_CAP = 64` `[S: range 16–256]`; overflow → Tier A.
2. **Contour: marching squares** over the body's solidity bitmap → closed loop(s) of boundary vertices (cell-corner resolution). Keep outer contour + holes ≥ `HOLE_MIN = 16` cells `[S]`; smaller holes are absorbed.
3. **Simplify: Douglas-Peucker**, `DP_EPS = 1.25` cells `[S: range 0.5–3.0; too low → hundreds of collision vertices per body (perf, jitter on flat ground); too high → visibly polygonal contact with pixel art overhanging the hull; falsify visually at 4× zoom and by contact-vertex count in the profiler]`. Typical yield: 4096-cell blob, raw contour ~260 verts → 20–50 verts [I: DP on pixel contours; matches Noita's usage].
4. **Triangulate: ear clipping** with hole bridging — needed only if the renderer draws bodies as meshes (WebGL2 path, §5.11); the physics below uses the simplified contour directly. O(n²) on n ≤ 50 verts — microseconds.
5. **Body state** (SoA, one struct-of-arrays for all bodies): `px, py, angle, vx, vy, ω` (Float32), pixel map ref, contour verts (local space), mass = Σ per-cell density (§3), moment of inertia from the pixel map (exact, one pass).

**Physics without Box2D** `[S design — no external physics lib per target stack, §0]`: semi-implicit Euler (GRAVITY, §4); collision = sample the *world grid* at each transformed contour vertex (`collideClass ≥ CC_POWDER`); penetrating vertices generate contacts (normal from the grid via 3×3 solidity gradient); resolve with sequential impulses, 4 iterations `[S: range 2–10]`, friction μ = 0.6 `[S]`, restitution 0 `[S]`. Body-vs-body collision: skip it entirely at first ship (`bodies collide with grid only` `[S policy]`; bodies are transient — they settle and re-rasterize within seconds, and pairwise SAT on ≤64 bodies is a later add). Powder under a body: contact vs `CC_POWDER` cells applies force AND ejects those cells via the wading rule — a slab crushes a sand pile realistically.

**Re-bake on damage.** Bodies can be shot/burned/dissolved: damage marks the body **dirty** (per-body flag + damaged-pixel bitmask); at end of tick, dirty bodies re-run steps 2–4 only (pixel map already updated in place); a damage split (flood fill inside the pixel map finds >1 component) spawns child bodies, each ≤ caps or crumbled. Only dirty bodies re-bake — never the whole set (Noita recomputes on damage too [V: Noita GDC]).

**Re-bake cost** `[S estimates, must be measured in M-series §6.10]`: marching squares O(w·h) ≈ 4096 cells → ~0.05–0.15 ms; DP on ~260 verts → <0.02 ms; ear clip ≤50 verts → <0.02 ms; inertia recompute O(w·h) → ~0.05 ms. **Total ≈ 0.1–0.3 ms per 64×64 body re-bake `[S: range 0.05–1.5 ms; falsified by profiling; if measured >1.5 ms the budget below is wrong]`.** Budget: `REBAKE_MS = 1.0` ms/tick `[S: range 0.5–3]`, ~3–10 re-bakes/tick; excess dirty bodies defer one tick (visual lag of one tick on a damaged chunk outline — invisible at 60 Hz).

### 5.7.7 Re-integration of settled bodies into the grid

A body is *settled* when `|v| < SETTLE_VEL = 0.02` cells/tick AND `|ω| < SETTLE_OMEGA = 0.002` rad/tick for `SETTLE_TICKS = 20` consecutive ticks `[S: ranges 0.005–0.1, 0.0005–0.01, 10–60; too eager → bodies freeze mid-teeter on a fulcrum; too lazy → bodies never re-enter the CA and heat/reactions bypass them — falsify by dropping a slab onto a single-cell pivot and onto flat ground in the harness]`. Then:

```js
function reintegrate(body) {
  // snap angle to nearest of {0, 90, 180, 270}° IF within SNAP_ANGLE = 8° [S: range 0–15;
  //   0 disables]. Rationale: pixel art rasterized at odd angles shreds into stair-step
  //   crumbs; near-axis snap preserves the chunk's identity. Beyond SNAP_ANGLE, rasterize
  //   rotated (nearest-neighbor) and accept the crumbs.
  for (each solid pixel (lx, ly) in body.cells) {
    const [wx, wy] = transformRound(body, lx, ly);
    const dst = grid[wy*W + wx], cls = collideClass[dst & 0xFF];
    if (cls === CC_EMPTY)            grid[wy*W + wx] = body.cells[ly*body.w + lx]; // matId, variant,
                                                                                   // aux, temp restored per-pixel
    else if (cls === CC_POWDER || cls === CC_LIQUID)
      { ejectToParticle(wx, wy, dst); grid[wy*W + wx] = body.cells[...]; }         // displace occupant (D9)
    else /* CC_SOLID collision */    ejectToParticle(nearestFree(wx, wy), body.cells[...]); // overlap loser
  }
  // rotation may map 2 source pixels to 1 dst (rounding): losers go to particles, ledgered — D11 c;
  // count MUST net to zero: pixels_in == cells_written + particles_spawned. Harness assert (§6.10).
  freeBody(body);
}
```

The restored cells carry their original full cell word (matId, `variant`, `aux`, `temp` — D2 field names), so a fallen ore slab is still ore with its color noise and heat; only `parity` is normalized to the current tick and `vel` cleared. Re-integrated cells are static-solid again and immediately eligible for island checks (a slab landing on a crumbling ledge cascades correctly).

### 5.7.8 Interaction with chunk system and threading

- Island seeds, Tier A `detach`, and re-bakes run in the tick's serial tail (S6, §6.4): under D4 on worker 0 after the 4th phase barrier with direct grid writes (no edit queues exist under D4 — all CA workers are parked); under D5 on the manager, with cross-stripe writes routed as compare-guarded ops to stripe owners — same channel as player mining edits (§5.12, §6.4.1).
- Tier B bodies live on the S6 serial-tail executor (worker 0 under D4; the manager under D5) [I: engineering necessity — they read the grid sparsely (contour samples) and write it rarely (re-integration); spreading them across CA workers buys nothing and costs seam logic]. Grid reads use the shared plane (D4) or the mirrored halo projection (D5); the ≤ MAX_MOVE staleness on D5 seams is invisible at body speeds ≤ a few cells/tick.
- A chunk overlapped by an active body is held awake (sleep veto flag) so powder keeps reacting under it (SLEEP_TICKS, §4).
- Entity sweeps read the grid directly on the main thread; under D5 the main thread's mirror is ≤1 tick stale — bounded error `≤ MAX_MOVE` cells, absorbed by SKIN + the burial rule [I].

### 5.7.9 Constants introduced here

| name | value | tag |
|---|---|---|
| SKIN | 1/64 cell | [S: 1/256–1/8] |
| STEP_UP | 3 cells | [S: 1–4] |
| WADE_DISPLACE | 2 cells/tick | [S: 0–8] |
| BURY_SEARCH | 16 cells | [S: 8–32] |
| BURY_PUSH | 2 cells/tick | [S: 1–4] |
| BURY_TIMEOUT | 60 ticks | [S] |
| ISLAND_BUDGET | 8192 cells | [S: 2048–65536] |
| ISLAND_MS | 0.5 ms/tick | [S: 0.2–2] |
| BODY_MAX_CELLS | 4096 | [S: 1024–16384] |
| BODY_CAP | 64 bodies | [S: 16–256] |
| HOLE_MIN | 16 cells | [S] |
| DP_EPS | 1.25 cells | [S: 0.5–3.0] |
| REBAKE_MS | 1.0 ms/tick | [S: 0.5–3] |
| SETTLE_VEL | 0.02 cells/tick | [S: 0.005–0.1] |
| SETTLE_OMEGA | 0.002 rad/tick | [S: 0.0005–0.01] |
| SETTLE_TICKS | 20 ticks | [S: 10–60] |
| SNAP_ANGLE | 8° | [S: 0–15] |

## 5.8 Automation layer

How machines coexist with the cellular grid: an entity layer for identity/state/recipes, footprint cells in the reserved MACHINE band for physics (D10). The shipped demo is datamined deeply enough that most of this section's ground truth is [V]; the load-bearing finding is that the game itself is a **hybrid** — structure entities *plus* machine cell types stamped into the matrix — not the pure-cell-type design its cell enum suggests. Machines operate directly on pixel matter: belts push resting pixels, the shaker rewrites wet sand in place, the pump deletes and rematerializes water cells around an abstract counter. Our design keeps all of those verified mechanisms and regularizes the representation.

### 5.8.0 Ground truth — the shipped machine layer [V: demo bundle]

**Two coupled representations.** The demo has 27 **structure** types (entity objects) and 10 machine-band **cell** types (matrix entries), linked by per-building stamp maps:

| structure enum (`d`, ids 1–27) [V: demo bundle] | | |
|---|---|---|
| ConveyorLeft 1, ConveyorRight 2 | Collector 16 | Grower 21 |
| ShakerLeft 3, ShakerRight 4 | FilterLeft 17, FilterRight 18 | SoundBox 22 |
| LauncherUp 5, LauncherLeft 6, LauncherRight 7 | SlidingFoundation 19 | Pipe 23, Pump 24, LiquidVent 25 |
| SplitterLeft 8, SplitterRight 9, Dropper 10 | VelocitySoaker 20 | Light 26, GloomEmitter 27 |
| Foundation 11, FoundationAngled/Triangle L/R 12–15 | | |

Machine-band cell types (subset of the 30-entry cell enum): Block, SlidingBlock, SlidingBlockLeft, SlidingBlockRight, ConveyorLeft, ConveyorRight, ShakerLeft, ShakerRight, VelocitySoaker, Grower [V: demo bundle]. Structures live in a spatial hash keyed by position snapped to `snapGridCellSize = 4` cells [V: demo bundle]; every shipped stamp map is exactly **4×4 cells** (one build tile, 16×16 screen px at cellSize 4) [V: demo bundle, JSON blob of 17 footprint maps]. The stamp legend maps small integers → cell types (0 Empty, 3 Block, 4/5 ConveyorLeft/Right, 6/7 ShakerLeft/Right, 8–10 SlidingBlock variants, 11 VelocitySoaker, 12 Grower) [V: demo bundle]. Representative stamps [V: demo bundle]:

```
conveyor-belt-left      shaker-left             splitter-left   velocity-soaker / grower
[4,4,4,4]  belt row     [4,6,6,6]  surface      [0,0,8,0]       [11,11,11,11]  1-row strip,
[3,3,3,3]  solid body   [3,0,0,0]  1-wide leg,  [0,0,0,8]       [ 0, 0, 0, 0]  nothing beneath
[3,3,3,3]               [3,0,0,0]  OPEN under-  [0,0,0,3]
[3,3,3,3]               [3,0,0,0]  frame        [0,0,0,3]
```

The shaker surface is one cell thick with an open region below — its outputs are gravity-sorted through that opening (5.8.5). Splitters/droppers are wedges and funnels of frictionless `SlidingBlock` cells — pure geometry, no code. **Structures with no stamp map at all** (Launcher, Collector, Filter, Pipe, Pump, LiquidVent, Light, SoundBox, GloomEmitter) exist only as entities on their snap tile and act through position checks and movement-authorization hooks [V: demo bundle — absent from the stamp JSON].

**Decoded mechanisms** (each read directly from the bundle):

| machine | decoded behavior [V: demo bundle] |
|---|---|
| Conveyor | imparts horizontal velocity ±`conveyorDefaultSpeed` = 0.05 cells/tick to Solid/Slushy/Wisp matter resting on the belt cells; the moved pixel's *upper neighbor*, if Solid/Slushy/Wisp, is belt-moved too, **recursively, cap 100** (logs "more than 100 distanceToConveyor") — whole stacks ride; belt push may pass cargo through Water/Steam/Lava cells via eager swap; cargo shifted past the belt end is flagged free-falling |
| Shaker | surface imparts ±0.005 cells/tick (10× slower than a belt); a WetSand pixel on the surface, **iff the cell 2 below the surface is empty**, is rewritten in place to Slag and with p = 0.25 a Gold pixel is spawned at (x, y+2) — inside the open under-frame, whence it falls; blocked under-cell ⇒ no transform (wet sand waits) |
| Filter | surface imparts ±0.005 like a shaker; passage is an *authorization predicate* on movement into the structure's tile: config `{mode: "allow"\|block, elementType: type or ARRAY of types, density?: minimum}` — matched pixels traverse the tile, others are blocked; diagonal entry is always denied |
| Collector | authorization predicate hard-codes Gold-only entry; collected amount is posted worker→main (`Collector` message: amount + position) and credited to `store.resources.gold` |
| Launcher | any particle at the launcher's tile gets velocity set: Up `{x:0, y:−U(32.4,44.4)}` cells/s; Left/Right add `x: ∓U(32.4,44.4)` with independently drawn components (= 0.54–0.74 cells/tick, written `0.54*60` in source); gated by a global `machineryEngine.runLaunchers` flag |
| Pump+Pipe+Vent | fully abstract (5.8.4): pipes are connectivity only — the pump entity holds `data.connectedVents` (list of vent positions) and an integer `data.waterBuffer`; per run: demand = count of *empty* cells in each vent's interior 2×2 window; supply = buffer, then Water cells deleted from the pump's own interior 2×2 window; emission = Water cells materialized into randomly shuffled empty vent slots; overflow parks in `waterBuffer`; **only the Water type is pumped** |
| VelocitySoaker | 1-row strip of cells that absorbs incoming particle velocity (momentum sink) |
| Grower | 1-row strip of growth-surface cells (Planter-Box precursor; EA recipe under 5.8.2) |
| GloomEmitter | hazard source: emits Gloom from stored emitter positions every 2000 ms |

**Scheduling.** Machinery does not run inside the per-cell CA sweep. A trigger table drives it at fixed intervals with accumulators: main-thread tasks Pump **500 ms**, EmitGloom **2000 ms**, Autosave 300 s, and `PingPumpChunksFIX` **10 s** — a literal workaround task that pings the chunk under every pump so sleeping chunks don't starve pumps [V: demo bundle]. Worker-side task ids ConveyorBelts, Shakers, UpdateMachinery exist in the shared enum, and belts are grouped per thread column (`conveyorBeltsGroupedByX`); their intervals and the shaker task body live in the un-datamined worker chunk (336) — unknowable here; our [S] equivalents below. Cross-thread cell edits from machinery are shipped to the owning thread as `QueueSetCell` ops carrying an *expected current type* as a compare guard; structures sync via `AddStructure` / `UpdateStructure` / `RemoveStructuresBetween` / `RunConveyorBelts` messages [V: demo bundle]. A `Shake` pseudo-particle type sits in the particle enum for shaker agitation [V: demo bundle]; its injection code is in the worker chunk — mechanism unknowable, our design in 5.8.5.

### 5.8.1 Our representation — entity objects over MACHINE-band cells (D10)

**Spec.** A machine is an entity record; the grid holds only its *physical* cells:

```js
machine = {
  id: u16,                       // 1-based; 0 = none in the index plane
  type: u8,                      // catalog row (5.8.2)
  x0, y0, w, h,                  // CLAIM rect, snap-aligned (SNAP_GRID=4 cells [V: demo bundle snapGridCellSize])
  dir: 0|1,                      // left/right — entity state, NOT encoded in matId (contra the game)
  stamp: ref,                    // per-type cell template: which claim cells get band matIds (may be sparse [V: shaker])
  ports: [{dx, dy, kind: IN|OUT, accept: matMask}],   // declared exchange cells
  buf: Uint16Array(perType),     // cell-quanta counters, D11 ledger store; per-type slot→matId map declared in the 5.8.2 catalog (fixed order — hashable, §6.10)
  cfg: {},                       // filter mode/list, logic wiring, recipe selection
  state: {phase: f32, heat: u8, jam: bool, netId: u16} // belt phase accumulator, power net, …
}
```

- **Claim vs stamp.** The claim rect (D10's "axis-aligned cell rectangle") reserves build space on the SNAP_GRID lattice — two claims never overlap. Only the stamp's cells are written into the grid with band matIds; unstamped claim cells stay AIR and simulate normally (the demo shaker's open under-frame is the existence proof [V]). Rectangles for collision/ownership, sparse cells for physics.
- **Band assignment** (extends the D10 ids; §5.8-owned): 240 `MACHINE_HULL`, 241 `BELT_SURFACE`, 242 `PIPE_WALL`, 243 `PIPE_BORE`, 244 `PORT_IN`, 245 `PORT_OUT` (constitution §3), plus 246 `SLIDE_SURFACE` (frictionless — resting powder's REPOSE forced to 0, always slips; the game's SlidingBlock [V-anchored]), 247 `SOAK_SURFACE` (D9 particles reinsert with velocity zeroed), 248 `PRESS_ANVIL`, 249 `GROW_SURFACE` [all four S]. 250–255 reserved.
- **Boundary rules (the whole contract).** (1) CA: every band cell is `CL_STATIC` (§5.3.0) — never moves, never swapped, ρ treated as ∞ (§5.2 row 240–255); matter rests on it, liquids pool against it, an 8-connected stamp seals per §5.3.6a. (2) Reactions/heat: band cells conduct temperature but never transform (§5.2; machine heat writes per §5.6). (3) **Only PORT cells create or delete matter**, and only during the machine phase: `PORT_IN` deletes a matching adjacent/overlapped cell and credits `buf` (+ledger); `PORT_OUT` debits `buf` and writes a cell into AIR (D10, D11). One op, one phase, one owner — the §5.4 L8 rule generalized to every machine. (4) Tools cannot dig band cells (hardness 255, §5.2); demolition removes the entity, restores stamped cells to AIR, and flushes `buf` either as spawned cells at the claim or as ledgered destruction — never silent loss (D11).
- **Index.** `machineIndex: Uint16Array(W/SNAP_GRID × H/SNAP_GRID)` — machine id per snap tile (WORLD_BIG: 1024×576×2 B = 1.2 MB [I: arithmetic]). Every kernel that needs "which machine is here" (belt cargo scan, port ops, filter predicate, launcher boost, press anvil test) resolves cell→tile→entity in O(1). This replaces the game's string-keyed spatial hash [V] with a flat plane.
- **Machine phase & threading.** Machines run every tick in a **serial phase after the CA movement phases** (§5.4.1 order item 3; full tick order §6.4), iterating the machine list in id order. Under D4 the phase runs in the serial inter-tick window after the tick's 4th phase barrier (all CA workers parked), on one executor (worker 0), writing directly via put() — no op-lists and no chunk ownership exist under D4 (§6.4 S5). Under D5 the manager executes it, and cross-stripe cell edits ship to stripe owners as compare-guarded op-lists — the game's `QueueSetCell`+expected-type pattern [V], kept (the cell may have changed since the decision; a failed guard voids the op and its ledger entry). Determinism: fixed id-order iteration + keyed RNG `rnd(mx, my, tick, STREAM_MACHINE)` (D6; stream registry §5.1) — no shared RNG state, so worker count cannot perturb a shaker's gold rolls.
- **Machine liveness vs chunk sleep.** The machine list is iterated unconditionally — machines are never subject to chunk sleep; their *writes* wake chunks through `put()`/`wake()` (§5.3.6c), and intake reads are cheap rect scans. This deletes the failure class the game patched with `PingPumpChunksFIX` [V: demo bundle]: a pump over a still (sleeping) pond stalls unless something pings its chunk every 10 s. §5.15 catalogs the class; our fix is structural, not a timer.

**Why not the game's pure-cell-type surface encoding?** (a) *matId budget*: the demo burns 10 cell-enum entries on 4 machine kinds because direction and role are baked into the type (ConveyorLeft vs Right…) [V]; T3's roster (5.8.2: ~24 kinds × directions × marks) would exhaust and churn the 8-bit space, while the band's 16 fixed role-ids never grow. (b) *State needs an entity anyway*: the game proves it — filter config, `waterBuffer`, `connectedVents` live on structure objects, not cells [V]; a cell word cannot hold a whitelist. (c) *Ports and audits*: D11 wants buffers as first-class ledger stores with save/merge semantics; per-entity counters give that for free. **Why not pure entities (no band cells)?** The CA's inner loop must see machine surfaces at per-cell resolution — matter rests on belts, seals against hulls, and reacts at anvils *during the sweep*; an entity-rect lookup per cell-visit would put a hash probe in the hottest loop. Stamped band cells make "is this solid?" the same one-byte read as STONE. The demo reached the same conclusion from both ends — entities for behavior, stamped cells for contact — which is precisely D10; we differ only in moving *all* per-direction/per-role variation out of the type space and into the entity.

### 5.8.2 Machine catalog

Footprints: demo machines all claim 1 snap tile = 4×4 cells [V: demo bundle]; EA machines' sizes are not datamined — [S] with ranges (observable: count build-grid squares in any EA screenshot/video frame). Rates in cells (=units, D10) per second at TICK_HZ=60. "open" = operates on free matter at its surface, no buffer; "ported" = explicit `buf` + PORT cells.

| machine | src | claim (cells) | physical cells (stamp) | ports | rate | buffer | function / recipe |
|---|---|---|---|---|---|---|---|
| Conveyor L/R | [V: demo] | 4×4 | 1 row BELT_SURFACE + 3 rows HULL | open | CONVEYOR_SPEED 0.05 c/t [V] → carry 1 cell / 20 ticks; flux ≈ 3·stack cells/s [I: arithmetic] | — | lateral transport of resting Solid/Slushy/Wisp matter [V] |
| Conveyor Mk2 | [V: wiki "faster"] | 4×4 | same | open | CONVEYOR_SPEED_MK2 = 0.1 c/t [S: 0.075–0.2; observable: side-by-side race in-game] | — | as above |
| Shaker L/R | [V: demo] | 4×4 | surface row (3 shaker + 1 belt cell), 1-wide leg, open under-frame | open | limited by inflow; surface speed 0.005 c/t [V] ⇒ dwell ≈ 600 ticks = 10 s across 3 cells [I: arithmetic] | — | WET_SAND → SLAG in place + p=GOLD_P=0.25 GOLD_DUST spawned 2 below [V: demo]; under-cell occupied ⇒ stall [V] |
| Launcher Up/L/R | [V: demo] | 4×4 | HULL block [S: no stamp datamined] | open | per-particle, on contact | — | sets particle v = 0.54–0.74 c/t up (±lateral) [V]; single-boost apex v²/2·GRAVITY ≈ 2.4–4.6 cells [I: arithmetic] ⇒ shafts re-boost per launcher pass; matter exits as D9 particles |
| Splitter L/R | [V: demo] | 4×4 | 2 SLIDE_SURFACE diag + 2 HULL | open | passive | — | wedge; deflects falling streams sideways (geometry only) |
| Dropper | [V: demo] | 4×4 | SLIDE_SURFACE funnel, 2-wide throat | open | passive | — | hopper; narrows a falling stream |
| Foundation family | [V: demo] | 4×4 | full/triangular HULL | — | — | — | placed terrain; SlidingFoundation = all SLIDE_SURFACE |
| VelocitySoaker | [V: demo] | 4×4 | 1 row SOAK_SURFACE | open | per-particle | — | zeroes particle velocity on landing (D9 reinsertion hook) |
| Filter L/R | [V: demo] | 4×4 | 1 row BELT_SURFACE-slow [I: imparts 0.005 like shaker [V]] | selective | pass at surface speed | — | authorization predicate: allow/block one type or list, optional min-density [V: demo]; diagonal entry denied [V] |
| Kinetic Press | [V: wiki] | 8×8 [S: 4–12 sq; observable: build grid] | PRESS_ANVIL top row + HULL | open | per-impact | jam pile (physical) | BURNT_SLAG (30, Burnt Residue — T3 extension §5.9.2) impacting anvil at v ≥ PRESS_MIN_V → GOLD_DUST + SEED [V: wiki recipe, our matIds]; slow arrival rests and jams [V: wiki] (5.8.5) |
| Planter Box (Grower) | [V: demo+wiki] | 4×4 | 1 row GROW_SURFACE | selective | 1 flower / PLANTER_GROW_S = 30 s [S: 10–120; observable: stopwatch a flower] | 1 growing slot | wet SEED → flower: Moss stem + head of 4 Amethelis + 1 Gold [V: wiki]; our mapping: 3 FUNGUS stem cells + 4 heads + 1 GOLD_DUST — heads = AMETHELIS 32 in the T3 extension set (the §5.9 R13/R15 chains require it), SPORE in the canonical-set fallback [S]; footprint passes only GOLD_DUST + heads (self-harvest) [V: wiki, pattern = filter predicate] |
| Collector | [V: demo] | 4×4 | HULL shell, PORT_IN mouth | GOLD_DUST-only [V] | contact-instant [V: message credit] | bank (∞; §5.9 currency) | banks gold; loose gold is not currency [V: wiki]; ≈16/block capacity claim is [U: JP guide] — we use unbounded bank, cap is §5.9's call |
| Pump | [V: demo] | 4×4 | HULL + 2×2 PORT_IN face [V: interior window] | liquid in | R_PUMP = 8 cells/s (= 4 per 500 ms window) [I: arithmetic from [V] 2×2 @ 2 Hz]; ours smoothed 0.133 c/t accumulator | shares network FIFO | intake predicate: liquid ∧ matId ≠ LAVA [V: wiki unpumpable; demo pumps Water only [V]] |
| Pipe | [V: demo] | segments, non-physical | none (drawn overlay; PIPE_WALL/BORE only if player routes through matter [S]) | — | — | network FIFO PIPE_BUF = 64 quanta [S: 16–256] | pure connectivity [V: demo `connectedVents`]; PipeRemover tool exists [V: demo] |
| Liquid Vent | [V: demo] | 4×4 | HULL + 2×2 PORT_OUT face [V] | liquid out | ≤ R_VENT = 8 cells/s per vent [I: arithmetic, 2×2 empty-slot demand @ 2 Hz] | — | demand-driven: emits only into empty cells [V: demo] |
| Thermal Buffer | [V: wiki, EA] | 4×4 [S] | BELT_SURFACE + heated HULL | open | at belt speed | — | burns residue in transit: SLAG→BURNT_SLAG on contact (§6.3 slag_burn), temp write per §5.6 (machine heat row) |
| Flux Emanator | [V: wiki, EA] | 4×4 [S] | HULL + GROW_SURFACE | open | EMANATE_P = 0.002 /adjacent-cell/tick [S: 1e-4–1e-2; observable: bloom radius growth rate] | — | converts adjacent Voidbloom-analog cells → FLUXITE, radial growth [V: wiki behavior]; "one per factory" [U: forum] — §5.9 gate |
| Smelter | [V: wiki, EA] | 8×8 [S] | HULL + PORT_IN top + PORT_OUT bottom | ported | SMELT_RATE = 1 cell/s [S: 0.5–4] | in 16 / out 16 [S] | GOLD_DUST → liquid gold at ≈2:1 [V: wiki]; needs heat or Energy [S] |
| Florinol Battery | [V: wiki] | 4×4 [S] | HULL | power | charge/discharge (5.8.8) | BATTERY_CAP = 16 energy/tile [V: wiki] | storage node |
| Steam Turbine | [U: needs EA confirmation; 'Depleted Steam' gas name V: official wiki] | 8×8 [S] | HULL + PORT_IN steam | power | TURBINE_RATE = 2 STEAM cells/s [S: 1–8] × ENERGY_PER_STEAM = 1 [S] | small steam buf | STEAM in → energy + Depleted-Steam gas out [V: wiki names]; exhaust maps to SMOKE or a T3-registered matId, ledgered (D11) |
| Block / Lights / SoundBox | [V: demo] | 4×4 | HULL / none / none | — | — | — | generic solid; lighting (§5.11); toy |
| GloomEmitter | [V: demo] | 4×4 | HULL | open | 1 emission / 2 s [V: demo task] | — | world hazard source (world-side machine, same primitives) |
| Sensors / logic (buffer, toggle, repeater, Boolean gates) | [V: wiki index] | 1 tile each [S] | none (overlay) | signal | evaluated once per tick [S] | 1-bit state | sensor = count(matId∈mask within rect) ≥ threshold [S; demo has a world-authored sensor layer + `mainSensorCache` [V: demo]]; outputs enable/disable machines, toggle door stamps (HULL↔AIR, mass-neutral) |
| Hauler / Digger drones | [V: wiki+demo tools] | none — free agents, not grid machines | none | mobile ports | DRONE_SPEED = 30 cells/s [S: 10–60] | DRONE_CAP = 64 cells [S: 16–256] | Hauler: player-drawn pickup→dropoff route; waits at pickup until full [V: wiki EA]; pickup rect = mobile PORT_IN, dropoff = PORT_OUT — same delete/credit op, same ledger. Digger: mobile dig tool; cells → loose powder or drone buffer, as §5.14 digging |

Player Grabber/Vacuum are the manual ends of the same primitive — Vacuum = handheld PORT_IN into player inventory, Grabber = bulk cell pickup; §5.14 owns their feel, 5.8.7 owns their accounting.

### 5.8.3 Belt physics — surface cells imparting lateral motion

The game's model, kept: belts do not contain items; they shove the pixels physically resting on them, stack and all [V: demo bundle, 5.8.0]. Integration with §5.3: cargo *arrives* and *departs* by normal CA motion (falls onto BELT_SURFACE, settles per §5.3.3, free-falls off the end); the machine phase provides only the lateral shove. Grid cells carry no horizontal velocity (D2/D9), so the fractional speed lives in the **entity** as a phase accumulator — one accumulator per belt, so all cargo on a belt moves coherently on the same tick.

```js
// machine phase, per belt entity b (id order). dir = ±1.
function beltTick(b) {
  b.state.phase += b.speed;                       // CONVEYOR_SPEED / _MK2 / SURFACE_SPEED_SHAKER
  if (b.state.phase < 1) return;                  // sub-cell: nothing to do this tick
  b.state.phase -= 1;                             // carry: shift cargo 1 cell in dir
  // iterate surface cells FRONT-most first (dir=+1 ⇒ right-to-left source order is x descending)
  for (const s of surfaceCellsFrontFirst(b)) {
    // cargo column: contiguous rideable stack directly above the surface cell
    let h = 0;
    while (h < BELT_STACK_H && rideable(grid[s - (h+1)*W])) h++;   // CL_POWDER | slushy | wisp (game moves these classes [V])
    for (let k = h; k >= 1; k--) {                // top-down within the column so shifts don't self-collide
      const src = s - k*W, dst = src + b.dir;
      const wd = grid[dst], md = M(wd);
      if (md === 0)                    { put(dst, grid[src]); put(src, AIR_WORD); }
      else if (CLASS[md] === CL_LIQUID || CLASS[md] === CL_GAS)
                                       { put(dst, grid[src]); put(src, wd); }     // eager swap — game pushes through Water/Steam/Lava [V]
      else break;                      // solid ahead: this column STALLS (backpressure, 5.8.6); lower cells too
    }
  }
}
```

- **Rates.** CONVEYOR_SPEED = 0.05 cells/tick [V] ⇒ one carry per 20 ticks, 3 cells/s of surface travel [I: arithmetic]; per-lane mass flux = 3 × stack height cells/s. Shaker/filter surfaces use SURFACE_SPEED_SHAKER = 0.005 cells/tick [V: demo bundle] ⇒ one carry per 200 ticks (the dwell-time design, 5.8.5). The game's own carry cadence is set by its worker-side task interval (un-datamined); only the average speed is authoritative.
- **Stack cap.** BELT_STACK_H = 8 [S: 4–16; game recursion cap is 100 [V], absurdly generous — falsifier: piles taller than the cap visibly shear, tune up if that reads wrong]. Matter above the cap isn't shoved; it rests on moving matter and shears off naturally via §5.3.3 slip.
- **Write discipline.** All writes go through `put()` (parity-stamped, wakes chunks). The machine phase runs after the sweep, so stamps are consumed by *next* tick's parity flip — no double-moves, no CA interference. Max displacement 1 cell/tick ≤ MAX_MOVE ✓; D4/D5 op routing per 5.8.1.
- **End of belt.** The shifted cell lands over AIR beyond the last surface cell and simply falls next tick (§5.3.3); at speed ≥ 1 would-be cells/tick it would instead exit as a D9 particle — moot at 0.05–0.1. Launchers *do* emit via D9: they act on particles at their tile, setting continuous velocity [V], and a 0.54–0.74 cells/tick boost buys only ≈2.4–4.6 cells of apex against GRAVITY = 0.06 [I: arithmetic] — shafts work by repeated boosts as matter passes successive launcher tiles, matching "ejects at the highest point" [V: wiki] without any teleport.

### 5.8.4 Pipes — abstract graph, cell-quanta buffers, contamination

The game's liquid logistics is *already abstract* — decoded end-to-end in 5.8.0: pipes are a connectivity list, the pump holds an integer `waterBuffer`, cells are deleted at the pump face and rematerialized at vent faces, demand-driven (empty vent cells pull), with a compare-guarded queued write per cell [V: demo bundle]. We keep the shape and generalize it to multiple liquids under D11.

```js
// One pipe NETWORK = union of pumps, vents, pipe segments (union-find on placement).
// Shared buffer = FIFO ring of cell words (matId + aux + temp preserved), capacity PIPE_BUF.
function pumpTick(net) {                          // machine phase, per network, id order
  for (const p of net.pumps) {
    p.acc += R_PUMP / TICK_HZ;                    // 0.133 cells/tick smoothed (game: 4-cell bursts @ 2 Hz [V]; burstiness is the one divergence, §6.11)
    while (p.acc >= 1 && !net.fifo.full()) {
      const c = scanPortIn(p);                    // first liquid cell in the 2×2 PORT_IN face
      if (c === -1) break;                        // nothing to pump: acc holds (no banking of absent supply)
      const w = grid[c];
      if (M(w) === LAVA) continue;                // unpumpable [V: wiki]; predicate, not damage [S: range {reject, damage-pump}; observable: pump lava in EA, see if pump breaks]
      net.fifo.push(w & 0x00FFFFFF);              // full word minus parity/vel: species+aux+temp survive transport
      put(c, AIR_WORD);                           // delete + credit: ONE op, one phase, one owner (D11, §5.4 L8)
      ledger.destroy[M(w)]++; ledger.pipeIn[M(w)]++;   // buffer is a ledger store; closure per §5.4.1
      p.acc -= 1;
    }
  }
  for (const v of net.vents) {                    // demand-driven: emit only into AIR (game requires empty [V])
    v.acc += R_VENT / TICK_HZ;
    while (v.acc >= 1 && !net.fifo.empty()) {
      const slot = scanPortOutAir(v);             // empty cell in the 2×2 PORT_OUT face
      if (slot === -1) break;                     // no room: FIFO holds → upstream pumps stall when full (backpressure)
      const w = net.fifo.shift();
      put(slot, w | freshParityVariant());        // materialize; debit + create, ledgered
      ledger.create[M(w)]++; ledger.pipeOut[M(w)]++;
      v.acc -= 1;
    }
  }
}
```

- **Contamination.** The FIFO carries whatever entered, in order — a line fed water then oil emits water then oil (slug flow). Mixed lines are legal and produce contaminated output, as in the game [V: wiki "mixed-fluid lines allowed → contamination problems"]. Rejected cheaper model — per-species counters with proportional emission — because it launders ordering: two liquids alternately fed would emit as a homogenized blend, visibly wrong against slug behavior [I: model comparison; observable: feed A,A,B and watch emission order]. FIFO cost: PIPE_BUF × 4 B = 256 B/network at 64 [I: arithmetic].
- **Rates.** R_PUMP = R_VENT = 8 cells/s (0.133 cells/tick) [I: arithmetic from the game's verified 2×2 window @ 500 ms task]. Sustainable intake is further bounded by refill: ≈ min(R_PUMP, DISPERSION_WATER × aperture) (§5.4 T24 [I]).
- **Water closure.** Pipe FIFOs and machine `buf` water are terms in the §5.4.1 closure equation (16 u per WATER cell, SAT_CAP); every push/shift above is one ledger line, so the §6.10 invariant audits transport for free (D11).

### 5.8.5 Density separation — the signature mechanic

**Shaker anatomy [V: demo bundle].** One 4-cell surface: 3 shaker cells + 1 belt cell at the exit end; 1-wide support leg; open frame beneath. Recipe on contact: WET_SAND → SLAG in place, p = GOLD_P = 0.25 of one GOLD_DUST *spawned two cells below the surface*, inside the open frame — it free-falls out the bottom while the slag crawls along the surface at 0.005 cells/tick toward the belt cell and off the top edge [V]. The recipe is gated on the under-cell being empty [V] — a blocked gold path stalls the whole machine (verified backpressure primitive, 5.8.6). Cell count: 1 in → 1 + 0.25 out; the quarter-gold is a ledgered creation (D11) — the game's economy runs on this mass source [V behavior, our accounting].

**Why stochastic settling makes it work.** The demo shaker *teleports* its gold through the surface; the general mechanic the game sells ("all resources have a specific gravity… heavy gold sinks, light residue floats" [V-ish: JP guide + wiki]) is stratification, and our engine gets it from one rule: the §5.3.1 density swap (RHO_SCALE = 2000, §3 — formula owned there). Stratification needs *agitation* — a settled mixed pile is frozen because resting cells stop testing swaps (§5.3.1 wakefulness note). Agitation = re-fluidization: give bed cells fall-attempts so inverted pairs keep re-rolling `P_swap`.

**Agitation injection.** The game reserves a `Shake` pseudo-particle for this [V: demo bundle enum]; mechanism un-datamined (worker chunk) — one line, and ours: the generalized shaker's surface writes the §5.3.2 liquefaction field into the bed each tick — every cell within SHAKE_DEPTH = 4 cells [S: 2–8] above the surface gets `vel = max(vel, 1)` with probability F_AGIT = 0.25 per tick [S: 0.05–0.5]. A `vel > 0` supported powder cell runs repose at 1 and re-attempts sinking (§5.3.2/§5.3.3) — that *is* shaking, reusing the impact machinery verbatim; no new mover code. (Equivalent [S] alternative: spawn short-lived SHAKE particles that collide-and-nudge, closer to the game's letter, more cost, same statistics.)

**Dwell time vs purity.** A heavy grain (ρ_h) in an agitated bed of lighter medium (Δρ = ρ_h − ρ_med) drifts down at u = F_AGIT · min(1, Δρ/RHO_SCALE) cells/tick [I: each agitated tick grants one swap trial]; with re-mixing, exit through a bed of depth D is approximately memoryless:

```
purity(t) ≈ 1 − exp(−t/τ),   τ ≈ D · RHO_SCALE / (F_AGIT · Δρ)  ticks   (Δρ < RHO_SCALE; else τ = D/F_AGIT)
t99 = ln(100) · τ ≈ 4.6 τ
```

[S: model; falsifier in §6.10 — drop a 50:50 GOLD_DUST/SLAG column into an agitated D=8 bin, fit exp to the fraction-unsorted curve; fitted τ off by >2× ⇒ retune F_AGIT; separation completing in <5 ticks ⇒ RHO_SCALE too low (the §3 "instant unnatural sorting" failure); no separation at 10× t99 ⇒ too high.]

| pair (§3 densities) | Δρ | u cells/tick | τ (D=4, F_AGIT 0.25) | t99 | vs shaker dwell 600 ticks [I: 3 cells / 0.005] |
|---|---|---|---|---|---|
| GOLD_DUST in SLAG bed | 16800 | 0.25 (clamped) | 16 t | 74 t ≈ 1.2 s | 8× margin — gold always escapes |
| SLAG vs SAND | 900 | 0.113 | 36 t | 164 t ≈ 2.7 s | 3.7× margin |
| GRAVEL vs SAND | 200 | 0.025 | 160 t | 736 t ≈ 12 s | marginal — needs Mk1 patience or slower surface |
| GLASS vs SLAG | 0 | 0 | ∞ | ∞ | correctly inseparable by density |

The 10 s dwell is not an accident: surface residence = surface length / surface speed, and the shaker's 10×-slower-than-belt surface [V] buys exactly the stratification window. **Purity is bought with time, time with surface speed** — a Mk2 shaker that runs its surface faster trades recovery for throughput; expose the knob (§6.7).

**Filters as selective ports.** The verified filter predicate — allow/block on a type *or list*, plus an optional minimum-density term, diagonal entry denied [V: demo bundle] — is a port `accept` mask in our terms (5.8.1). Density-threshold filtering means the game itself already treats ρ as a first-class routing key [V]; our port masks take `matMask | minRho` to match. Chained filters = a fractionating column: each stage's reject stream feeds the next (recipes/economy in §5.9).

**Kinetic Press — a kinetic-energy-gated reaction.** Ground truth: BURNT_SLAG (Burnt Residue) dropped ≥ PRESS_MIN_DROP = 25 cells (canonical name, §6.7.5) → 1 GOLD_DUST + 1 SEED; arrivals too slow *physically rest on the press and jam it* [V: official wiki]. Implementation: impact speed at the anvil after h cells of ballistic fall is √(2·GRAVITY·h); h = 25 ⇒ PRESS_MIN_V = 1.7 cells/tick [I: arithmetic from the [V] 25-cell rule + the [V] gravity]. Long drops run on the D9 particle path (Float32 velocity — the speed test is exact); grid-path arrivals (crawling off a belt, vel counter 0–1 < 2) always fail — which is the point. Anvil rule:

```js
// D9 reinsertion hook + grid-fall block hook on PRESS_ANVIL cells:
if (impactSpeed >= PRESS_MIN_V && M(w) === BURNT_SLAG) { emit(GOLD_DUST); emit(SEED); ledger… }
else { land normally; }        // sub-threshold: matter STACKS on the anvil — the jam [V]
```

Why the design is load-bearing: the recipe's energy input is **gravitational potential, priced in vertical space**. A 25-cell drop must be excavated, built, or found — the cost is paid in level design and logistics (shaft cross-section caps flux; launchers buy potential back at machine cost; natural cliffs are free energy), not in an abstract fuel number. And the failure mode is diegetic and self-amplifying: each failed cell lands on the anvil, raising the landing surface, shortening the *effective* drop for the next cell [I: geometry] — a jam announces itself as a visible pile and demands physical clearing (vacuum, grabber) or upstream shutoff. Machine correctness becomes something the player can *see* in the matter field. T3 keeps all three properties: threshold on impact speed, no fuel input, jam by stacking.

### 5.8.6 Throughput determinism from chaotic input

Pixel arrival at any machine is chaotic — splashy, bursty, order-random. Downstream factory math still works, for the standard queueing reason: **buffer + fixed service rate = deterministic output**. Each ported machine is (approximately) M/D/1: arrivals at mean rate λ (whatever the pixel chaos delivers), service at fixed μ (the catalog rate), buffer in cell-quanta. If λ > μ over any window, the buffer fills and output is *exactly* μ — a clocked stream, jitter-free regardless of input entropy; if λ < μ, output tracks λ with jitter bounded by one buffer drain [I: queueing argument]. Open machines get the same effect from physics: the belt feeding a shaker *is* the buffer (matter piles on the belt), and the shaker's surface speed is μ. So chaos is absorbed at the first buffered stage and everything downstream of a saturated stage is deterministic — which is why fixed process rates (5.8.2) matter more than clever smoothing.

**Backpressure, end to end.** No machine voids matter when blocked (D11 forbids it); blockage propagates upstream as *stalls*, and stalls are physical:

```
output cell occupied → PORT_OUT emit fails → FIFO/buf fills → PORT_IN stops deleting
→ matter accumulates at the intake face → belt columns hit the pile and stall (5.8.3)
→ pile grows backward along the belt to the source
```

Verified instances of exactly this chain: the press jam (sub-threshold matter stacking on the anvil) [V: wiki]; the shaker's under-cell gate (gold path blocked ⇒ wet sand waits on the surface) [V: demo bundle]; the pump's demand-driven emission (no empty vent cells ⇒ no pumping at all) [V: demo bundle]. The demo also shows the *coupling hazard* of backpressure with the performance layer: pumps starving because their quiet chunk slept, patched by a 10 s ping task [V: demo bundle `PingPumpChunksFIX`]; our machine phase is sleep-independent (5.8.1), so a stall is always a *logistics* fact, never a scheduler artifact. Failure taxonomy in §5.15; harness asserts "blocked machine ⇒ ledger-neutral" (§6.10).

### 5.8.7 Pixel↔item duality (D10)

The game's answer, verified at both ends: **pixels stay pixels until banked.** Loose gold on the ground is not currency [V: wiki]; it becomes a number only inside the Collector (worker posts amount → `store.resources.gold` [V: demo bundle]) — and the only other counter anywhere in the demo's logistics is the pump's invisible `waterBuffer` [V: demo bundle]. There is no item-on-belt, no crate, no stack entity.

Our answer is the same rule made total (D10): **1 cell = 1 unit**; counters exist *only* inside machine buffers (+ pipe FIFOs + player/drone inventories, which are machines for this purpose). The boundary is exactly the port op:

- pixel→item: `PORT_IN`: delete cell, `buf[matId]++`, ledger `destroy[matId]++, bufIn[matId]++` — one op, one phase, one owner (§5.4 L8).
- item→pixel: `PORT_OUT`: `buf[matId]--`, write cell into AIR, ledger `create[matId]++, bufOut[matId]++`. Emission preserves species and, where carried (pipes), aux/temp; `variant` is re-rolled (§5.2 — variant is cosmetic).

**Audit rule (D11).** Machine buffers are first-class ledger stores: for every matId, `Σ grid cells + Σ buffers/FIFOs/inventories + Σ ledgered sinks − Σ ledgered sources` is tick-constant, checked by §6.10; water additionally closes in 1/16-cell units through SAT_CAP moisture (§5.4.1, item terms included there). Recipes are the only legal creation/destruction points and each writes explicit ledger lines (shaker +0.25 GOLD_DUST, press +1 cell, planter +7 (1 WET_SEED in, 8 cells out), smelter 2:1 compression — all [V]-anchored in 5.8.2/5.8.5). A machine that dies mid-recipe flushes or ledgers its `buf` (5.8.1); saves serialize buffers with the entity (§5.13), never as phantom cells.

### 5.8.8 Power network

Game ground truth: energy is late-game and simple — unlocks at research tier 5, basic refining machines need no power and run continuously [V: official wiki]; first source Florinol Battery, BATTERY_CAP = 16 energy/tile [V: official wiki]; Steam Turbine generates from STEAM with a Depleted Steam exhaust gas [U: turbine needs EA confirmation; 'Depleted Steam' name V: official wiki]; the whole Amethelis→Florin/Florinol energy chain is pixel-state transitions before it ever becomes a number [V: wiki]. Nothing suggests voltage, distance loss, or frequency — and no observable would distinguish them: a falling-sand factory exposes only "machine runs / runs slow / doesn't". A full electrical solve is therefore unjustifiable complexity [S: design call; falsifier — an EA machine observably behaving differently by wire length or network topology at equal supply].

Model: per-network scalar pool, proportional throttle, one pass per tick [S]:

```js
// networks = union-find over battery/turbine/consumer adjacency (wires are graph edges,
// non-physical overlay like pipes; netId cached on entities, rebuilt on placement change).
function powerTick(net) {
  let supply = 0, demand = 0;
  for (const t of net.turbines) supply += t.takeSteam() * ENERGY_PER_STEAM; // consumes STEAM cells from buf (ledgered)
  for (const m of net.consumers) demand += m.draw;                          // MACHINE_DRAW[type], §6.7 table [S]
  let throttle = 1;
  if (supply >= demand) {
    net.charge = Math.min(net.capacity, net.charge + (supply - demand));    // capacity = Σ BATTERY_CAP
  } else {
    const deficit = demand - supply, fromBatt = Math.min(net.charge, deficit);
    net.charge -= fromBatt;
    throttle = (supply + fromBatt) / demand;                                // brownout: everything slows together
  }
  for (const m of net.consumers) m.rateScale = m.powered ? throttle : 1;    // unpowered classes (belts, shakers…) ignore it [V: wiki]
}
```

`rateScale` multiplies the machine's accumulator increments (5.8.3/5.8.4), so a 40% brownout is *visible* as belts and pumps crawling at 40% — the failure reads physically, like everything else in this layer. Priority tiers (life-support first) are a §6.7 flag away but ship off [S]. Determinism: fixed net iteration order, no RNG. Cost: O(machines) per tick, negligible against §5.12 budgets [I].

## 5.9 Progression and economy

Scope: T3 layer (§7). Machines referenced by function only; mechanics owned by §5.8. Material names/IDs per constitution §3; real-game names in parentheses where they differ (SLAG=Residue, GOLD_DUST=Gold, SPORE=Spore/Seed pre-EA).

### 5.9.1 Currency model

No generic "Matter" currency exists [V: official wiki]. Three parallel gates:

| gate | earned by | spent on | pixel-backed? |
|---|---|---|---|
| Gold | banking GOLD_DUST pixels (or Liquid Gold, EA) in a Collector, ~COLLECTOR_CAP=16 gold per Collector block [U: JP guide] | research nodes | yes — pixel→counter at Collector intake (D10); loose gold pixels are NOT spendable [V: official wiki] |
| Fluxite | mining/growing FLUXITE crystals | tool / weapon / drone upgrades | yes |
| Factory Level | performance milestones ("tiered access… granted by your superiors based on reaching performance milestones") [V: official wiki] | area/feature access | no — pure progression flag |
| Energy (EA, research tier 5+) | Florinol Battery, BATTERY_CAP=16 energy/tile [V: official wiki]; Steam Turbine [U: forum snippet] | Drill, late research | no — machine-network scalar, §5.8 |

Basic refining structures need no power and run continuously; energy is late-game [V: official wiki].

### 5.9.2 Resource tree (raw sand → end tier)

```
SAND ──(+WATER)──> WET_SAND ──[Shaker]──> SLAG(Residue) + p·GOLD_DUST      p = GOLD_P (§6.7.5)
                                              │
                              (heat: flamethrower / lava / Thermal Buffer)
                                              ▼
                                        BURNT_SLAG(Burnt Residue)
                                              │
                                 [Kinetic Press, drop ≥ PRESS_MIN_DROP]
                                              ▼
                                     GOLD_DUST + SEED
                                              │(+WATER)
                                              ▼
                                          WET_SEED ──[Planter Box]──> FLOWER = 3 FUNGUS stem
                                                                      + 4 AMETHELIS + 1 GOLD_DUST
AMETHELIS ──(+REDSAND)──> VOIDBLOOM ──[Flux Emanator]──> FLUXITE (upgrade currency)
AMETHELIS ──(+STEAM)──> DRY_AMETHELIS ──(heat)──> FLORIN(gas) ──(cold)──> FLORINOL(liquid)
FLORINOL ──[Battery]──> Energy          FLORINOL ──[Synthesizer]──> AURIXITE ──[Shaker]──> AURALITE gas ──[Aura Extractor]──> late-tier [U]
GOLD_DUST ──[Smelter, EA]──> LIQUID_GOLD (SMELT_RATIO 2:1 compression)
GOLD_DUST / LIQUID_GOLD ──[Collector]──> banked Gold ──> research
```

All edges above the AURIXITE line are [V: official wiki / demo bundle]; the Florinol→Aurixite→Auralite chain is [U: forum/guide snippets]. AMETHELIS, DRY_AMETHELIS, FLORIN, FLORINOL, VOIDBLOOM, AURIXITE, REDSAND, BURNT_SLAG, WET_SEED, LIQUID_GOLD are not in the constitution §3 canonical set; T3 allocates them extension matIds 30–39 [S] (band reserved by §5.2.5; THIS allocation table is final): BURNT_SLAG=30, WET_SEED=31, AMETHELIS=32, DRY_AMETHELIS=33, FLORIN=34, FLORINOL=35, VOIDBLOOM=36, AURIXITE=37, REDSAND=38, LIQUID_GOLD=39.

### 5.9.3 Recipe graph

Inputs/outputs in cell-units (1 cell = 1 unit, D10). "Field" = open-simulation contact reaction (§5.5 table), no machine. Times: field reactions fire on the contact tick they are rolled (§5.5); machine times are [S] unless tagged.

| # | inputs (cells) | outputs (cells) | machine / site | time | Δcells | src |
|---|---|---|---|---|---|---|
| R1 | 1 SAND + 1 WATER | 2 WET_SAND | field | contact tick | 0 cells; +16 u water minted, ledger SRC_PARITY_DUP (§5.4.6; closed-mass mode uses absorb T19) | [V: official wiki] |
| R2 | 1 SEED + 1 WATER | 1 WET_SEED | field | contact tick | −1 | [V: official wiki]; WET_SEED density = WATER so it stays suspended [V: wiki.gg demo-era] |
| R3 | 1 WET_SAND | 1 SLAG + (GOLD_P=0.25 [V: official wiki], §6.7.5) × 1 GOLD_DUST | Shaker | contact tick (transform instant); throughput conveyance-limited ≈ 1 input / 200 ticks per surface cell [I: 1/SURFACE_SPEED_SHAKER, §5.8.5] | 0 or +1 | [V: official wiki] |
| R4 | 1 SLAG + heat ≥ slag ignite 1073 K (§3) | 1 BURNT_SLAG | field (flamethrower, lava contact, lava-filled Filter trick) or Thermal Buffer on belt [EA] | ignition per §5.6 | 0 | [V: official wiki] |
| R5 | 1 BURNT_SLAG falling ≥ PRESS_MIN_DROP=25 cells [V: official wiki] | 1 GOLD_DUST + 1 SEED | Kinetic Press (impact face) | impact tick | +1 | [V: official wiki]; low drops rest on top and jam [V: official wiki] |
| R6 | 1 WET_SEED | flower structure: 3 FUNGUS stem cells (moss-stem analog — no MOSS matId) [S] + 4 AMETHELIS + 1 GOLD_DUST | Planter Box | PLANTER_GROW_S=30 s (= §5.8.2 catalog value; listed §6.7.5) [S: 10–120 s; falsify: time seed→harvest in demo] | +7 [I: 4 heads + 1 gold V, stem count S] | [V: official wiki] |
| R7 | 1 WATER (+ adjacent LAVA, not consumed) | 1 STEAM | field | contact tick | 0 | [V: official wiki — "amount of lava does not decrease"] |
| R8 | 1 SNOW + 1 WATER | 2 ICE | field | contact tick | 0 (16+16 u → 2×16 u, conserving — §5.4.5) | direction [V: official wiki "snow consumed"]; 2-cell count [S] mirroring wet-sand — OQ-5/EXP-5 |
| R9 | 1 SNOW + adjacent LAVA | 1 SCORIA | field | contact tick | 0 | [V: official wiki] |
| R10 | 1 SNOW + fire/heat | 1 STEAM | field | ignition | 0 | [V: official wiki — "only renewable source of Water besides duplication"] |
| R11 | 1 SCORIA destroyed by weapon | ~2–4 GRAVEL debris chunks (the game's Cinders; no distinct matId — constitution §3 folds cinder into SCORIA; §5.7.5 crumble mapping) [S count] | field | impact | ≥0 | [V: official wiki] |
| R12 | 1 GRAVEL (scoria debris) + heat ≥ 1448 K | 1 LAVA | field — §6.2.2 GRAVEL hot row (no new rule; the [V] Cinder→Lava remelt loop rides the generic gravel melt) | ignition | 0 | [V: demo bundle research text — Cryoblaster/Flamethrower freeze/remelt transport loop] |
| R13 | 1 AMETHELIS + 1 REDSAND | VOIDBLOOM ("likened to wetting sand" — assume 2 out like R1 [I]) | field | contact | 0 | [V: official wiki] |
| R14 | VOIDBLOOM on Flux Emanator | FLUXITE crystal growth (circular bloom) | Flux Emanator | FLUX_GROW_S=30 s/crystal [S: 10–120] | +n | [V: official wiki] |
| R15 | 1 AMETHELIS + 1 STEAM | 1 DRY_AMETHELIS | field | contact | −1 [I] | [V: official wiki] |
| R16 | 1 DRY_AMETHELIS + heat | 1 FLORIN (gas) | field | ignition | 0 | [V: official wiki] |
| R17 | 1 FLORIN + cold (Cryoblaster / frost biome) | 1 FLORINOL (liquid) | field | contact | 0 | [V: official wiki] |
| R18 | 2 GOLD_DUST | 1 LIQUID_GOLD | Smelter [EA] | SMELT_PERIOD=60 ticks [S: 15–300] | −1 | [V: official wiki — "~2:1 compression"] |
| R19 | n GOLD_DUST / LIQUID_GOLD | +n banked Gold counter | Collector | intake tick | −n pixels, +n items (D10 duality) | [V: official wiki] |
| R20 | FLORINOL → AURIXITE → AURALITE gas | late-tier goods | Synthesizer / Shaker / Aura Extractor | unknown | ? | [U: forum snippets — model as [S] in T3] |

Ledger classes (D11): R1, R5, R6, R14 are net matter faucets (creates ledgered); R2, R15, R18 are net sinks (destroys ledgered); R8 is conserving (2 ICE out); all others are in-place rewrites (a) or swaps (b). The economy is faucet-positive by design: gold mass is created from sand mass. T2's closed-mass mode disables R1's duplication (1 SAND + 1 WATER → 1 WET_SAND + moisture aux, §5.4) — divergence list §6.11.

Throughput arithmetic [I: derived from R1/R3/R5]: 1 SAND + 1 WATER → 2 WET_SAND → 2 SLAG + 0.5 GOLD_DUST expected; burn + press the slag → +2 GOLD_DUST + 2 SEED. Full loop yield ≈ 2.5 gold + 2 seeds per sand+water pair. Pre-press (demo start, shaker only): 0.25 gold/wet-sand.

### 5.9.4 Research gating

Demo tree, gold costs, all [V: demo bundle]. Listed in cost order; explicit prerequisite edges are not recoverable from the bundle strings — ordering below is cost-tiered, within-category linearity [I], cross-category prerequisites [S: assume none beyond cost].

| node | cost (gold) | unlocks |
|---|---|---|
| Refining 1 | 20 | Shakers |
| Logistics 1 | 50 | Conveyor Belts, Launchers |
| Filters 1 | 100 | Filter |
| Tools 1 | 250 | Flamethrower |
| Guns 1 | 500 | Gun |
| Tools 2 | 500 | Vacuum |
| Lights 1 | 750 | Lights |
| Refining 2 | 1000 | Kinetic Slag Press (EA: "Kinetic Press") |
| Tools 3 | 1500 | Cryoblaster |
| Pipes 1 | 2000 | Pipes, Pumps, Liquid Vents |
| Refining 3 | 2000 | Planter Boxes |
| Guns 2 | 3000 | Rocket Launcher |
| Drones 1 | 3000 | Digger + Hauler drones |
| Tools 4 | 3500 | Grappling Hook |
| Refining 4 | 4000 | Flux Emanator |
| Refining 5 / Filters 2 / Guns 3 / Drones 2 | 7000 / — / — / — | "Not available in demo" stubs |

Total demo spend RESEARCH_TOTAL_DEMO = 22,170 gold [I: sum of table] ≈ 88,700 shaker-only wet-sand cells, or ~8,900 sand+water pairs with the full press loop [I: §5.9.3 arithmetic] — calibration anchor for T3 pacing.

Gating structure [V: official wiki unless noted]: research (gold) gates machines/tools; Fluxite separately gates upgrade ranks of tools/weapons/drones (demo: Drone Fleet +2 max etc. [V: demo bundle]); Factory Level gates map/feature access by milestone; Energy appears at research tier 5 (first source Florinol Battery) and late research additionally costs Energy or Auralite [V: official wiki]. EA adds Drill at tier 5 requiring Energy [V: mod tooling/wiki].

Unlock ordering is itself the difficulty curve of §5.9.6: each research node hands the player a new boundary-building primitive (Shaker → separation; Logistics → transport; Filter → typed extraction; Pipes → liquid boundary; Planter → self-sorting reactor), in the order the world's chaos sources are encountered.

### 5.9.5 Sinks

| sink | mechanism | permanence | ledger (D11) |
|---|---|---|---|
| Unsettled-water despawn | WATER not settled within DESPAWN_WATER_S=45 s vanishes [V: official wiki] | permanent (demo/T3); T2 replaces with ledgered OCEAN return (§5.4) | destroy |
| Weapon terrain destruction | Gun/Shotgun/RocketLauncher/Demolisher delete terrain pixels (partial GRAVEL/debris returns, R11) [I: observed tool behavior class] | permanent | destroy |
| Collector intake | pixels → banked counters | conversion, not destruction (D10) | pixel→item |
| Research spend | banked Gold counter decremented | permanent, counter-only — no pixel mass involved | item ledger |
| Fluxite upgrade spend | FLUXITE pixels → counter → spent | permanent | pixel→item, item ledger |
| Slag disposal | R4 is 1:1 conversion, NOT a sink — the demo has no true incinerator; "disposal" is spatial (dump pits) or recycling via press [I]. T3 adds a true sink [S]: BURNT_SLAG in LAVA → ASH, ASH `life` decay → deleted, ledgered. Falsify need: if landfills never pressure players in playtests, cut it | T3 only | destroy |
| Vault doors | no evidence any matter is consumed opening vaults [I: demo uses authorization zones + artifacts, §5.10.5]. T3 proposal [S]: deep vault doors consume k FLUXITE keys, k ∈ 1–5 | T3 only | item ledger |
| Depleted Steam | Steam Turbine emits Depleted Steam gas [U: needs EA confirmation]; T3: decays via `life` → deleted [S] | T3 | destroy |

Faucets (for balance context, owned by §5.4/§5.10): NascentWater generator cells [V: demo bundle], R1/R5/R6/R14 creates, snow→steam→water loop (R10), lava as inexhaustible catalyst (R7).

### 5.9.6 The core design insight — chaos at the boundary, determinism inside

The Steam page states it directly: "it's up to you to curb the chaos" [V: Steam page]. The design pattern, stated generally:

**Every resource source and every transform byproduct is emitted into the open simulation — stochastic in composition, position, and timing. Every machine port is typed, positional, and deterministic (D10: pixel→item at intake, item→pixel at output). Nothing bridges the two automatically. The bridge is geometry the player builds — walls, pits, slopes, hoods, dams, drop shafts. The game's content is the set of physics rules that generate disorder; the player's job is designing boundary structures under which the chaotic system's steady state delivers sorted, rate-stable streams into ports.**

Chaos is therefore not an annoyance layer on top of the factory game — it IS the puzzle. Each physics rule (§5.3–§5.6) is simultaneously the obstacle and the tool: the same density-swap rule that contaminates a hopper is what makes a settling column self-sort. Because every stochastic decision keys on (x,y,tick,streamId) (D6), a given boundary structure behaves reproducibly — the player engineers against a distribution, not against noise in the implementation.

Concrete instances (physics rule → chaos → engineered boundary):

| # | chaos source | generating physics rule | engineered answer |
|---|---|---|---|
| 1 | Gold arrives only mixed: shaker output is SLAG + gold at stochastic 25% ratio (R3), interleaved in one falling stream | the §5.3.1 density swap (RHO_SCALE; formula owned there): GOLD_DUST 19300 sinks through SLAG 2500 gradually, not instantly | Shaker mounted on a diagonal frame exploiting gravity [V: official wiki] + a dwell column: depth sized so expected settle time < residence time; gold falls out the bottom, slow belt skims light slag off the top [V: official wiki]. Dwell time is a real engineering parameter the player tunes with geometry |
| 2 | Water floods the dig: breaching a hidden pocket (FogWater, §5.10.4) dumps hundreds of WATER cells into the shaft | liquid gravity + lateral dispersion DISPERSION_WATER=5 cells/tick (§5.3); water finds any downhill path, including through your factory | drainage infrastructure: Pump + Pipe + Liquid Vent network (research Pipes 1), dams of placed Block, sacrificial sump pits dug BELOW the working face so flood water self-collects where the pump sits |
| 3 | Steam escapes and rains back "somewhere": boiling water (R7) rises and drifts | buoyant rise UPFLOW=−0.36 cells/tick (§4); pools at ceilings, spreads laterally [V: official wiki]; if it cannot rise, condenses after CONDENSE_TRAPPED_S=30 s and falls as rain [V: official wiki]; reaching open sky → rain at uncontrolled locations [V: Steam page] | condensation trap: sealed ceiling hood over the lava boiler, side gutters catching the 30-second rain — turns the despawn/rain hazard into the game's renewable water plant (with R10 snow-burning as feedstock) |
| 4 | Kinetic Press jams itself: BURNT_SLAG dropped from < 25 cells doesn't convert, physically lands on the press and piles up [V: official wiki] | impact-energy threshold PRESS_MIN_DROP + granular piling at repose slope REPOSE_* (§5.3): the failed inputs become terrain occluding the input face | engineered drop shaft: Launcher lofts slag to apex ≥25 cells above the press [V: official wiki — launchers eject at highest point]; shaft walls prevent drift; shaft cross-section sized so simultaneous drops don't collide into a sub-threshold cushion pile |
| 5 | Pipe contamination: liquid networks accept whatever touches the vent; mixed-fluid lines are allowed [V: official wiki] | intake is positional, not typed — the pipe boundary is only as clean as the fluid body it taps | isolation engineering: separate networks per fluid, Filter pre-stages, settled-layer tapping (OIL/ICE float, ACID/water layer by density §3 — tap the vent at the layer you want) |
| 6 | Belt spillage: conveyors move whatever solid rests on them; piles exceed belt width and avalanche off edges | conveyor surface impulse CONVEYOR_SPEED=0.05 cells/tick (§4) + repose slip (§5.3) | containment walls flanking belts, throughput matched to the shaker's surface-speed-limited service rate μ (§5.8.6) upstream so piles never exceed repose-stable height |
| 7 | Water evaporates if you hoard it wrong | DESPAWN_WATER_S=45 s for unsettled water [V: official wiki] | dig depressions first: basins are infrastructure; the rule converts "water lying around" into "water storage must be designed" |

The game itself ships one machine that is a boundary made literal: the Planter Box passes only GOLD_DUST and AMETHELIS pixels through its body [V: official wiki] — a self-sorting harvest where the machine's footprint is the filter. T3 should preserve this pattern everywhere: machines never search the world for inputs (sole exception: Filter's one-block suction [U: forum snippet]); the world must be shaped to deliver.

## 5.10 World generation

### 5.10.1 Ground truth and divergence

Shipped game: the demo is a fixed hand-authored 1280×1280 map loaded from 5 blueprint PNG layers (terrain/fog/lights/sensors/authorization), identical for every player, no seed [V: demo bundle + mod tooling]; the EA build is hybrid — randomized tiles with fixed connections through the first portal, biome limits fixed, fully procedural beyond [V-ish: Steam FAQ snippets]. Custom demo maps validated to 3840×3840 [V: mod tooling]; EA map size unmeasured publicly. Our derivatives diverge per D14: pure seeded procgen, `gen(x,y,SEED)`, chunks on demand — divergence list §6.11. Everything below is that [S] design, anchored to the demo map's observed region vocabulary.

### 5.10.2 Biome layout

Demo region vocabulary [V: demo bundle blueprint palette]: SandSoil (start/surface), Grass, Moss, SporeSoil (spore region), FreezingIceSoil (ice region), Fog / FogJetpackBlock / FogWater / FogLava (hidden fluid pockets), Fluxite deposits, SandiumSoil, GoldSoil, Crackstone, Bedrock. EA terrain vocabulary [V: official wiki]: Dune, Redsoil, Frostbed, Limestone, Mooncrystal, Shatterstone, Solidite, Vine, Auralite Crystal, Copper Ore, Crackstone, Scoria, Stone, Dirt, Ice, Fluxite.

Engine layout = lateral biomes × depth bands. Lateral selection: 1D value noise, wavelength BIOME_WAVELEN=1536 cells [S: 512–4096; falsify: biomes feel like stripes (too small) or a single biome fills WORLD_MED (too large)], blended over 96-cell borders [S].

| lateral biome | canonical surface/soil | signature | real anchor |
|---|---|---|---|
| TEMPERATE (spawn) | DIRT over SAND over STONE, seed/grass decor | starter sand+water loop | SandSoil/Grass [V: demo bundle] |
| DESERT | deep SAND (Dune), no surface water | wet-sand logistics problem (water must be piped in) | Dune/Sunsand/Redsand [V: official wiki] |
| FROST | SNOW cover, ICE lenses, frozen pockets | cold source for R17/Cryoblaster chains | FreezingIceSoil/Frostbed [V] |
| SPORE | FUNGUS/SPORE soil, SEED abundance | organics; spores die >333 K (§3) | SporeSoil [V: demo bundle] |
| VOID (deep-lateral, far from spawn) | REDSAND + Gloom-analog hazards | Amethelis/Voidbloom chain feedstock | Gloom particle, Void* solids [V: demo bundle / official wiki] |

Depth bands (cells below local surface, WORLD_MED scale; multiply ×4 for WORLD_BIG) [S throughout, ranges in §5.10.4 table]:

| band | depth | content |
|---|---|---|
| sky | above surface | AIR; CLOUD nucleation per §5.4 |
| topsoil | 0–14 | DIRT (moist, aux>0), decor |
| loose | 14–60 | SAND / biome soil; GOLD-bearing sand pockets begin |
| strata | 60–320 | STONE with fBm banding; caves, worms, ORE_VEIN, water pockets |
| deep | 320–500 | dense STONE/Crackstone-analog, FLUXITE, lava pockets |
| mantle | 500–H−BEDROCK_ROWS | LAVA lakes, SCORIA crusts |
| floor | last BEDROCK_ROWS=4 rows [S: 2–8] | BEDROCK, unconditional |

### 5.10.3 Noise stack

All layers are pure functions of (x, y, SEED) or of a structure-cell seed (D6, D14). Value/gradient noise implementation: hash = mix32 chain from D6; fBm = Σ octaves with persistence 0.5, lacunarity 2.0 [S: conventional]. All parameters [S]; falsifiers: stated per layer, plus the global check — regenerate any chunk twice under different visit orders and diff words (must be identical, §6.10).

| layer | type | role | parameters [S] (range) |
|---|---|---|---|
| L0 biome | 1D value noise over x | lateral biome id + blend weight | BIOME_WAVELEN=1536 (512–4096) |
| L1 surface | 1D fBm over x | terrain height h(x) = SURF_BASE_FRAC·H + SURF_AMP·fBm | SURF_BASE_FRAC=0.36 (0.2–0.5), SURF_AMP=48 (16–96), SURF_WAVELEN=256 (128–512), SURF_OCT=4 (3–6). Falsify: cliffs exceed REPOSE stability everywhere → constant avalanching at gen |
| L2 strata | 2D fBm + domain warp | selects DIRT/SAND/STONE/deep banding; warp bends strata so digging reads geological | STRATA_WAVELEN=192 (96–384), STRATA_OCT=5 (3–6); warp: WARP_AMP=24 (8–48) cells at WARP_WAVELEN=128 (64–256). Falsify: visible axis-aligned banding → warp too weak |
| L3 caves | ridged multifractal (1−\|fBm\|) threshold | open voids | CAVE_WAVELEN=96 (48–192), CAVE_OCT=3 (2–4), carve where ridge > CAVE_THRESH=0.82 (0.70–0.95); surface guard: no carve within CAVE_SURF_GUARD=24 (8–48) cells of h(x), ramp to full effect by depth 96. Falsify: measured void fraction outside 5–15% of below-surface area |
| L4 worms | per-structure-cell random-walk carvers | connecting tunnels between L3 chambers | grid WORM_GRID=256 (128–512); spawn prob WORM_P=0.5 (0.2–1.0); length WORM_LEN∈[200,600] (100–1000); radius WORM_R∈[2,6] varying along length; heading turn clamp ±0.35 rad/step (0.1–0.6). Falsify: caves unreachable without digging in >50% of playtest descents → too few worms |
| L5 veins | per-structure-cell metaball blobs | ore/resource bodies (table §5.10.4) | grid VEIN_GRID=128 (64–256); vein = 3–9 blobs, blob r∈[2,5], chained with ±1-blob-radius offsets |
| L6 pockets | large blobs, fluid-filled | hidden WATER/LAVA chambers (the flood hazard, §5.9.6 ex.2) | POCKET_R∈[6,20] (4–32); fill WATER at depth 60–320, LAVA >400; cancel if pocket intersects an L3/L4 void (fluid must be sealed behind solid — the "Fog" reveal moment [V: demo bundle FogWater/FogLava]) |
| L7 vaults | blue-noise prefab placement | ruins/vaults with authorization zones | grid VAULT_GRID=512 (256–1024), jittered point per cell, acceptance VAULT_P=0.5 (0.2–1.0); min spacing guaranteed = VAULT_GRID·(1−jitter) with jitter 0.5 → ≥256 cells; prefab picked from registry by depth band |
| L8 decor | per-column hash | surface grass/SEED scatter, SPORE-biome FUNGUS, FROST-biome SNOW cover | scatter prob 0.06/column for SEED (0.01–0.2) |
| L9 temp init | analytic | `temp` byte = ambient(y) profile ≡ §5.6.2's T_base baseline, so init temp ≡ ambient (no relaxation transient); LAVA cells override to LAVA_TEMP_K = 1500 K (§5.6.4/§6.7.4, floor 1473 K = smelt point — no second constant) | above surface T(y) = BASELINE_K − LAPSE·(h−y)/8 (LAPSE = 0.5 K per 8 cells, §4 — no extra ×0.5); below T(y) = BASELINE_K + GEOTHERM_LAPSE·(y−h)/8 (GEOTHERM_LAPSE = 1.0 K/coarse row = 1 K per 8 cells, BASELINE_K = 290 K — both §5.6.2, used verbatim). Falsify: mantle band not ≥ lava-adjacent temps → phase flicker at gen |

### 5.10.4 Resource distribution vs depth

Depths in cells below local surface h(x); abundance = expected veins per 10⁴ cells of band area [S].

| resource | matId | band [S] | shape | abundance [S] | real anchor |
|---|---|---|---|---|---|
| gold-bearing sand (shaker feedstock) | SAND 4 (gold yield is R3's 25%, not a placed pixel) | 0–160 | strata pockets | ubiquitous | GoldSoil region cells [V: demo bundle] — demo places dedicated gold-rich soil; we fold it into R3's rate [S divergence] |
| ORE_VEIN (copper analog) | 7 | 120–320, richer deeper | small L5 veins | 1.0 | "Copper Ore dug → Copper; deeper, small veins" [V: official wiki, EA] |
| COAL | 11 | 80–240 | L5 veins | 0.8 | [S: ours — no coal in the real game, §5.2] |
| FLUXITE | 29 | 240+ | large sparse crystals | 0.15 | Fluxite deposits deep [V: demo bundle blueprint] |
| WATER pockets | 15 | 60–320 | L6 sealed | 0.3 | FogWater [V: demo bundle] |
| LAVA pockets/lakes | 18 | 400+ | L6 + mantle band | 0.4 | FogLava [V: demo bundle] |
| ICE / SNOW | 23/13 | FROST biome 0–80 | lenses / cover | biome-local | FreezingIceSoil [V: demo bundle] |
| SEED / FUNGUS | 27/26 | SPORE biome 0–40 | scatter | biome-local | SporeSoil [V: demo bundle] |
| REDSAND | 38 (§5.9.2) | VOID biome 20–200 | strata | biome-local | Redsand/Redsoil [V: official wiki] |

Progression coupling [I: mirrors demo layout — start region is sand+water, spore/ice regions flank, fluxite/vaults deep]: shallow bands feed the R1–R3 loop researched first; each deeper band's signature resource matches the next research tier's machine (§5.9.4).

### 5.10.5 Vault and cave carving; authorization zones

Vault prefab = registry entry: RLE-compressed cell-word template + write-mask + metadata {auth class, loot spawn points, trap emitters, artifact flag} [S]. Walls use BEDROCK or high-hardness STONE (§5.2 hardness column) so weapons can't shortcut "barriers and traps designed to protect the secret knowledge" [V: Steam page]. Traps: FIRE/LAVA emitter cells, collapse triggers [S].

Authorization zones (ability suppression inside ruins) are ground truth [V: demo bundle]: red = no Jetpack/Grab/Build/Flamethrower; yellow = no Build/Grab/Flamethrower; white = no Build. Engine: per-chunk sparse u8 auth plane (§5.1 sparse aux planes, D2), values {0 NONE, 1 WHITE, 2 YELLOW, 3 RED} [S encoding], written during prefab stamping, read by the tool layer (§5.14). Demo's fixed artifacts (Zorvix-22, Q7-Arynth [V: demo bundle]) generalize to: deepest-band vaults contain quest artifacts; count and placement via L7 seeds [S].

### 5.10.6 Determinism and chunk generation on demand

Contract (D14): `genChunk(cx, cy, SEED)` is pure — same output for any visit order, any worker, any session. Two RNG regimes per D6: analytic layers (L0–L3, L8, L9) evaluate stateless keyed noise directly at (x,y); structure layers (L4–L7) each derive one seed per structure-grid cell, `s = mix32(SEED ^ hash3(sgx, sgy, LAYER_ID))`, then may run a sequential xorshift32 from s — allowed because the structure is a single-owner scope with fixed consumption order (D6).

Order-independence for cross-chunk structures: a worm 600 cells long spans ~10 chunks. Every chunk that intersects the worm's possible extent regenerates the whole worm from its structure seed and stamps only the intersection. Requires a hard bound STRUCT_MAX_R=384 cells [S: must ≥ max structure half-extent = WORM_LEN_MAX·step/2 + WORM_R_MAX; falsify: structures visibly truncated at chunk borders] so each chunk knows which structure cells to query: all cells of each layer grid within STRUCT_MAX_R of the chunk AABB.

```js
function genChunk(cx, cy, SEED, out /* Uint32Array CHUNK*CHUNK view into grid */) {
  const x0 = cx*CHUNK, y0 = cy*CHUNK;
  // pass 1: analytic base (per cell, pure)
  for (let y = y0; y < y0+CHUNK; y++) for (let x = x0; x < x0+CHUNK; x++) {
    const b   = biome(x, SEED);                       // L0
    const h   = surface(x, SEED);                     // L1 (1D, memoizable per column)
    let mat   = strataMat(x, y, h, b, SEED);          // L2 → AIR above h, banded solids below
    if (y >= H - BEDROCK_ROWS) mat = BEDROCK;         // floor, unconditional
    else if (mat !== AIR && carve(x, y, h, SEED)) mat = AIR;   // L3 ridged threshold
    out[idx] = word(mat, x, y, SEED);                 // §5.10.7 word assembly
  }
  // pass 2: structures, FIXED layer order = FIXED priority (later stamps win only
  // where their write-mask allows; bedrock rows always excluded)
  for (const L of [WORMS, VEINS, POCKETS, VAULTS, DECOR]) {
    for (const [sgx, sgy] of structCellsNear(cx, cy, L.grid, STRUCT_MAX_R)) {
      const s = mix32(SEED ^ hash3(sgx, sgy, L.id));   // D6 — per-structure seed
      const g = L.build(s, sgx, sgy);                  // deterministic full geometry
      stampIntersection(g, out, cx, cy, L.priority);   // idempotent per-cell resolve
    }
  }
  // pass 3: temp init (L9) — rewrite temp byte from ambient profile; LAVA overrides
}
```

Priority (ascending; the stamp loop's fixed order implements it): strata < worms/carve < veins (write only into remaining solid) < pockets (write fluid only into solid; cancel on void contact) < vaults (override everything but bedrock) < decor (write only onto AIR adjacent to solid). Machines never appear at gen; MACHINE band 240–255 is runtime-only (D10).

Sleep/streaming interaction: freshly generated chunks start asleep unless they contain unsupported matter (fluid pocket ruptured by a neighboring pre-dug chunk, falling decor); §5.12 owns wake rules, §5.13 owns which chunks are generated vs loaded.

### 5.10.7 Output = §2 cell words directly

Worldgen emits final packed Uint32 words — no intermediate representation (D14). Field assembly: `matId` from the resolve above; `variant = posHash(x,y,SEED) & 15` (never stored, D15); `aux` = moisture for topsoil (DIRT aux=3 [S: 0–15]), else 0; `temp` = L9; `vel=0`; `life=0`; `parity=0` with the sim starting at tick=1 so no cell reads as already-updated on the first tick [S convention, D3].

Worked example — one column, WORLD_MED (H=576), x=700, SEED=0xC0FFEE, TEMPERATE biome, h(700)=214 [S: illustrative values; word layout per §2]:

| y range | material | representative word | decode (life·par·vel · temp · aux · var · mat) |
|---|---|---|---|
| 0–212 | AIR | `0x00230B00` @ y=50 | temp 0x23=280 K (10 K lapse @164 cells above h, BASELINE_K 290), var 0xB, matId 0 |
| 213 | SEED (decor hit) | `0x0025021B` | temp 0x25=296 K, var 2, matId 27 |
| 214–225 | DIRT topsoil, moist | `0x00253603` @ y=218 | temp 0x25, aux 3 (moisture), var 6, matId 3 |
| 226–261 | SAND | `0x00240D04` @ y=240 | temp 0x24=288→295 K band, var 0xD, matId 4 |
| 262–299 | STONE | `0x00250802` | matId 2 |
| 300–303 | ORE_VEIN (L5 intersect) | `0x00250107` | matId 7 |
| 304–319 | STONE | `0x00250C02` | |
| 320–336 | AIR (L3+L4 cave) | `0x00250400` | temp 0x25=296 K (geotherm) |
| 337–359 | STONE | `0x00250202` | |
| 360–368 | WATER (L6 sealed pocket) | `0x0025090F` | matId 15, aux 0 (no dissolved cargo) |
| 369–499 | STONE (deep) | `0x00260A02` @ y=480 | temp 0x26=304 K |
| 500–502 | FLUXITE (L5) | `0x0026031D` | matId 29 |
| 503–530 | STONE | `0x00260602` | |
| 531–560 | LAVA (mantle) | `0x00BC0512` @ y=545 | temp 0xBC=1504 K (LAVA_TEMP_K 1500 quantized) override, matId 18 |
| 561–571 | SCORIA crust | `0x0057021C` | temp 0x57=696 K (lava-adjacent blend), matId 28 |
| 572–575 | BEDROCK | `0x003E0801` | temp 0x3E=496 K [S], matId 1 |

All example words have vel=0, parity=0, life=0 (bits 24–31 contribute nothing above bit 23 except where noted — none here). Note the WATER pocket and LAVA/SCORIA interface are gen-time metastable by construction (sealed; crust between lava and void) so a fresh world does not spend its first seconds simulating its own collapse [S design goal; falsify: profile tick 1–600 of a fresh WORLD_MED — moving-cell count should be <1% of cells].

## 5.11 Rendering

### 5.11.0 Shipped-game ground truth

The demo renders through PixiJS 7.2.0-beta: sim workers write final RGBA directly into a SharedArrayBuffer-backed w×h×4 ImageData "frame" plane; the main thread composites it via Pixi sprites/filters, with 34 GLSL shaders including a custom fog/light filter (`uDrawUndergroundFog`), ~26 auxiliary Canvas2D contexts (minimap et al., `minimapSize: 1600`), `cellSize: 4` screen px per cell, and a disabled `useExperimentalRenderer` flag [V: demo bundle]. So the shipped pipeline is **CPU-composited color, full-frame texture upload**: at 1280×1280 that is 1280×1280×4 = 6.55 MB/frame [V sizes, I arithmetic] ≈ 393 MB/s at TICK_HZ=60 — viable at demo scale, and precisely the strategy that does not scale to WORLD_BIG (math in §5.11.2). Players reported the browser build suffering under the lighting shaders [U: forum snippet]. Our design inverts the division of labor: workers ship raw **cell words**, the GPU does all color derivation (D12). Internals of the shipped shaders are unknowable without decompilation; everything below the ground-truth paragraph is our design.

### 5.11.1 WebGL2 primary path (D12)

One `R32UI` texture holds the world's cell words verbatim — the render-side copy of `grid` (§5.1). No color is ever computed on the CPU.

| GPU resource | Format | Size (WORLD_MED / WORLD_BIG) | Bytes | Filter |
|---|---|---|---|---|
| `uGrid` cell texture | R32UI (`RED_INTEGER`/`UNSIGNED_INT`) | 1024×576 / 4096×2304 | 2.36 MB / 37.75 MB [I arithmetic] | NEAREST (integer textures forbid LINEAR) [V: GLES 3.0 spec] |
| `uPalette` | RGBA8 | 256×32 (`PALETTE_W=256` × `PALETTE_ROWS=32` [S]) | 32 KB | NEAREST |
| `uMatFlags` | R8UI | 256×1 | 256 B | NEAREST |
| `uLight` coarse light grid | RGBA8 | 128×72 / 512×288 (§5.11.7) | 36 KB / 590 KB | LINEAR |
| `uSummary` LOD/minimap | RGBA8 + mips | 128×72 / 512×288 (§5.11.8) | 48 KB / 786 KB w/ mips | LINEAR_MIPMAP_LINEAR |

4096×2304 fits under the universal WebGL2 `MAX_TEXTURE_SIZE ≥ 4096` guarantee [V: GLES 3.0 spec]; worlds wider than 4096 tile across multiple textures (one per 4096-column band, draw call each) [S].

Palette layout: column = `matId` (0–255), rows 0–15 = base RGBA per `variant`, rows 16–31 = emissive RGBA per `variant` (A = emissive intensity). `uMatFlags` bit assignments [S]: bit0 liquid, bit1 gas/wisp, bit2 emissive-eligible, bit3 temp-glow (LAVA/SCORIA band), bit4 machine (matId ≥ 240, redundant fast path).

Fragment decode (fenced outline, language-agnostic; runs once per screen pixel over a fullscreen/viewport quad):

```
// uniforms: uGrid (usampler2D), uPalette, uMatFlags, uLight, uCamOrigin, uZoom, uTick
cell    = ivec2(floor(uCamOrigin + fragCoord / uZoom))     // screen -> world cell
word    = texelFetch(uGrid, cell, 0).r
matId   =  word         & 0xFFu                            // bitfield per §5.1 (D2)
variant = (word >> 8u)  & 0xFu
temp    = (word >> 16u) & 0xFFu
flags   = texelFetch(uMatFlags, ivec2(matId, 0), 0).r
if (flags & (LIQUID | GAS)) variant &= 0x7u             // fluid classes: bit 11 is the flowDir field (§6.1), not color — 3-bit variant

base    = texelFetch(uPalette, ivec2(matId, variant),        0)
emis    = texelFetch(uPalette, ivec2(matId, 16u + variant),  0)

h       = hash2(cell)                                      // lowbias32-style mix of x,y — same
                                                           // finalizer family as D6, no state
base.rgb *= 1.0 + JITTER_AMP * (h * 2.0 - 1.0)             // positional grain, zero storage

if (flags & LIQUID)     base = fluidShade(base, cell, matId)   // §5.11.5
if (flags & TEMP_GLOW)  emis.a = max(emis.a, smoothstep(0.6, 1.0, float(temp)/255.0))

light   = texture(uLight, (vec2(cell) + 0.5) / (LIGHT_COARSE * worldSize))  // bilinear
color   = base.rgb * light.rgb + emis.rgb * emis.a
OUT0    = vec4(color, 1.0)
OUT1    = vec4(emis.rgb * emis.a, 1.0)                     // MRT -> bloom (§5.11.6)
```

Decode cost: 3–5 texel fetches + ~20 ALU ops per screen pixel; at 1920×1080 ≈ 2.07 M px ≈ 8–10 M fetches — well under 1 ms on any GTX-960-class GPU (the game's own rec spec [V: Steam page]) [I]. `parity`, `vel`, `life`, `aux` are ignored by the base decode; `life` optionally modulates FIRE/SMOKE alpha fade [S].

### 5.11.2 Upload strategy and partial updates

**Why full-frame upload dies at WORLD_BIG.** Full grid = 37.75 MB (§6 constitution). At 60 Hz that demands 2.27 GB/s [I arithmetic] *sustained through `texSubImage2D` from a JS typed array*, whose effective throughput is ~0.5–2 GB/s for large uploads (mandatory copy out of the JS heap + format validation + driver staging) [I: class estimate; measure in M1, §6.10]. One full upload alone is 19–75 ms — over the entire frame budget before a single sim op runs. WORLD_MED full upload (2.36 MB, 1.2–4.7 ms [I]) is survivable but wasteful. Conclusion: dirty-region upload is mandatory, not an optimization.

**PBO-less reality.** WebGL2 exposes `PIXEL_UNPACK_BUFFER`, but no buffer mapping exists in WebGL at all — filling the PBO is itself a `bufferSubData` copy from the JS heap, so PBOs buy zero-copy nothing and add a hop; browsers already pipeline `texSubImage2D` internally [I]. Ignore PBOs. The one WebGL2 feature that matters is **`UNPACK_ROW_LENGTH`**: set it to `W` and `texSubImage2D` can source a sub-rectangle directly from the full flat `grid` Uint32Array at an offset — no per-chunk staging repack [V: GLES 3.0 pixel-store semantics]. Under D4 (SAB) the render thread reads `grid` directly; under D5 the migrated dirty chunk payloads land in a render-side mirror first (§5.12).

**Strategy (per frame):**

1. Cull: candidate set = dirty chunks (sim dirty flags, §5.12) ∩ (viewport + `VIEW_MARGIN=1` chunk border [S: range 1–2]). Off-screen dirty chunks keep their flags; a chunk entering view uploads once regardless of dirtiness (tracked by per-chunk `lastUploadedTick`).
2. If dirty fraction of the *visible* chunk set < `UPLOAD_COALESCE=0.3` [S: range 0.15–0.5; falsified by M1 timing crossover]: one `texSubImage2D` per dirty chunk (64×64 = 16,384 B each).
3. Else: coalesce horizontally adjacent dirty chunks in each chunk row into one span upload (fewer calls, same bytes); above ~70% visible-dirty, upload the bounding rect of the visible region in one call.
4. Per-call fixed overhead ~5–30 µs [I: class estimate]; the coalescing rule exists because at high dirty counts call overhead dominates bytes.

Viewport bound: at `cellSize` 4 [V: demo bundle] on 1920×1080, visible = 480×270 cells ≈ 8×5 chunks → ≤ ~54 chunks with margin → worst case fully-dirty viewport = 0.88 MB, < 1.5 ms [I]. The hostile case is *zoomed-out* view of an active world; §5.11.8's LOD path caps it by switching the source to `uSummary`.

**Cost table** (upload only; ms = bytes/(0.5–2 GB/s) + calls×(5–30 µs), all [I: class estimates, M1 measures]):

| World | dirty % of chunks | chunks | bytes/frame | WebGL2 ms | Canvas2D ms (fill+putImageData, §5.11.3) |
|---|---|---|---|---|---|
| MED (144 ch) | 1% | 2 | 32 KB | <0.1 | <0.1 |
| MED | 10% | 14 | 229 KB | 0.1–0.5 | 0.2–0.6 |
| MED | 25% | 36 | 590 KB | 0.3–1.0 | 0.6–1.5 |
| MED | 100% | 144→1 call | 2.36 MB | 1.2–4.7 | 2.5–6 (+composite) |
| BIG (2304 ch) | 1% | 23 | 377 KB | 0.3–0.9 | 0.4–1.0 |
| BIG | 5% | 115 | 1.84 MB | 1.0–3.0 | 2–5 |
| BIG | 10% | 230 | 3.69 MB | 2–6 (coalesce) | 4–9 (viewport-culled only) |
| BIG | 100% | full | 37.75 MB | 19–75 — **impossible** | 35–150 — impossible |

BIG rows assume no viewport cull (worst case: whole world visible via LOD); with the §5.11.8 summary-texture switch, zoomed-out frames upload the 590 KB summary instead — 0.3–1.2 ms flat [I].

### 5.11.3 Canvas2D ImageData fallback

Trigger: WebGL2 context creation fails, or R32UI/`texelFetch` path fails validation [S: expected on <1% of desktop targets [I]].

- One `ImageData(64,64)` + Uint32Array view per **visible** chunk, pooled (≤ ~60 alive), not per world chunk.
- Palette LUT in JS: `Uint32Array(256*16)` of premultiplied ABGR (endian-fixed at boot), indexed `lut[matId<<4 | variant]`. Jitter: multiply via a second LUT of 16 brightness steps keyed on `(x*0x9E3779B1 ^ y*0x85EBCA77) >>> 28` [S] — same hash family as D6, so fallback and shader produce statistically identical grain (not bitwise: acceptable, render-only).
- Fill loop ≈ 4096 cells × 2–4 ns ≈ 8–16 µs/chunk; `putImageData` with dirty-rect args ≈ 5–15 µs/chunk [I: class estimates]. Chunks land 1:1 on an offscreen canvas; one `drawImage` scales/translates it to the screen (putImageData ignores the canvas transform, hence the two-stage composite).
- Not implementable in the fallback: per-pixel lighting, fluid depth shading, bloom. Degraded substitutes: light grid applied per-chunk as a `globalAlpha`-modulated black overlay at 8×8 resolution [S]; emissive materials get pre-brightened LUT entries; no bloom. Fluid crest only, computed CPU-side for surface cells during fill (one row-above check — cheap).
- Budget: MED ≈ 1–4 ms typical; BIG only viable viewport-culled at ≤10% visible-dirty ≈ 4–9 ms [S: range; falsified by M1] — the fallback ships, but WORLD_BIG at full zoom-out is declared out of scope for it (§6.8 fidelity matrix).

### 5.11.4 Palette and per-cell variance without per-cell storage

Rule (D12, D15): the `variant` bits (4; 3 for LIQUID/GAS classes, whose bit 11 is the sim-owned flowDir field — §6.1) are the **only** per-cell color state, written once at cell creation, never mutated by rendering, never persisted (§5.13 regenerates them — render-only state). Everything else is derived:

- **Positional grain**: `hash2(x,y)` in-shader (lowbias32-family finalizer, D6's mix32 without tick/stream terms) → luminance jitter `±JITTER_AMP=0.06` [S: range 0.02–0.12; falsify: 0.12+ reads as noise on STONE at cellSize 4, 0.02 reads flat]. Deterministic per world position: a cell that moves *changes* grain — correct, matches falling-sand idiom (grains shimmer while flowing, freeze when settled) [I: matches observed genre behavior incl. shipped game].
- **`variant` = creation-time identity**, not decoration: ORE_VEIN richness (variant 0–15 → yield hint, §5.9), FLUXITE glow phase, WOOD grain band, WET_SAND wetness tint. Worldgen (§5.10) and reactions (§5.5) assign it; a transform that rewrites `matId` chooses whether to preserve or reroll `variant` per the reaction table.
- **Temporal effects** (FIRE flicker, water glint) hash `(x, y, uTick >> k)` — still zero storage; `uTick` is a uniform.

Consequence for D15: palette edits are hot-reloadable (32 KB re-upload) with zero sim impact; saves carry no color.

### 5.11.5 Fluid surface treatment

All neighbor-aware, in-shader, reading only `uGrid` — no sim-side surface tracking.

```
fluidShade(base, p, matId):
  above = matOf(texelFetch(uGrid, p + ivec2(0,-1)))
  if (flagsOf(above) & (GAS | AIR)):                       // surface cell
      base.rgb = mix(base.rgb, base.rgb * 1.6 + 0.08, CREST_MIX)   // lighter crest
      // sparse specular line: temporal glints on the crest
      if (hash3(p, uTick >> 3) < SPEC_P) base.rgb += vec3(0.5)
  else:                                                    // submerged: depth darkening
      d = 0
      while (d < DEPTH_MARCH && matOf(texelFetch(uGrid, p - ivec2(0, d+1))) == matId): d++
      base.rgb *= pow(DEPTH_FALLOFF, float(d))             // Beer–Lambert approximation
  return base
```

- `CREST_MIX=0.35` [S: 0.1–0.6; falsify: surface line invisible / cartoon-white].
- `SPEC_P=0.02` [S: 0–0.1] per crest pixel per 8-tick window.
- `DEPTH_MARCH=8` [S: 4–16] — distance-to-surface *approximation*: march straight up, stop at first non-same-liquid cell or cap. Saturates at 8 cells depth; deeper water is uniformly dark, which is visually correct [I]. Diagonal overhangs misread depth by design — invisible in practice.
- `DEPTH_FALLOFF=0.93` per cell [S: 0.85–0.97; falsify: 8-deep pond reading opaque black (too low) or flat (too high)]. Per-material override column in §6.2 (OIL darker ≈0.88, ACID ≈0.95) [S].
- Cost ceiling: full-screen liquid at 1080p = 2.07 M px × ≤9 fetches ≈ 18.6 M texel fetches, texture-cache-friendly (vertical locality) — < 1 ms GTX-960 class [I]. Non-liquid pixels pay 1 flag test.
- LAVA uses the same path with crest → brighter emissive rather than white light; STEAM/CLOUD skip depth (gas flag wins).

### 5.11.6 Emissive materials, fire, glow

- Emissive source of truth = palette rows 16–31 (§5.11.1): per (matId, variant) RGBA, A = intensity. Emissive-by-temperature (LAVA cooling to SCORIA dims smoothly) via the `TEMP_GLOW` flag ramp on `temp` — continuous glow across the phase boundary without extra state [S].
- Main pass writes emissive to MRT attachment 1 (RGBA8, viewport-sized).
- **Cheap bloom** [S]: downsample the emissive target by `BLOOM_DOWNSCALE=4` [S: 2–8] with LINEAR blits (2 successive ×2 blits), separable 5-tap Gaussian horizontal+vertical at quarter res, then one additive fullscreen composite. Three tiny passes over 480×270; GPU cost 0.1–0.4 ms [S: falsify by GPU timer query in M1]. FIRE/SPARK `life` field scales intensity → natural fade-out.
- Fallback tier and low-power mode: skip bloom entirely; emissive still reads (it is baked into OUT0). Bloom is decoration, never information [S: design rule — nothing gameplay-relevant is only visible in bloom].

### 5.11.7 Lighting model

Shipped game: lights are a worldgen blueprint layer + fog/light shader filters [V: demo bundle]; algorithm internals unknowable. Our design:

- **Coarse light grid, 8×8 cells per texel** (same lattice as the D8 ambient field and §5.11.8 summaries — one shared coarse indexing scheme). Sizes: MED 128×72 = 9,216 texels; BIG 512×288 = 147,456 texels [I arithmetic].
- Inputs per coarse texel, maintained incrementally on chunk-dirty: opacity = fraction of light-blocking cells in the 8×8 block (byproduct of the §5.11.8 dominant-material histogram), emitter sum = accumulated during the sim sweep for emissive matIds (LAVA, FIRE, FLUXITE, machine lights).
- **Sky flood**: per coarse column, top-down: `L = 1` while cumulative opacity < ε; then `L *= (1 - opacity)^k` per texel descended [S: k=1]. Gives hard daylight shafts through open digs.
- **Propagation**: `LIGHT_ITERS=4` [S: 2–8] Jacobi box-blur passes over (skyL + emitters), each tap attenuated by destination opacity → light bleeds ~4 coarse texels (32 cells) into caves, soft-edged.
- Run every `LIGHT_PERIOD=4` ticks [S: 1–8] on a worker (D4) or the render thread idle slice (D5). Cost: BIG 147k texels × 4 iters × ~10 ops ≈ 6 M ops ≈ 1–3 ms [I: class estimate] — at period 4, amortized ≤0.75 ms/frame. MED: <0.1 ms.
- Upload RGBA8 (RGB = colored light, A = raw sky factor for §5.4 evaporation reuse [S]); LINEAR filter; the fragment shader's single bilinear `texture()` gives smooth 8×8→per-pixel upsample for free. Optional: 2×2 dither on the sampled light to hide the bilinear diamond pattern [S].
- Deliberately NOT per-cell flood lighting (Terraria-style): per-cell light at BIG is 9.4 M cells of state + propagation — the coarse grid is 1/64 the work and visually sufficient at cellSize ≤ 4 [I: shipped game also filters at coarse granularity per its fog filter uniforms].

### 5.11.8 Camera zoom and LOD past 1 px : 1 texel

`uGrid` is R32UI → NEAREST-only, `generateMipmap` invalid on integer formats [V: GLES 3.0 spec]. Zooming out past 1 screen px per cell with raw texelFetch = severe shimmer. Two regimes:

- **1.0 ≥ zoom > ZOOM_LOD=0.25** [S: 0.125–0.5]: render the visible cell region 1:1 into an offscreen RGBA8 FBO, then LINEAR-downsample to screen (one blit; two chained ×2 blits below zoom 0.5 to keep the box filter ≤2:1 per step — aliasing control). FBO ceiling: visible cells at zoom 0.25 on 1080p = 1920×1080×4²... bounded by clamping to FBO 4096×2304 worst case = 37.75 MB VRAM, desktop-acceptable [S]; render cost 1–3 ms GPU [I].
- **zoom ≤ ZOOM_LOD**: switch source to `uSummary` — the **manual summary texture**: dominant matId per `SUMMARY_BLOCK=8`×8 cells, resolved CPU-side through the palette (variant 0, no jitter) to RGBA8, with a real GL mip chain (`generateMipmap` — legal on RGBA8) for arbitrary further zoom-out with trilinear filtering. GL mips of the *cell* texture are impossible (integer format) AND semantically wrong (averaging matIds is nonsense); mipping the *resolved color* summary is both legal and correct [I: engineering necessity].
- Dominant-material computation: per dirty chunk, 64 blocks × 64-cell histogram over a 256-entry scratch (reset by touched-list) ≈ 3–8 µs/chunk [I]; runs in the upload-prep pass, updates both `uSummary` texels and the minimap. Tie-break: highest density wins [S] (a half-water half-sand block reads as sand — falsify: shorelines flickering at far zoom; alternative tie-break = last-frame winner for hysteresis).
- Switch hysteresis ±10% around ZOOM_LOD to prevent popping [S]; light grid still applies in summary mode (same coarse lattice — multiply is index-aligned).

### 5.11.9 Parallax background layers

- 2–3 static RGBA8 layers [S], each ≤ viewport-sized, drawn back-to-front before the world pass with scroll factors 0.2 / 0.5 / 0.8 [S: purely aesthetic]; cost ≈ 3 quads, negligible.
- **Background cell plane** [S, optional — T1 only, §7]: a second non-simulated matId grid at SUMMARY_BLOCK resolution (BIG: 512×288 R8UI), generated by §5.10 worldgen as "distant rock strata", rendered through the same decode shader with a `uBackdrop` uniform: palette ×0.45 brightness, no fluid/emissive paths, drawn behind AIR cells only (foreground shader discards where matId==AIR, backdrop shows through). Adds one texture + one draw ≈ 0.2–0.5 ms [S]. Not simulated, not saved beyond its seed (D14 regenerates).

### 5.11.10 Minimap

- Source = the same summary buffer as §5.11.8 — zero additional bookkeeping. Two resolutions: 1 px per 8×8 block (MED 128×72, BIG 512×288) for the zoomed minimap, 1 px per chunk (BIG 64×36) for the overview strip; the per-chunk color = dominant of the chunk's 64 block summaries, folded in the same pass [S].
- Redraw: only rows containing dirty chunks, at ≤ `MINIMAP_HZ=10` Hz [S: 2–30; falsify: visible minimap lag on floods] — a minimap is glanceable, not frame-accurate. Implementation: tiny Canvas2D `putImageData` (it is UI, not world; the fallback path shares it verbatim). Fog-of-war mask ANDed in from the exploration plane (§5.10) [S].
- Comparandum: demo `minimapSize: 1600` with Canvas2D contexts [V: demo bundle] — consistent with CPU-side minimap being cheap at these resolutions.

### 5.11.11 Render frame budget

All [S: class estimates with ranges; M1 (§6.10) measures each row on the two reference machines; falsified by any row exceeding its ceiling at the stated dirty %].

| Stage | WORLD_MED (typical / worst) | WORLD_BIG (typical ≤10% visible-dirty / worst) |
|---|---|---|
| Dirty scan + cull + summary update (CPU) | 0.05 / 0.3 ms | 0.2 / 1.0 ms |
| texSubImage2D uploads (CPU) | 0.1 / 1.0 ms | 0.5 / 3.0 ms |
| Light grid (CPU, amortized /4) | <0.05 / 0.1 ms | 0.3 / 0.8 ms |
| Main decode pass (GPU) | 0.3 / 0.8 ms | 0.4 / 1.2 ms |
| Fluid shading increment (GPU) | 0.1 / 0.5 ms | 0.1 / 0.6 ms |
| Bloom (GPU) | 0.1 / 0.4 ms | 0.1 / 0.4 ms |
| LOD blit or summary path (GPU) | 0.1 / 0.5 ms | 0.2 / 1.0 ms |
| Minimap (CPU, amortized) | <0.05 ms | <0.1 ms |
| **Total render** | **≈0.8 / 3.6 ms** | **≈1.9 / 8.1 ms** |

Budget stance: render must stay ≤ 4 ms at BIG-typical so the sim keeps ≥ 12 ms of the 16.67 ms frame (§5.12); the worst-case column is tolerated only on camera-teleport frames (full visible-region re-upload) and zoom transitions. CPU upload cost lands on the render thread, not the sim workers, under both D4 and D5. GPU timings assume GTX-960-class minimum [V: Steam page rec spec anchor]; Canvas2D fallback budget in §5.11.3.

## 5.12 Performance architecture

Owns: chunk-size rationale, dirty/active tracking, sleeping/wake, worker topology (shipped reconstruction + our D4/D5 designs), per-tick cost models, frame budgets, SIMD/WASM boundary, and the corrections to the commissioning brief's performance targets (constitution §6). Topology diagrams in §6.6. Tick-loop pseudocode in §6.4; tunables sheet in §6.7; harness measurements referenced here (M1, M4…) are §6.9 milestones, run under the §6.10 harness.

### 5.12.1 Chunk size: CHUNK = 64

`CHUNK = 64` (64×64 cells/chunk) `[S: range 32–128; falsified by M1 profiling matrix below]` (D1). One packed Uint32 per cell (D2) makes a chunk's slab **64×64×4 B = 16,384 B = 16 KB** `[I: arithmetic]`.

Selection arguments:

| criterion | CHUNK=32 | **CHUNK=64** | CHUNK=128 | shipped chunkSize=40 `[V: demo bundle]` |
|---|---|---|---|---|
| slab bytes (packed u32) | 4 KB | **16 KB** | 64 KB | 6.4 KB (if packed; shipped uses plain JS arrays, so N/A) |
| fits L1d (32–48 KB typical `[I: current x86/ARM cores]`) | yes, wastefully | **yes, ~half of L1d incl. halo rows** | no → L2 resident | yes |
| chunk count @ WORLD_BIG 4096×2304 | 9216 | **2304** | 576 | ≈5,898 (102.4 × 57.6 — non-integral, does not tile) |
| per-chunk metadata + job/queue overhead | 4× of 64 | **1×** | 0.25× | ~2.5× |
| dirty-rect granularity (worst wasted sweep when 1 cell active) | 1,024 visits | **4,096 visits** | 16,384 visits | 1,600 visits |
| halo copy overhead ratio, halo = MAX_MOVE = 8: ((C+16)²−C²)/C² | 125% | **56%** | 27% | 96% |
| seam length per area (4/C, cells of border per cell) | 1/8 | **1/16** | 1/32 | 1/10 |
| index math | shifts/masks | **shifts/masks (x>>6, x&63, i = (y&63)<<6 \| (x&63))** | shifts/masks | div/mod by 40 (no shift; JIT strength-reduces but chunk coords stay mul-heavy) |
| D4 checkerboard constraint 2×MAX_MOVE ≤ CHUNK (§5.12.6) | MAX_MOVE ≤ 16 ok | **≤ 32, wide margin** | ≤ 64 | ≤ 20 ok |
| 8×8 coarse-field alignment (D8: ambient; §5.4 humidity) | 4×4 coarse cells | **8×8 coarse cells exactly** | 16×16 | 5×5 (aligned but odd count) |

- **vs 32**: dirty-rect granularity is better, but 4× the chunk count multiplies queue entries, sleep bookkeeping, per-chunk aux-plane headers (D2), and D4 phase-barrier work items; halo-copy ratio on the D5 path more than doubles (125% vs 56%). Sub-chunk dirty *rects* (§5.12.2) already recover fine granularity inside a 64 chunk, so 32's only advantage is redundant.
- **vs 128**: 64 KB slab evicts L1d during the sweep (each row visit streams 512 B; 128 rows + halo = >64 KB working set), and worst-case wasted visits per lone active cell quadruple. Sleeping becomes coarser: one dripping cell keeps 16,384 cells' chunk awake.
- **vs shipped 40 / 80-cell thread columns** `[V: demo bundle: chunkSize: 40; thread columns 2×chunkSize = 80 cells wide]`: 40 is not a power of two (index math, mask-free wrap, and mip-style coarse fields all pay), does not tile our world sizes, and the 80-cell column width exists to serve the shipped interleaved round-robin decomposition (§5.12.4), not cache or dirty-rect economics. The shipped sim also stores cells in plain 2D JS arrays `[V: demo bundle]`, so none of the cache arithmetic above applied to it — chunk size there is purely a bookkeeping granule.
- **Noita anchor**: 64×64 chunks with per-chunk dirty rects, 4-pass checkerboard, 32-pixel max-travel guarantee `[V: Noita GDC]` — the shipped-and-proven configuration closest to our D3/D4 update model, and its 2×32 ≤ 64 travel bound is exactly the constraint we re-derive in §5.12.6.

Decision stands unless M1 (profiling matrix: sweep time × {32, 64, 128} × {flood, cave-drip, factory} scenes) shows ≥15% total-tick win for another size `[S: acceptance threshold]`.

### 5.12.2 Dirty rects and active-cell tracking

Per-chunk state (SoA arrays indexed by chunkId, not per-chunk objects) `[S design]`:

```js
// all Int16/Int32Array of length numChunks (SoA)
curX0, curY0, curX1, curY1     // dirty rect being SWEPT this tick (local coords, inclusive; x0>x1 => empty)
nxtX0, nxtY0, nxtX1, nxtY1     // dirty rect being BUILT for next tick
activeCount                    // cells that moved/reacted this tick (Int32)
quietTicks                     // consecutive ticks with activeCount==0 (Uint8, saturating)
awake                          // 0/1 (Uint8); doubles as membership flag in the awake-list
```

Rules `[S design; the shipped bundle's world fields `updatedCellPositions` and `deferredChunkReports` are [V: demo bundle] evidence of the same two ideas — a per-tick updated-cell set, and cross-chunk effects queued for deferred application]`:

1. **Sweep reads `cur`, writes `nxt`.** The tick sweeps only `cur` rect rows (bottom-up per D3), expanded by 1 cell on all sides (so cells adjacent to last tick's activity get re-evaluated; a cell can only become able to move if something within its 8-neighborhood changed — same closure argument as §5.12.3's wake ring).
2. **Every write** (move destination, move source, reaction rewrite, machine port emit, particle reinsertion, brush) calls `touch(x,y)`:

```js
function touch(x, y) {                 // global coords
  const c = chunkId(x, y);            // ((y>>6)*chunksX + (x>>6))
  const lx = x & 63, ly = y & 63;
  if (!awake[c]) wake(c);             // §5.12.3
  if (lx < nxtX0[c]) nxtX0[c] = lx;  if (lx > nxtX1[c]) nxtX1[c] = lx;
  if (ly < nxtY0[c]) nxtY0[c] = ly;  if (ly > nxtY1[c]) nxtY1[c] = ly;
  activeCount[c]++;
  // border-adjacency: writes in the outer WAKE_RING ring arm the neighbor (§5.12.3)
  if (lx < WAKE_RING)        armNeighbor(c, -1,  0, x, y);
  if (lx > 63 - WAKE_RING)   armNeighbor(c, +1,  0, x, y);
  if (ly < WAKE_RING)        armNeighbor(c,  0, -1, x, y);
  if (ly > 63 - WAKE_RING)   armNeighbor(c,  0, +1, x, y);   // corners arm two; diagonal neighbor armed via both
}
```

3. **End of chunk update**: `cur ← nxt` (copy 4 shorts), `nxt ← empty` (x0=64, x1=−1), render dirty list gets the union of old `cur` and new `cur` (cells vacated AND cells arrived both need re-upload, §5.11).
4. **Single-buffer safety** (D3): because update is in-place with parity guard, `touch` during the sweep may grow `nxt` below the current scan line; that is correct — those cells re-run next tick, not this tick. Cells touched *above* the scan line in the same chunk are still reached this tick and the parity bit prevents double-move.
5. **Rect vs count**: the rect gives the sweep loop bounds; `activeCount` gives the sleep decision and the load-balance weight for the D4 job queue (chunk job cost estimate = rect area, not chunk area).
6. One rect per chunk, not a rect list: a chunk with two distant active blobs sweeps the bounding rect. Accepted waste, bounded by 4,096 visits `[S: revisit only if M1 shows >20% of sweep time in blank rect interior]`.

Cost: `touch` is ~10 ops on the hot path. At 1 M writes/tick (heavy flood) ≈ 10 M ops ≈ 0.3–1 ms `[I: JS op throughput class]` — acceptable; below the sweep cost it is amortizing.

### 5.12.3 Chunk sleeping and wake propagation

`SLEEP_TICKS = 4` (constitution §4): a chunk with `activeCount == 0` for `SLEEP_TICKS` consecutive ticks leaves the awake list. Sleeping chunks cost zero sweep time; the world settles to O(awake) not O(area).

```js
function endOfTick(c) {
  if (activeCount[c] === 0) {
    if (++quietTicks[c] >= SLEEP_TICKS) { awake[c] = 0; removeFromAwakeList(c); }
  } else quietTicks[c] = 0;
  activeCount[c] = 0;
}

function wake(c) {                       // the ONE wake API — everything goes through this
  if (awake[c]) return;
  awake[c] = 1; quietTicks[c] = 0;
  addToAwakeList(c);
  nxtRect(c).growToFullChunk();          // conservative: first tick after wake sweeps whole chunk,
}                                        // rect re-tightens by itself the following tick
```

**Wakers** — every source of change must call `touch` (which calls `wake`); enumerated so none is forgotten:

| waker | call site |
|---|---|
| CA movement/reactions | sweep inner loop (move commit, reaction commit) |
| cross-border writes | mover lands ≤ MAX_MOVE into a neighboring chunk → `touch` at destination |
| border-adjacent writes | `armNeighbor` in `touch` (the WAKE_RING rule, below) |
| rain / weather spawns (§5.4) | CLOUD precipitation writes WATER/SNOW cells |
| machines (§5.8) | port emit/intake, belt surface advance, shaker agitation — wake their footprint chunks every tick they run |
| player brush / tools / explosions (§5.14) | brush stamp bounding box → `touch` each written cell; explosion → wake all chunks in blast radius |
| particle reinsertion (D9) | landing write |
| heat phase-flips (§5.6) | ambient-driven per-cell temp crossing a phase point rewrites the cell |
| chunk load-in (§5.13) | freshly generated/deserialized chunks wake for `SLEEP_TICKS` ticks to settle |

**The classic bug and the rule that kills it.** Failure scenario: a sand column fills chunk A; it settles; A sleeps. Acid (or a machine intake, or dissolving support) in chunk B directly below eats the cell under A's bottom row. B is awake (it changed), but nothing scans A — CA moves are initiated by the *mover's* own scan, and A's cells are never visited. The column hangs in mid-air forever. Every chunked falling-sand engine hits this once `[I: engineering necessity; Noita's per-chunk dirty rects imply the same neighbor-marking discipline [V: Noita GDC] without spelling the rule out]`.

Rule: **any write within WAKE_RING cells of a chunk border wakes the adjacent chunk and seeds its `nxt` rect with the mirrored border band** (the `armNeighbor` calls in `touch`). `WAKE_RING = 1` `[S: range 1–2; sufficient iff every movement/reaction trigger predicate reads only the 8-neighborhood — true for §5.3 movement and §5.5 reactions; REPOSE slope checks read 2 cells laterally (§5.3), which is why armNeighbor seeds a band, not a single cell; falsified by the frozen-column repro in §6.10 T-wake]`. Removal counts as a write: turning a cell to AIR calls `touch` exactly like filling one. `armNeighbor(c,dx,dy,x,y)` = `wake(n)` + extend `nxt(n)` to include the cells of n's border band Chebyshev-adjacent to (x,y).

Corner case: diagonal neighbor. A write at a chunk corner arms the two edge-adjacent neighbors; the diagonal chunk's corner cell is 8-adjacent to the write but sits in neither armed band. `armNeighbor` at a corner therefore also arms the diagonal chunk (both `lx` and `ly` conditions fire; the implementation arms `(dx,0)`, `(0,dy)`, and `(dx,dy)` when both fire) `[S design]`.

Wake is cheap and idempotent; over-waking costs one mostly-empty sweep (≤4,096 visits, early-out ~5–10 ops each `[I: §6 constitution class estimate]` ≈ 20–40 µs), so every rule above errs toward waking.

### 5.12.4 Worker topology — the shipped game, as verified reconstruction

The developer's public statement of the problem, verbatim `[V: dev itch comment — quote returned verbatim-identically across 2–3 independent search retrievals; the page itself was not directly fetchable, sole sourcing caveat for this document]`:

> "It's all JavaScript. The biggest problem is that I can't share arbitrary memory between threads so I have this convoluted solution that would be completely unnecessary in other languages. The simulation wouldn't be possible without multithreading so it's kind of frustrating but still fun to work on!"

The developer never publicly names SharedArrayBuffer. The datamined demo bundle (v0.0.5) resolves what the "convoluted solution" is `[V: demo bundle throughout this list]`:

| component | shipped fact |
|---|---|
| sim workers | `navigator.hardwareConcurrency − 2` simulation workers (webpack chunk 336) |
| manager | +1 dedicated **manager worker** (webpack chunk 546); EA ships js/manager-worker.js + js/simulation-worker.js `[V: mod tooling — sandforge-loader]` |
| wiring | full mesh of `MessageChannel` port pairs — each sim thread receives `{startingIndex, threadCount, ports[], managerPort}` |
| decomposition | world cut into vertical **thread columns 80 cells wide** (= 2×chunkSize 40), assigned **round-robin** to sim workers; demo world 1280 wide → 16 columns over the workers |
| seams | column-edge cells flagged (`isCellXAtThreadSeam`); cross-seam effects resolved by **cross-thread reporting** over the mesh; world carries `updatedCellPositions` and `deferredChunkReports` |
| shared memory | SharedArrayBuffers as **flat byte planes**: one w×h×4 (frame RGBA ImageData), one obstacle ImageData, three w×h single-byte planes (mapData, wallData, +1), plus small sync SABs (4, 3, 27, 4, 2, 32-Float32, 8 bytes) |
| atomics | **zero `Atomics.*` calls in the entire 2.5 MB bundle** |
| feature detection | **none** — no `crossOriginIsolated` or `typeof SharedArrayBuffer` check; SAB assumed present unconditionally |
| sim state proper | plain 2D JavaScript array of cell values + separate particle representation for moving matter — **not typed arrays** |
| main→worker channel (EA) | SharedArrayBuffers are the ONLY main→worker data channel; worker→main is an event; no main→worker messaging; engine exposes `workers.shared.create/get`; 281 methods/53 namespaces main-side vs 88/18 worker-side `[V: mod tooling — sandkit-surface-map]` |
| debug | overlay shows each sim thread's % of the 16.67 ms frame budget |
| corroboration | Steam rec spec: 6-core CPU (i5-9600K / Ryzen 5 1600) `[V: Steam page]` — a falling-sand game recommending 6 cores is multicore-dependent by design |

**Interpretation** `[I]`: what JavaScript denies the developer is sharing the *object graph*. The authoritative simulation state (cells as plain JS arrays, particles as JS objects) lives **per-worker**, sliced by thread column. What crosses threads is (a) flat SAB *projections* of the state — material/obstacle/frame byte planes written without Atomics — and (b) *messages*: seam-cell reports, deferred chunk reports, orchestration via the manager. Authoritative per-worker plain-JS state + flat SAB projections + message orchestration **is** the "convoluted solution": three representations of one world, kept coherent by hand, which in Rust/C++ would be one shared struct behind a mutex or a phase schedule.

**Critique** (each row: shipped choice → consequence → our counter-design):

| shipped choice | consequence | ours |
|---|---|---|
| interleaved 80-cell columns, round-robin | good static load balance (every worker holds columns spread across the map, so localized activity spreads across threads) but **maximal seam length**: 16 columns → 15 internal seams × 1280 rows ≈ 19,200 seam cells ≈ 1.2% of the world `[I: arithmetic on [V] layout]`; every particle crossing any of 15 seams needs a cross-thread report; seam frequency scales with worker count | D4: no persistent seams at all (phase-disjoint chunks); D5: 7 seams at 8 workers on contiguous stripes, dynamic balance from awake-chunk weights instead of interleaving |
| SAB planes with zero Atomics | **benign-data-race tolerance**: single-byte lanes cannot tear per element, and one-writer-per-column-region / last-write-wins on the frame plane makes races cosmetic (1-frame shimmer). But the JS memory model guarantees nothing about visibility ordering without Atomics — it works because x86/ARM cache coherence delivers eventual visibility in practice `[I]`. Fine for projections; unusable for authoritative state, which is why authoritative state had to stay per-worker | D4 keeps the *authoritative* grid in the SAB and buys correctness with the phase schedule + Atomics barrier, not per-access atomics — same near-zero access cost, actual guarantee |
| plain-JS 2D array cells + particle objects | pointer-chasing per cell (~8 B reference + boxed value/object 32–64 B vs our 4 B), cache-hostile row walks, GC pressure from particle churn. Plausibly the mechanism behind reported 15–20 fps dips underground/near big factories `[U: forum snippet]` — deep scenes = more active matter = more particle objects + more seam reports; a reported planned "big rewrite of the multithreading model" `[U: forum snippet]` is consistent | D2: one Uint32Array plane, zero per-cell allocation; particles SoA (D9) |
| `hardwareConcurrency − 2` | reserves main thread + manager; on 4 logical cores → 2 sim workers; on 2 cores → 0 (presumably clamped ≥1 `[I]`); generic pool defaults `hardwareConcurrency ‖ 4` `[V: demo bundle]` | `N_WORKERS = clamp(hardwareConcurrency − 2, 1, 8)` `[S: cap 8 — §5.12.5 cost models show sub-linear returns past 8 at our awake-set sizes; range 1–16]` |
| round-robin columns keyed to core count | **state layout depends on the machine**: column→thread assignment = f(hardwareConcurrency), so seam positions, report traffic, and update interleaving differ per machine `[V layout → I consequence]`; bit-identical replay across machines is off the table | D6 keyed RNG + schedule-invariant D4/D5 (§5.12.10) |
| no SAB detection | crashes at boot in any browser context without cross-origin isolation (§5.12.8) | boot-time `crossOriginIsolated` check → D4 else D5 |

### 5.12.5 Three clean architectures for our engine

All costs below at WORLD_BIG = 4096×2304 (2304 chunks, 37.75 MB grid `[I: arithmetic]`), 8 workers, ≤10% chunks awake (230 chunks, ≈943k cell-visits/tick, constitution §6). Anchor unit costs `[I: measured class, not this engine — every one re-measured in M4]`: postMessage overhead ≈ 5–20 µs/message (event-loop turn + structured-clone bookkeeping, transferables included); structured-clone copy bandwidth ≈ 1–3 GB/s; typed-array memcpy (`set`) ≈ 5–20 GB/s; Atomics.wait wake latency ≈ 5–20 µs.

**(a) SAB + Atomics + COOP/COEP, 4-phase checkerboard — D4, preferred.**
One SharedArrayBuffer holds the grid; workers run chunk jobs phase by phase (phase = (cx&1)+2*(cy&1)); within a phase no two jobs are 8-adjacent, so writes into own cells + ≤MAX_MOVE overreach into neighbors are lock-free by construction (§5.12.6). Work queue = Atomics counter over a phase's awake-chunk array; barrier = Atomics countdown + wait/notify. 4 barriers/tick.

```
T_a = 4·B + J·q + S_max                    per tick, wall
  B      barrier cost ≈ W wakeups ≈ 8×(5–20 µs)          ≈ 0.04–0.16 ms  → 4·B ≈ 0.2–0.6 ms
  J·q    job fetches: 230 jobs × ~0.2 µs Atomics.add     ≈ 0.05 ms
  S_max  slowest worker's sim share (§5.12.8)            ≈ 1.5–4 ms
  copies = 0, serialization = 0, messages = 0 steady-state
```
≈ **1.8–4.7 ms/tick wall** `[S: ranges above; falsified by M4a barrier-microbench + M1]`. Scaling: near-linear in workers until (i) barrier latency × 4 dominates (~16+ workers at small awake sets) and (ii) per-phase imbalance — cost is `max` over workers 4× per tick, so a phase whose awake chunks cluster on one worker stalls the rest (mitigation: job queue is dynamic, workers steal from the shared counter — imbalance only from a single mega-chunk-job, bounded at 4,096 visits ≈ 0.1–0.3 ms). Failure modes: requires cross-origin isolation; a crashed worker deadlocks the barrier (mitigation: main-thread watchdog, `Atomics.wait` with timeout `[S]`); render reads the live SAB → benign shear within a phase (render snapshots dirty rects between ticks, §5.11).

**(b) Transferable ArrayBuffer ping-pong, per chunk per tick.**
No SAB. Each chunk is its own 16 KB ArrayBuffer. Per tick, per awake chunk: main copies the halo bands (width MAX_MOVE = 8) of up to 8 neighbors into a staging buffer (halo area = (80²−64²) = 2,304 cells = 9,216 B ≈ 56% of chunk, §5.12.1), transfers chunk+halo to a worker (zero-copy ownership move), worker sims, transfers back + halo write-backs, main merges halo write-backs.

```
T_b = 2·N_c·m + N_c·(H_copy + H_merge) + S_max + Q_latency
  N_c = awake chunks = 230;   m = 5–20 µs/message
  2·N_c·m                     = 460 msgs             ≈ 2.3–9.2 ms   ← dominant
  H_copy+H_merge ≈ 230 × 18 KB ≈ 4.1 MB memcpy      ≈ 0.2–0.8 ms
  S_max                        as (a)                ≈ 1.5–4 ms
```
≈ **4–14 ms/tick**, and the message term scales with *chunk count*, not cell count: a full-motion flood (2,304 awake) costs 4,608 messages ≈ **23–92 ms of pure messaging** — architecture collapse. Batching (one message per worker carrying k chunks) rescues the message term (16 msgs/tick ≈ 0.1–0.3 ms) but the halo copies remain (they cannot be transferred — a halo is shared by two owners) and now chunks must be *assigned* per tick → the merge step serializes on main. Additional failure modes: **transfer latency** — a transferred buffer is unreachable until the receiving event-loop turn runs, so tick N's results land in tick N+1 unless main blocks (it can't, no Atomics) → either +1 tick pipeline latency or idle-wait via rAF slack; **double-buffer memory** — in-flight chunks exist twice (staging + returning), worst case +37.75 MB transient; ArrayBuffer churn triggers GC unless every buffer is pooled and round-tripped. Verdict: viable only batched, and strictly worse than (c) at equal complexity. Not selected.

**(c) Main-thread-owned grid + workers computing deltas — the shape of D5's degenerate case.**
Grid lives on main as one Uint32Array. Per tick: main posts each worker a *copied* snapshot of its awake region (structured clone), workers compute and return compact delta lists (`[i, newWord]` pairs or move ops), main applies all deltas serially, in a canonical order.

```
T_c = C_down + S_max + C_up + A
  C_down: 230 chunks×16 KB = 3.7 MB clone            ≈ 1.2–3.7 ms
  C_up:   deltas ≈ moving cells ≈ 100–300k × 8 B = 0.8–2.4 MB   ≈ 0.3–2.4 ms
  A:      serial apply on main, 100–300k ops @ 50–150 M ops/s   ≈ 0.7–6 ms   ← Amdahl term
```
≈ **4–16 ms/tick**, with the apply step un-parallelizable: main thread is the bottleneck and worker count stops mattering once `A + C ≈ S_max/W`. Failure modes: **apply serialization** (above); snapshot staleness — workers see tick-start state, so cross-region interactions lag 1 tick (acceptable: that is exactly a halo-exchange scheme with halo = whole region); clone bandwidth on low-end devices. Merits: zero shared memory, works on file:// and any embed, trivially deterministic (single applier). This is why **D5 is (c) upgraded**: make regions *persistent* per worker (kill C_down — state never re-sent), exchange only halo bands + migrants + dirty summaries via transferables (kill most of C_up), keep main as compositor only (kill A except machine/UI writes). D5 per-tick traffic at 8 workers: 7 seams × 2 directions × (8×2304 cells×4 B = 73.7 KB) ≈ 1.03 MB packed halo copies ≈ 0.1–0.4 ms + ~30 messages (14 neighbor + 8 dirty-summaries to main + 8 main→worker input intents) ≈ 0.2–0.4 ms + migrant lists (typically ≪ 64 KB) `[S: all ranges; M4c]` ≈ **0.3–0.8 ms orchestration** — competitive with (a)'s 0.25–0.65 ms, at the price of the seam-cadence artifact (§5.12.6) and static stripe balance.

**Selection** `[S design]`: (a)=D4 when `crossOriginIsolated`; D5 (persistent stripes, the (c)-derived design fixed in constitution D5) otherwise; (b) rejected. Single-thread path (no workers at all) remains first-class for WORLD_MED and for the harness (§6.10).

Stripe assignment under D5: contiguous blocks of chunk *columns*, sized by awake weight at world load, re-balanced only at explicit rebalance points (portal transition, save load) — never mid-play (re-striping moves cell ownership = full region copy ≈ 4.7 MB/worker, and continuous rebalancing reintroduces (b)'s traffic) `[S design]`. Vertical stripes, not horizontal: gravity traffic is vertical (D1), so stripe-internal, and seams see only lateral flow + DISPERSION-driven crossings.

### 5.12.6 The seam problem

Statement: a cell whose move crosses a chunk/stripe boundary must land exactly once — no duplication (both sides materialize it), no loss (both sides drop it), no double-update (it moves again after arriving), regardless of which thread executes which side and in what order.

**Shipped answer** `[V: demo bundle]`: seam-flagged columns (`isCellXAtThreadSeam`) + cross-thread reporting — a worker that computes an effect landing in another worker's column does not write it; it reports it over the MessageChannel mesh, and the owner applies it (the `deferredChunkReports` mechanism is the single-thread analogue of the same defer-and-apply discipline). Correct, but every one of ~19,200 seam cells' interactions pays a message-mediated round trip, and application order across reporting threads is machine-dependent (§5.12.4 critique).

**D4 answer — phase-disjoint adjacency.** No seam handling code exists at all; the schedule makes seams unexpressible:
- Chunks updating concurrently are in one phase; phase = (cx&1)+2*(cy&1) ⇒ two same-phase chunks are ≥2 chunks apart in x or y — never 8-adjacent.
- A chunk job may write into neighbors up to MAX_MOVE = 8 cells past its border (mover overreach, armNeighbor seeds). Two same-phase chunks writing toward each other into the between-chunk from opposite sides touch bands of depth MAX_MOVE from opposite borders; these are disjoint iff **2×MAX_MOVE ≤ CHUNK** (16 ≤ 64, margin 4×). This is the same invariant as Noita's "pixel can travel 32 px, chunks are 64" `[V: Noita GDC]` and the reason D3 pins MAX_MOVE ≤ CHUNK/2.
- The parity bit (D3) prevents double-update when a mover lands in a not-yet-swept neighbor: arrival writes `parity = tick&1`, the neighbor's sweep (later phase, same tick) skips it.
- No-dup/no-loss is then trivial: exactly one thread ever holds write access to any cell during a phase, and the move is a single-thread two-cell swap.

**D5 answer — alternating seam ownership + migrant lists.** Stripes are separated by a seam band of width 2×MAX_MOVE = 16 cells (8 each side of the boundary line). Ownership rule `[S design, fixed by constitution D5]`:

```
owner(x, tick):
  if x outside all seam bands  → static stripe owner
  else (x in seam band s)      → tick even: left stripe of s;  tick odd: right stripe of s
```

Per tick, per seam: the non-owner treats the whole band as frozen wall (reads allowed — it holds a halo copy from the exchange; writes forbidden). The owner sims the band as normal interior. A mover crossing from owned territory into the neighbor's static territory (possible: band width 16 ≥ MAX_MOVE, so only cells born within MAX_MOVE of the band's far edge can exit — all inside the owner's current jurisdiction or its halo view) is not written remotely; it is appended to a **migrant list** (cell word + destination coords), sent with the halo exchange, and the destination stripe **applies migrants at tick start, before its sweep**, in canonical order (sort by (y, x) then streamId — machine-independent).

No-dup/no-loss proof sketch: define `owner(x, tick)` as above — a total, single-valued function (every column has exactly one owner every tick; the alternation flips a band's owner but never splits or orphans it). Invariant: a cell's word is mutated only by `owner(x_cell, tick)`. (i) No dup: a crossing is one atomic intent produced by the source owner — source cell cleared by the producer (it owns the source), destination materialized exactly once by the destination owner applying the migrant list entry; no other thread can also materialize it because only one thread owns the destination that tick. (ii) No loss: every crossing intent is either applied locally (destination owned this tick) or appended to exactly one migrant list, and migrant lists are delivered/applied with the tick-start barrier (the halo exchange is the barrier); a lost message = a lost tick = detected by the exchange sequence number `[S design]`. (iii) No double-move: migrants applied at tick start carry `parity = tick&1` already set, so the destination sweep skips them until next tick — the same guard as D4.

Cost of the artifact: a seam-band cell is simulated only on its owner's ticks → **seam matter runs at 30 Hz effective** (TICK_HZ/2). Visible as slightly syrupy flow in a 16-cell-wide vertical band at stripe boundaries. Mitigations `[S]`: (1) give seam-band cells 2 movement attempts on their owned tick (vel-credit, uses the D2 `vel` counter) — restores average speed, keeps latency; (2) place stripe boundaries preferring columns of settled terrain at load time; (3) at 8 workers only 7×16 = 112 of 4,096 columns (2.7%) are affected. Detection: T-seam test in §6.10 drops a sand column across a seam and asserts fall-time ratio ≤ 1.1× interior `[S: falsifies mitigation 1 if exceeded]`.

### 5.12.7 Fallback path — no COOP/COEP (itch.io embeds, file://, plain static hosting)

Boot detection `[S design]`:

```js
const tier = (typeof SharedArrayBuffer !== "undefined" && crossOriginIsolated) ? "D4"
           : (typeof Worker !== "undefined") ? "D5"
           : "single";   // no workers at all: same engine, worker count 0
```

`crossOriginIsolated` is the load-bearing check — SharedArrayBuffer the *constructor* can exist while `postMessage(sab)` throws when the page lacks COOP/COEP headers; testing the constructor alone is the classic false positive `[I: web platform behavior]`. file:// and default static hosts (GitHub Pages historically, plain S3) serve no COOP/COEP → D5. itch.io exposes a per-project "SharedArrayBuffer support" toggle that adds the headers; absent that toggle, D4 is unavailable there.

The shipped demo **assumes SAB unconditionally — zero feature detection in the bundle** `[V: demo bundle]`. Implication: the Electron build guarantees the environment (Fluxloader even relaunches Electron with `--enable-features=SharedArrayBuffer` `[V: mod tooling]`), and any itch browser embed of the demo only functions with the isolation toggle enabled; on a non-isolated embed it dies at first SAB allocation `[I]`. The reported browser-version complaints centering on lighting shaders rather than boot crashes `[U: forum snippet]` are consistent with the toggle having been on. Our engine must not inherit this assumption; tier selection above is mandatory (§6.9 build order gates multithread work behind it).

Feature parity on D5 vs D4 `[S design]`:

| aspect | D4 | D5 | parity note |
|---|---|---|---|
| sim results | baseline | bitwise-identical except seam-band cadence | §5.12.10 invariance holds within each tier; across tiers, seam bands differ — replays record the tier byte (§5.13) |
| max world | WORLD_BIG | WORLD_BIG (same memory; +1.03 MB/tick traffic) | equal |
| latency | same-tick | same-tick (halo exchange inside tick window) | equal |
| render | main reads SAB dirty rects | workers ship dirty-rect pixel patches (transferables) with summaries | D5 upload path costs +0.2–0.6 ms `[S]` |
| machines/UI writes | main writes SAB directly (between phases) | main sends write-intents to owning worker (applied tick start, as migrants) | +1 tick input latency on D5, imperceptible at 60 Hz `[I]` |

### 5.12.8 Frame budget breakdown

All values `[S: design budgets; each row falsified by the named harness probe (§6.10), which timestamps that phase per tick over the standard scenes]`. Budget = 16.67 ms at TICK_HZ = 60 (D7). "Typical" = cave-drip scene; "worst" = flood scene at the stated activity cap.

**WORLD_MED 1024×576, single-thread, ≤25% cells moving (147k moves + ~236k visits/tick):**

| phase | typical ms | worst ms | falsifying probe |
|---|---|---|---|
| sweep: movement + parity + touch | 3.0 | 12.0 | M1 (moves/s vs §6 class 5–15 M/s) |
| reactions (neighbor-keyed, awake cells, initMask early-out, §5.5) | 0.4 | 1.5 | M2 |
| heat: per-cell relax + ambient substep (÷HEAT_SUBSTEP amortized, D8) | 0.3 | 0.8 | M3 |
| water coarse fields: humidity/condense/cloud (§5.4) | 0.2 | 0.5 | M3w |
| particles (≤2k live, D9) | 0.1 | 0.4 | M5 |
| machine tick (≤200 machines, §5.8) | 0.2 | 0.8 | M6 |
| ledger merge + sleep bookkeeping (D11, §5.12.3) | 0.05 | 0.15 | M7 |
| render: dirty-rect texSubImage2D upload (§5.11) | 0.4 | 1.5 | M8 |
| draw: fullscreen decode pass + overlays | 0.4 | 0.9 | M8 |
| **total** | **5.1** | **18.6** | frame time probe |

Worst-case overruns the 60 Hz budget → D7's catch-up cap (2 sim ticks/frame) then time dilation; a sustained flood at WORLD_MED single-thread runs 45–55 fps `[S: range 40–60; falsified by M1 flood run]`.

**WORLD_BIG 4096×2304, 8 workers (D4 path), ≤10% chunks awake (230 chunks, 943k visits, ~150–300k moves/tick):**

| phase | wall ms typical | wall ms worst | falsifying probe |
|---|---|---|---|
| worker sim S_max: sweep+reactions+heat, 118k visits/worker | 1.5 | 4.0 | M1p (per-worker overlay, as the shipped debug overlay does `[V: demo bundle]`) |
| 4× phase barrier + job fetches | 0.25 | 0.65 | M4a |
| (D5 alternative: halo pack/ship/apply + migrants) | (0.3) | (0.8) | M4c |
| particles (16k cap, serial tail on worker 0, §6.4 S3) | 0.2 | 0.5 | M5 |
| machine tick (worker 0 serial tail, §6.4 S5) | 0.3 | 1.0 | M6 |
| ledger + dirty-summary merge (main) | 0.1 | 0.3 | M7 |
| render upload: 230 dirty chunks × ≤16 KB = ≤3.7 MB (coalesced-upload case; §5.11.11 owns the full budget: 0.5/3.0 ms) | 0.8 | 2.0 | M8 |
| draw (§5.11.11 owns: 0.4/1.2 ms full range) | 0.4 | 0.9 | M8 |
| **total wall (main-thread critical path)** | **3.6** | **8.9** | frame probe |

Reactions and heat ride inside the worker sweep (same cache pass) on the D4 path; they are separate rows only single-threaded. Memory: grid 37.75 MB + sparse aux planes + 327 KB particle SoA + render staging ≈ **≤48 MB total** `[S: ceiling; falsified by heap probe M9]`; no second grid buffer exists (D3).

### 5.12.9 Where SIMD/WASM pays — and where it does not

**Pays (2–4× `[I: class estimate for contiguous streaming kernels; falsified by M10 A/B]`)** — bulk plane operations with contiguous access and no branches per element:
- RLE encode/decode of matId planes at save/load (§5.13, D15) — byte-run scanning is memchr-shaped.
- Ambient/humidity diffusion (D8, §5.4): 5-point stencil over Float32 coarse fields (WORLD_BIG coarse = 512×288) — textbook SIMD.
- Palette bake / dirty-rect pixel expansion when on the Canvas2D fallback (§5.11): word→RGBA is a gather+shuffle.
- Mass-ledger reductions and per-chunk histogram passes (D11).

**Does not pay** — the CA sweep itself:
- Branchy per-cell movement dominated by scattered loads: each mover's fate depends on 3–8 neighbor reads at data-dependent offsets, mispredicted branches, and read-modify-write swaps. SIMD lanes diverge immediately; gather instructions don't beat scalar L1 hits `[I]`.
- JS JIT on packed typed arrays is already within ~2× of native for this shape `[I: constitution §6 class estimate]`, so the WASM ceiling is ≤2× before costs.
- WASM boundary-crossing: if only the sweep moves to WASM, every tick pays call + the grid must live inside WASM linear memory — which then complicates SAB sharing across workers and the render path (views over one buffer vs `WebAssembly.Memory` shared flag matrix). Whole-engine WASM (the Sandspiel route: full sim in Rust/WASM, 300×300 @ 60 fps, render <1 ms via a typed-array view over WASM memory `[V: Sandspiel source]`) is coherent but violates the no-build-step target stack (constitution §0) — and Sandspiel's ≈5.4 M cell-updates/s `[I: arithmetic on [V] figures]` is inside, not above, our JS class band, so the expected win doesn't justify the toolchain. No published JS-typed-array falling-sand benchmark exists to cite against [I: none surfaced in the research sweep]; M1 is the arbiter.

Decision `[S]`: pure JS everywhere; revisit only the diffusion stencil and RLE as optional WASM islands if M10 shows either exceeding 1 ms sustained.

### 5.12.10 Corrections to the stated performance targets

The commissioning brief's stated target: "60 fps at 1024×576, all cells active, single-threaded; 4096×2304 multithreaded." Corrections, per constitution §6 (which this section owns):

1. **All-active single-thread at WORLD_MED is not achievable in JS.** 1024×576 = 589,824 cells; all moving at 60 Hz = 589,824 × 60 = **35.4 M full cell-updates/s** — 2.4–7× above the 5–15 M moving-cell-updates/s class ceiling for branchy typed-array JS `[I: constitution §6, bracketed by Sandspiel-WASM ≈5.4 M/s [V→I]]`. Restated target: **≤25% cells moving** = 147,456 moves/tick = **8.8 M moves/s** — inside the class band; 60 fps achievable (§5.12.8 table). Full-motion floods degrade to 25–50 fps under the D7 dilation policy — accepted, matches genre precedent (Noita is aggressively sleep-dependent too `[V: Noita GDC dirty rects]`).
2. **WORLD_BIG multithreaded is sound only as an awake-set target.** All 9.44 M cells active would need 566 M updates/s ≈ 40–110 JS cores `[I: arithmetic]` — no. With sleeping at ≤10% chunks awake: 943k visits/tick ÷ 8 workers = 118k visits/worker; at the 15–40 M visits/s class rate = 3–8 ms raw, and dirty-rect sub-chunk narrowing (§5.12.2) typically halves visited area → **1.5–4 ms/tick** — sound (constitution §6 arithmetic, restated here as the owning section).
3. **The real budget currency is awake cells, not world size.** World size costs memory (37.75 MB grid) and render upload only; tick cost tracks Σ awake dirty-rect areas. Design consequence: every feature spec in §§5.3–5.9 carries a "does it defeat sleeping?" review item (rain is the canonical offender — §5.4 caps concurrent rain columns for exactly this reason).

### 5.12.11 Determinism across worker counts

Statement (leans on D6, D4, D5): **for a fixed SEED, world, and input trace, the engine produces bitwise-identical grids for any worker count, including zero** `[S: design guarantee; falsified by §6.10 T-det, which runs 1k ticks at W ∈ {0,1,2,4,8} and diffs the grids]`. The three requirements:

1. **RNG**: every stochastic decision keys on (x, y, tick, streamId) via the D6 stateless mix — no shared PRNG stream exists whose consumption order threads could perturb. Sequential xorshift32 only inside single-owner fixed-order subsystems (D6).
2. **Schedule invariance, D4**: phase order is fixed (0,1,2,3); within a phase, chunks are data-disjoint (§5.12.6) so execution order across workers cannot matter; within a chunk, sweep order is fixed by D3. The work queue changes *who* runs a chunk, never *what* it reads/writes.
3. **Schedule invariance, D5**: seam geometry must not depend on worker count — so stripe boundaries are defined by **virtual stripes** of `VSTRIPE_COLS = 8` chunk columns (512 cells) `[S: range 4–16 chunk columns; must divide chunksX]`, fixed by world width alone; workers own contiguous *runs* of virtual stripes. The alternating-ownership schedule and the 30 Hz seam cadence apply at **every** virtual seam, even when both sides belong to one worker (the sole owner still honors the freeze/thaw calendar locally — cheap: it is a sweep-bounds mask). Migrants apply in canonical (y, x, streamId) order. Result: the cell-level schedule is a pure function of (x, y, tick), never of N or of hardwareConcurrency.

Contrast, shipped game: thread columns are assigned round-robin over `hardwareConcurrency − 2` workers `[V: demo bundle]`, so seam positions and cross-thread report interleavings — and therefore floating matter's exact evolution — **depend on the machine's core count** `[V layout → I consequence]`. Fine for a single-player game with no replay feature; disqualifying for our harness-verified engine (§6.10 golden-grid tests) and for T2's 10⁶-tick reproducibility requirement (constitution §8).

## 5.13 Persistence

Shipped-game ground truth [V: demo bundle]: IndexedDB + localStorage; manual export is a plain uncompressed newline-split text `.save` (community tools parse it with `read().split("\n")`); no compression library anywhere in the 2.5 MB bundle. Internal record layout inside those lines is not datamined — one line of unknowability, and everything below is our (D15) design.

### 5.13.1 Chunk record format (D15)

Unit of persistence = one chunk (CHUNK = 64×64 = 4096 cells, D1). The packed cell word (§2) is **split into planes** at serialization time — fields compress at wildly different rates, and half of them are not stored at all (5.13.2). Record = header + present planes, all little-endian, in a single ArrayBuffer.

**Header (8 B fixed + 2 B per present plane):**

| offset | field | type | meaning |
|---|---|---|---|
| 0 | `version` | u8 | FORMAT_VERSION, currently **1** [S] — migration key, 5.13.5 |
| 1 | `flags` | u8 | bit0 matId-raw-fallback; bit1 aux present; bit2 aux dense; bit3 life present; bit4 life dense; bit5 transient planes present (full tier: vel sparse + parity 512 B dense bitplane); bit6 temp present (full tier); bit7 quarantine-set present |
| 2–3 | `cx` | u16 | chunk x (redundant with row key / directory entry; kept for self-describing records) |
| 4–5 | `cy` | u16 | chunk y |
| 6–7 | `nPlanes` | u16 | count of following u16 plane-length words |
| 8… | lengths | u16[] | byte length of each present plane, in flag-bit order — enables skip/seek without decoding |

**Plane inventory and encodings:**

| plane | source bits (§2) | tier | encoding | dense-fallback size |
|---|---|---|---|---|
| matId | 0–7 | always | RLE (below), row-major | 4096 B raw, flag bit0 |
| aux | 12–15 | cheap+full | sparse `(idx u16, val u8)`, nonzero only | 2048 B nibble-packed, flag bit2 |
| life | 28–31 | cheap+full | sparse, nonzero only | 2048 B nibble-packed |
| vel | 24–26 | full only | sparse, nonzero only | 2048 B nibble-packed (3 bits fit a nibble) |
| parity | 27 | full only | dense 512 B bitplane, row-major 1 bit/cell (restored verbatim — I7 byte-exactness, §6.10) | 512 B fixed |
| temp | 16–23 | full only | 64 ambient Float32→u8 quantized + sparse per-cell deviations > 1 step | 4096 B raw |
| quarantine | — | as needed | sparse `(idx u16, origMatId u8)` — see 5.13.5 | n/a |

Sparse→dense cutoff: a sparse entry costs 3 B, dense nibble plane costs 2048 B ⇒ switch to dense above **SPARSE_CUTOFF = 680** entries [I: arithmetic, 2048/3]. Row-major sparse indices are stored delta-ascending so they too RLE-compress under the optional file-level gzip (5.13.4).

**RLE spec (matId plane).** Token = 2 bytes: `(runLen−1 u8, matId u8)`, runs 1–256, rows concatenated in row-major order (terrain strata are horizontal → row-major maximizes run length [I]). Decoder asserts Σ runs == 4096; short/long streams are corrupt records → chunk falls back to worldgen `gen()` (D14) with a logged error, never a crash [S]. **Worst-case expansion guard**: alternating-matId speckle encodes at 2 B/cell = 8192 B (2× raw); the encoder therefore compares against raw and stores the 4096 B raw plane with header flag bit0 when `rleLen ≥ 4096`. Hard cap per plane = 4096 B, per record ≈ 14.4 KB full tier (table below) — always < the 16 KB in-RAM chunk.

### 5.13.2 What is NOT stored (and why it costs nothing)

| field | fate on save | reconstruction on load |
|---|---|---|
| `variant` (4 b) | NEVER stored (D15, D12) | `posHash(x,y,SEED) & 15` — same function worldgen uses (§5.10); colors are position-stable across save/load by construction |
| `flowDir` (bit 11, LIQUID/GAS) | never stored — zeroed at save AND at load, every tier (§6.1, §6.10 I7) | resets to "left"; one-tick re-equilibration (§5.3.4) |
| `parity` (1 b) | cheap tier: never stored; full tier: 512 B bitplane (§5.13.1) | cheap tier: decoder stamps `parity = savedTick & 1` on every cell ("updated last tick"); sim resumes at `savedTick+1` so no cell is skipped or double-moved (D3) [S]. Full tier: the stored 512 B parity bitplane is restored verbatim (§5.13.1) — I7's byte-exact round trip depends on it (§6.10) |
| `vel` (cheap tier) | dropped | zeroed; in-flight matter re-accelerates from rest — see determinism scope, 5.13.6 |
| `temp` (cheap tier) | dropped (D15) | reconstructed from the coarse ambient field (§5.6): biome baseline + LAPSE altitude term; per-cell relaxes in within ~1/AMBIENT_RELAX ≈ 20 ticks [I: arithmetic §4] |
| chunk sleep/dirty metadata | never stored | cheap tier: loaded chunks enter asleep; any chunk with a nonzero sparse vel plane or bordering an awake chunk wakes for one settling tick (§5.1 round-trip rule). Full tier: the awake set is persisted (1 bit/chunk in the world header, ~288 B at WORLD_BIG) and restored — density-inversion wakefulness (§5.3.1) survives reload (cited by 5.13.6) |
| never-touched chunks | absent from save entirely | regenerated pure from `gen(x,y,SEED)` (D14). Save size scales with *player-touched* area, not world area — the key divergence from the shipped fixed-map save [I]. Dirty-ever bit per chunk decides inclusion |

World-level records (outside chunk rows): world header (W, H, SEED, `tick` u32-pair for >2³² safety [S], TICK_HZ, tunables overrides §6.7), particle list (D9 SoA verbatim: ≤ PARTICLE_CAP × 20 B = 320 KB cap, typically ~KB [I]), machine/drone entity table + buffers (§5.8 owns schema), D11 ledger counters + reservoir counters (OCEAN, humidity coarse field for T2), player/inventory/research (§5.9). Ledger is saved so mass closure (D11) survives reload — recomputing it from the grid is impossible once matter sits in buffers.

### 5.13.3 Expected bytes per chunk

| scenario | matId | aux | life | vel | temp | cheap-tier total | full-tier total |
|---|---|---|---|---|---|---|---|
| settled strata (1–3 runs/row) | ~190 B [I: 64 rows × 1.5 runs × 2 B] | ~30 B | 0 | 0 | ~70 B | **~0.25 KB** | ~0.3 KB |
| mixed churn (avg run ≈ 3) | ~2.7 KB [I: 4096/3 runs × 2 B] | ~0.7 KB | ~0.1 KB | ~0.5 KB | ~1 KB | **~3.5 KB** | ~5 KB |
| worst case (speckle, guard hit) | 4096 B raw | 2048 B dense | 2048 B dense | 2048 B dense | 4096 B raw | **8.2 KB** | **14.4 KB** |

Whole-world envelopes [I: arithmetic]: WORLD_MED = 144 chunks → settled ~40 KB, worst ~2.1 MB. WORLD_BIG = 2304 chunks → settled ~0.7 MB, cheap-tier worst ~19 MB (mitigated by the dirty-ever rule and §5.15 item 6). All within IndexedDB comfort; single-file export optionally pipes through `CompressionStream('gzip')` (native, no library — unlike the game's uncompressed text [V: demo bundle]) for another ~2–5× on RLE output [I: typical gzip-over-RLE ratio; measure in M1].

### 5.13.4 Save/load streaming

**IndexedDB layout [S]:** DB `sim`, stores: `meta` (one row per save slot: world header), `chunks` (key `[slot, cy, cx]`, value = chunk record ArrayBuffer), `entities`, `ledger`, optional `inputlog` (§6.10 replay). IDB's own schema version tracks store layout only; record content versioning is FORMAT_VERSION (5.13.5) — independent axes, one line.

**Incremental autosave:** every AUTOSAVE_PERIOD_S = 30 s [S: range 10–120; falsifier: >1 s jank spike at save → shrink batch, not period]:

```js
// at tick boundary, after the last phase barrier (D4) / after migrant merge (D5):
for (c of chunks) if (c.dirtySinceSave && c.asleep) stage.push(serializeChunk(c)); // sync memcpy ≤ 16 KB each
for (c of chunks) if (c.dirtySinceSave && !c.asleep && c.deferAge > AUTOSAVE_MAX_DEFER_S) stage.push(...); // forced flush
// async, off the sim path:
idbTxn('chunks', 'readwrite').putAll(stage, batch = CHUNKS_PER_TXN);  // 64/txn [S: 16–256]
```

Serialization reads a quiesced snapshot (tick boundary) into a staging buffer; the IDB write is fully async and never blocks the tick. Preferring *asleep* dirty chunks makes autosave chase settled matter and skip churn (defer, not skip forever — AUTOSAVE_MAX_DEFER_S = 120 s [S] bounds staleness; crash loses ≤ that much churn history for those chunks, an accepted cheap-tier loss). Entities+ledger+player save every period unconditionally (small).

**Single-file export (Blob):**

```
[file header]  magic SAVE_MAGIC = "DUS1" (0x44555331) [S] · u16 fileVersion · world header
[chunk directory]  u32 count · per entry: cx u16, cy u16, offset u32, byteLen u32
[chunk records...]  (5.13.1 format, concatenated)
[world records]  particles · entities (§5.8) · ledger (D11) · player/research (§5.9) · inputlog?
```

Directory-first enables streamed/partial import (load viewport-near chunks first, rest lazily) and integrity checking (Σ lengths vs blob size) before any decode [S]. Import = validate → migrate (5.13.5) → decode into grid + stamp parity/variant per 5.13.2.

### 5.13.5 Schema versioning and migration

- FORMAT_VERSION byte leads every chunk record and the world header. Registry = map of **pure functions** `migrate[v]: bytes(v) → bytes(v+1)`; loader applies them in sequence until current. Pure and deterministic: same input bytes → same output bytes, no grid/context access — migrations are unit-testable against fixture records and composable [S].

```js
const MIGRATIONS = { /* 1: v1to2, ... */ };
function migrateChunk(buf) { while (buf[0] < FORMAT_VERSION) buf = MIGRATIONS[buf[0]](buf); return buf; }
```

- **Unknown-matId quarantine rule [S]:** a decoded matId absent from the current material registry (mod removed, version skew) is NOT deleted (mass loss + terrain holes) and NOT remapped to AIR/STONE (silent corruption). The cell keeps its position, is entered in the chunk's quarantine plane `(idx, origMatId)`, simulates as IMMOVABLE, is excluded from reactions (§5.5) and intake predicates (§5.8), and renders as an error pattern (§5.11). Re-saving writes the original byte back — quarantine round-trips losslessly, so re-registering the material later restores the world exactly. Ledger treats quarantined cells as a per-origMatId frozen count (D11).
- Deleted-material migrations that *intend* replacement ship an explicit remap table inside the migration function — the quarantine path is only for ids no migration claims.

### 5.13.6 Determinism across save/load

Requirement tiers, checked by §6.10 (hash-equality harness):

| tier | guarantee |
|---|---|
| full tier (T2 / harness) | bit-exact: `worldHash(load(save(W)))` == `worldHash(W)` at t₀ AND after any N further ticks — save/load is invisible to the simulation. Requires: vel + temp + parity planes stored and restored verbatim (5.13.1/5.13.2), fluid flowDir (bit 11) zeroed at save AND load (§6.1/§6.10 I7), the awake set restored (5.13.2), tick saved and resumed exactly, keyed RNG (D6 — no RNG state to persist, the tick/coord key IS the state), ledger restored |
| cheap tier (T1/T3 default) | matId/aux/life planes byte-exact at t₀; temp within ±1 step (8 K) of pre-save after ~20 relaxation ticks [I]; in-flight matter (vel zeroed) re-falls from rest → trajectories legitimately diverge. Scoped guarantee: both worlds run to quiescence → settled-state hashes equal [S; falsifier: any settled-cell difference after quiesce is a bug, not a tier artifact] |

D6 is what makes this cheap: with stateless keyed RNG there is no PRNG cursor to serialize, and a reloaded world at tick k makes bitwise-identical stochastic choices to the never-saved world at tick k. The only sequential xorshift32 streams (per-chunk worldgen/spawner, D6) are re-derivable from (SEED, chunkIndex) and need no persistence.

## 5.14 Interaction and feel

Real-game tool surface (demo, 15 tools) [V: demo bundle]: Shovel, Grabber, Demolisher, GrapplingHook, Vacuum, Gun, Copier, RocketLauncher, Bouncer, Shotgun, Teleporter, Flamethrower, PipeRemover, Hauler, Cryoblaster; EA adds Drill (tier 5, needs Energy) [V: mod tooling/wiki]. Internal brush/rate numbers are not datamined — design below is [S] against that verified vocabulary.

### 5.14.1 Dig/mine model — a brush against a live substrate

Three verbs, all D10/D11-clean:

| verb | tools (game analog) | operation | mass path |
|---|---|---|---|
| **dig (carve)** | Shovel, Drill, Demolisher | terrain cell → its loose form, in place, becomes falling matter | stays in world; in-place rewrite (D11a) |
| **collect** | Vacuum, Grabber | delete cell → credit inventory counter (1 cell = 1 unit, D10) | mobile PORT_IN semantics (§5.8); ledgered |
| **place** | build/emit from inventory | debit counter → write cell | mobile PORT_OUT; ledgered |

The dig verb is the game's core loop made explicit: the demo's two-tier matter model — terrain *cell* types (SandSoil, GoldSoil, SporeSoil…) with corresponding loose *particle* types (Sand, Gold, Spore…) [V: demo bundle] — is exactly a dig-conversion table. Ours [S]: STONE→GRAVEL, ORE_VEIN→ORE_POWDER, everything already-loose→itself; BEDROCK unminable (hardness 255, §6.2). Mapping lives with the material table (§5.2).

**Brush semantics [S]:** circular brush, radius BRUSH_R = 4 cells default [S: range 1–16], scalable by tool tier. Per tick the tool delivers TOOL_POWER dig-ticks (TOOL_POWER_SHOVEL = 1, TOOL_POWER_DRILL = 8 [S: 2–16]) split evenly over the K minable cells currently under the brush; a cell breaks when its accumulated progress ≥ `hardness` (dig-ticks at power 1, §6.2). Consequences: hardness gates speed (STONE:DIRT = 5:1 feel target, §6.2.6); a wide brush digs *more* cells *slower each* at equal total throughput — throughput is a tool stat, not a brush stat [S; falsifier: playtest "mushy" feel → switch to flat per-cell power and let wide brushes multiply throughput]. Progress lives in a transient `Map<cellIdx, u16>` (brush covers ≤ ~800 cells; cleared when the cursor leaves a cell) — never in the cell word [S]. On break: rewrite matId, spawn 1–2 D9 ejecta particles with small keyed-RNG velocity (D6) for feel; substrate immediately re-simulates — dug cavities collapse mid-dig, which is the intended texture of the game [V: Steam page "curb the chaos"].

**Input pipeline / latency:** pointer events are stamped on the main thread with `targetTick = currentTick + 1` and applied at the fixed apply-inputs step of the tick pipeline (§6.4), before the sweep — worst-case action latency 2 sim ticks ≈ 33 ms [I: arithmetic, D7], and the input log `(tick, op, args)` is the replay substrate for §6.10. Inputs are world-space ops, never screen-space — replay is camera-independent.

### 5.14.2 Cursor preview — ghost honesty

Rule [S]: the ghost overlay is computed per *frame* against the CURRENT cell plane (under D5 the main-thread mirror is ≤ 1 tick stale — bounded, disclosed here once) and is therefore a *prediction, not a promise*: matter moves between preview and commit. Honesty contract:

1. Preview colors each footprint cell valid/invalid against current contents; it re-evaluates every frame, so a wave rolling into the footprint visibly flips cells to invalid before the click lands.
2. **Commit revalidates per cell at the apply tick.** For brush ops (place loose matter, dig): partial commits allowed — only still-valid cells are written, inventory debited only for cells actually written [S]. For machines: all-or-nothing — a partially materialized machine is a corrupt entity, so any invalid footprint cell at apply tick fails the whole placement with a bounce feedback [S].
3. The ghost never claims validity the commit path wouldn't grant: both run the same predicate function (single source of truth), the ghost on stale-by-≤1-tick data, the commit on authoritative data.

### 5.14.3 Placement against a moving substrate

Machine placement predicate [S]: footprint (axis-aligned rect, snapped to the 4-cell build grid — snapGridCellSize = 4 [V: demo bundle]) must contain only {AIR, loose powder, liquid}; IMMOVABLE terrain, other machines' footprints, entities, and authorization-zone cells (§5.10 [V: demo bundle zones]) are invalid. No static-foundation requirement — machines may float [S: the demo shows belt/launcher stacks with no visible support; falsifier: any EA source showing support checks].

**Displacement — push-out, not absorb [S]:** loose cells inside a committing footprint are ejected as D9 particles to the nearest free cell found by an outward BFS ring search, radius ≤ R_EJECT = 16 cells [S: range 4–32]; liquids likewise. If any displaced cell finds no free cell within R_EJECT (placing into a sealed full volume), the placement fails — the alternative is silent matter deletion, which violates D11. Absorb-on-place (delete into the machine's buffer) is reserved for machines whose *function* is intake and only for their intake-predicate materials, at their normal rate after placement — placement itself never eats matter. Machine removal ejects buffered contents as particles at the PORT_OUT face (or footprint center if none), ledgered (§5.8).

### 5.14.4 Drones

Ground truth: Hauler drones fly player-drawn pickup→dropoff routes and idle at pickup until full (EA behavior) [V: official wiki]; Digger drones excavate; wiki index also lists sweeper/recon roles [V: prior analysis]; demo research includes Drone Fleet +2 max [V: demo bundle]. Model (§5.8 owns rates DRONE_SPEED, DRONE_CAP and the port semantics): a drone is a §5.7 entity (~8×8 AABB) carrying a **mobile PORT_IN** (pickup rect: same delete-and-credit op as a machine intake, same ledger) and a **mobile PORT_OUT** (dropoff: emit cells at rate, subject to free-space backpressure — a buried dropoff stalls the drone rather than deleting or compressing matter [S]). Digger = mobile dig brush (5.14.1) whose broken cells route to the drone buffer instead of falling loose. Pathing [S]: straight-line flight between route waypoints with swept-AABB grid collision (§5.7) and a simple wall-slide; no pathfinding graph — routes are player-authored, failure mode is a visibly stuck drone, which is legible and game-appropriate.

### 5.14.5 Recovery from self-inflicted catastrophe

**What the game gives [V/I]:** no undo of physics [I: no undo surface anywhere in bundle, wiki, or tooling — the game has none]. Recovery is engineered in-fiction: Pumps + Pipes + Liquid Vents move floods (lava explicitly unpumpable) [V: official wiki]; unsettled water self-despawns after DESPAWN_WATER_S = 45 s (§4 [V: official wiki]) — a passive flood-relief valve; Cryoblaster freezes water and solidifies lava [V: demo bundle research text]; Flamethrower burns residue backlogs [V: official wiki]; guns/Demolisher/RocketLauncher blast-clear; lava is a catalytic heat source (never consumed by water contact [V: official wiki]) so lava floods must be frozen or diverted, not boiled away.

**Our recovery ladder (all mass-ledgered, D11):** pumps/drain-valve machine (PORT_IN liquid → reservoir or ledgered sink; the T2 closed-mass mode routes DESPAWN_WATER_S despawns into the same ledgered sink, §4) · freeze (cold-write tool: temp write + WATER→ICE, §5.6) · controlled burn (ignite fuels; ash/smoke ledgered) · blast-clear (explosion → D9 particles + ledgered destroys).

**[S] addition — bounded rewind buffer (T1 accessibility option only):** ring of world snapshots, one every REWIND_STRIDE_TICKS = 60 (1 s) [S: 30–120], REWIND_SLOTS = 10 [S: 5–30] → 10 s window. Snapshot is taken at a tick boundary (post-barrier, D4/D5 — a consistent cut is free there and only there); chunk-granular copy-on-write: only chunks dirty since the previous slot are memcpy'd (16 KB each), clean chunks share the prior slot's buffer. Memory math [I: arithmetic]: WORLD_MED full grid = 1024×576×4 B = 2.36 MB; worst case (everything churning) 10 × 2.36 ≈ 24 MB; typical (≤ 25% chunks dirty/s) ≈ 6 MB + particle/entity copies (≤ 0.3 MB/slot). Rewind restores grid + particles + entities + ledger wholesale; with keyed RNG (D6) resuming from the restored tick replays identically absent new input — rewind is exact, not approximate. **Why T1 only, and why the shipped game plausibly omits it:** T3's economy makes rewind an exploit surface (rewind the world, keep the banked gold — or rewind the bank too and undo trades); and in the shipped engine the sim state is plain JS object arrays scattered across `hardwareConcurrency−2` workers with no Atomics [V: demo bundle] — a consistent snapshot would require a cross-worker barrier plus structured-clone of object graphs (1.6 M cells) every stride, tens of MB and GC churn per second [I]; and the game's design treats irreversibility as content ("curb the chaos" [V: Steam page]). Our packed-Uint32 single-plane design (D2) is what makes snapshots a memcpy.

## 5.15 Failure modes

Invariant names below are the proposed handles §6.10 implements: **INV-MASS** (per-material ledger closure, D11), **INV-HASH** (worldHash equality across worker counts / save-load / replay), **INV-SEAL** (no matter escapes a closed 1-cell-thick container over N ticks), **INV-SLEEP** (scripted scene reaches all-chunks-asleep within budget), **INV-BOUND** (every field within declared range), **INV-PERF** (tick-time percentile under scripted stress scenes), **INV-SAVE** (round-trip hash + bytes/chunk percentile) [S naming].

| # | failure | symptom | root cause | mitigation (design rule) | caught by |
|---|---|---|---|---|---|
| 1 | infinite matter loops | resource counts creep up; free gold at seams | seam double-move / reaction double-fire | parity guard (D3) + single-writer seam schedule (D5) + reaction initiator rule (§5.5) + ledger audit (D11) | INV-MASS, INV-HASH |
| 2 | pressure explosion | sealed tanks detonate / values → ∞ | unbounded accumulation in sealed volume (only if a derivative adds a pressure field) | clamp + leak term; core has no pressure field | INV-BOUND |
| 3 | mass drift | slow inventory/water decline over 10⁶ ticks | unpaired create/destroy in edge paths | D11 trichotomy enforced at API level; OOB → ledgered OCEAN; backpressure not discard | INV-MASS |
| 4 | tunneling | sand appears below a 1-cell belt/wall | multi-cell move applied as teleport | MAX_MOVE raycast rule — every trajectory traverses intermediate cells | INV-SEAL |
| 5 | worker desync | output varies with worker count; seam flicker; vanished cells | race / missed barrier / dropped migrant list | D4 phase discipline + Atomics barrier; D5 seq-numbered tick-stamped migrant batches; D6 keyed RNG | INV-HASH |
| 6 | save bloat | 10–50× save growth, autosave jank | churned chunks defeat RLE | settle-preferring autosave + opt-in settle-then-canonicalize pass [S] | INV-SAVE |
| 7 | framerate collapse | fps dips in floods / big factories | awake-cell count × cost > budget | dispersion cap, active-cell ceiling, degradation ladder, D7 dilation | INV-PERF |
| 8 | liquid stutter | shimmering cell pairs; ponds never sleep | symmetric swap eligibility under alternating sweep | flowDir field (§5.3.4/§6.1) + lateral-move cooldown via parity [S] | INV-SLEEP |

**1 — Infinite matter loops.** Two mechanisms. (a) Seam duplication: a cell adjacent to a domain boundary is moved by both owners in one tick — source cell cleared twice into two destinations, or cleared by neither and copied by both. D4 makes it structurally impossible (phase-disjoint chunks are never 8-adjacent, and MAX_MOVE ≤ CHUNK/2 keeps writes inside the halo, §5.3); D5 makes it impossible by schedule (seam band has exactly one owner per tick, alternating). The residual risk is the parity bit: a cell written without the parity stamp gets re-visited by the same sweep after moving down-left into unswept territory — every write must go through the stamping `put()` (§5.8 discipline). (b) Reaction double-fire: a cross-boundary contact pair (SAND|WATER across a chunk edge) evaluated by both sides yields two products per input — note the game's own `Sand + Water → 2 WetSand` is *designed* duplication [V: official wiki], which is exactly why the harness must distinguish declared creates (ledgered, D11) from accidental ones: the initiator rule (§5.5) gives every pair exactly one evaluating cell, and INV-MASS reconciles grid deltas against declared ledger entries each tick — any unledgered creation is a hard failure, not drift.

**2 — Pressure explosions.** The core models no pressure field (constitution has none; comparandum: The Powder Toy carries air pressure on a 4×-coarse grid [V: TPT source]). One line: if a derivative adds coarse pressure (T2 option), a sealed volume with any source term (boiling, pumps) integrates without bound until float overflow or an absurd release impulse. Rule [S]: every accumulating field ships a declared clamp (P_MAX) and a leak term toward ambient, registered with INV-BOUND at field creation — unclamped fields are rejected by the harness scaffold, not discovered in play.

**3 — Mass non-conservation drift.** Symptom: nothing visible per tick; over 10⁶ ticks (T2's stated horizon) the water total sags or swells a few percent and lakes vanish. Causes are always edge paths: a failed swap that half-applied, a particle integrated out of bounds and dropped, a machine buffer overflow that discarded, an absorb that wrote one cell of a two-cell transaction before a worker boundary. Mitigation is structural (D11): the only mutation primitives the codebase exposes are in-place rewrite / two-cell swap / ledgered create-destroy; particles leaving the world ledger into OCEAN (§5.4); buffers are bounded with backpressure (stall upstream) never discard (§5.8). INV-MASS runs the closure sum (D11's full water closure list) every harness tick; because it is a per-tick equality, the *first* leaking tick is identified, not the millionth.

**4 — Sand-through-belt tunneling.** A cell with vel = 7 attempts 8 fall steps; a particle can carry larger per-tick displacement. If either is applied as a teleport to the endpoint, a 1-cell belt surface (BELT_SURFACE, §3) or wall is skipped and matter rains through machines. Rule: **no teleports, ever** — grid fall chains are sequential per-cell swaps that stop at the first blocker (§5.3 already specifies chained swaps; the lateral raycast traverses AIR only); D9 particles integrate in ≤ 1-cell sub-steps against the collide plane (§5.7 sub-step rule). MAX_MOVE = 8 bounds the traversal cost. INV-SEAL is the regression trap: a scripted sealed 1-cell-thick box of maximum-velocity churn must hold its exact cell census for 10⁵ ticks.

**5 — Worker desync.** The shipped game runs zero-Atomics SharedArrayBuffers and a MessageChannel mesh [V: demo bundle] — it *lives* with this class; we engineer it out. Symptoms: worldHash differs between 1-, 4-, 8-worker runs of the same seed+input log; seam-adjacent cells flicker; rare cell loss at stripe borders when a migrant batch is dropped or applied out of order. Causes: torn/racing SAB access (no barrier), a worker missing a phase barrier and sweeping stale halos, postMessage reordering. Mitigations: D4 — Atomics.wait/notify barrier between the 4 phases, writes phase-disjoint by construction; D5 — migrant-cell batches are tick-stamped and sequence-numbered per (sender, receiver) pair, receiver asserts contiguity and stalls the tick on a gap (a stall is visible and debuggable; silent loss is not) [S]; D6 — keyed RNG removes the last scheduling-order dependence. INV-HASH is the whole test: identical worldHash across worker counts every K ticks, which D4/D5 make achievable, not aspirational (D6 note).

**6 — Save bloat from fully-simulated dirt.** A chunk the player churned (dug, flooded, mixed) becomes salt-and-pepper at the matId level; RLE degenerates to the 4096 B raw guard (5.13.1), and every autosave rewrites it. 2304 raw chunks ≈ 9.2 MB per pass [I: arithmetic] plus IDB write amplification. Mitigations, in order: (a) autosave already prefers asleep chunks and defers churn (5.13.4) — most churn re-dirties anyway, so early writes were wasted; (b) **settle-then-canonicalize pass before manual save/export [S]**: run the sim up to SETTLE_BUDGET_TICKS = 600 [S: 120–1800] with input suspended so loose matter finishes falling and liquids level — this is real simulation, not state editing, so it changes nothing the next 10 seconds of play wouldn't; abort early when awake-chunk count stops declining. Never canonicalize by *rewriting* cells (sorting a liquid body to level-fill) — that forges states the sim didn't produce and breaks INV-HASH replay. INV-SAVE tracks bytes/chunk percentiles across the scripted campaign and fails on regression; the round-trip hash guards the canonicalize pass's honesty.

**7 — Framerate collapse from large active-liquid volumes.** Symptom matches the real game's reported 15–20 fps dips underground and near big factories [U: forum snippet]. Cause is arithmetic, not mystery: §5.12's budget — full-motion floods at WORLD_MED exceed single-thread throughput (§6 constitution correction). Mitigation ladder, engaged in order by a tick-time controller and disengaged in reverse [S]: (0) LIQUID_BUDGET = 32768 active liquid cells/tick [S: range 8k–128k; falsifier: visible wave-front stalls in a normal flood → raise] — beyond it, excess liquid cells skip their lateral-dispersion step this tick (they still fall; dispersion is the expensive hunt, §5.3); (1) halve DISPERSION_* globally; (2) liquids update on alternate ticks (parity-interleaved half-rate, same trick D5 seams already tolerate); (3) force-sleep awake chunks farthest from the viewport; (4) D7 catch-up cap → sim-time dilation, the designed floor: the game slows, it never spirals. Each rung degrades *fidelity uniformly and deterministically* (rung state is part of replay input) rather than dropping matter. INV-PERF runs the scripted dam-break and factory scenes and asserts p95 tick time per rung; INV-HASH re-checked with the ladder pinned, since rung transitions are replay-relevant.

**8 — Liquid stutter oscillation.** Symptom: a pair (or checkerboard field) of WATER cells swaps left-right every tick forever; visually shimmering pixels, and the chunk's activity never decays — defeating sleep (item 7's budget fills with fake work) and autosave (item 6: the chunk stays hot and speckled). Cause: both cells satisfy lateral-move eligibility symmetrically, and the alternating sweep direction (D3) reverses the preferred side each tick, so each tick undoes the last. Mitigation: the flowDir field (bit 11, §5.3.4/§6.1) makes a cell keep its previous lateral direction while one exists; add a **lateral swap cooldown via parity [S]**: a cell whose *only* available move is the exact inverse of the swap it performed last tick abstains this tick (detected cheaply: moved-laterally-last-tick flag ∧ target == previous source ∧ no vertical option). An abstaining pond decays to quiescence in ≤ SLEEP_TICKS and the chunk sleeps. Cost: one extra flag test on the liquid path. INV-SLEEP is the detector: a scripted still pond (flat floor, no inflow) must reach all-chunks-asleep within 10 × SLEEP_TICKS [S]; oscillation manifests as that test hanging at a stable nonzero awake count.

## 6.1 Cell encoding table

Normative bit-range table for the one packed cell word (D2, constitution §2 verbatim). All widths/allocations `[S]` — the shipped game's actual packing is unknowable without decompilation (stated once in §5.1.4); anchors cited per field in §5.1.4.

| bits | field | width | mask (pre-shift) | shift | meaning | values | persisted (D15) | written by |
|---|---|---|---|---|---|---|---|---|
| 0–7 | `matId` | 8 | `0xFF` | 0 | material ID (§6.2) | 0–255; 240–255 MACHINE band (D10) | yes — RLE plane | movement/reactions/machines (§5.3, §5.5, §5.8) |
| 8–10 | `variant` | 3–4 | `0x7` (fluids) / `0xF` (others) | 8 | color-jitter seed, set at creation; LIQUID/GAS classes carry 3 bits (bit 11 is their flowDir) | 0–7 fluids / 0–15 others | **never** — regenerated from position hash | creation sites only; render-only consumer (§5.11) |
| 11 | `flowDir` (LIQUID/GAS) / top `variant` bit (others) | 1 | `0x1` | 11 | fluid lateral flow direction: 0 = left, 1 = right (§5.3.4); fourth variant bit for non-fluid classes | 0/1 | **never** — zeroed at save AND load for fluid cells (§6.10 I7) | movement §5.3 (fluids); creation sites (others) |
| 12–15 | `aux` | 4 | `0xF` | 12 | per-material payload: moisture 0–15 / latent-heat progress / growth stage / dissolved cargo | 0–15 | sparse | water cycle (§5.4), heat (§5.6), growth (§5.5) |
| 16–23 | `temp` | 8 | `0xFF` | 16 | temperature, `T_K = temp×8` | 0–2040 K, step 8 K | dropped at cheap tier (rebuilt from ambient) | heat (§5.6), sources (§5.5, §5.8) |
| 24–26 | `vel` | 3 | `0x7` | 24 | falling-momentum counter: extra fall attempts this tick | 0–7 (fall speed 1+vel ≤ MAX_MOVE) | no — transient | movement (§5.3) |
| 27 | `parity` | 1 | `0x1` | 27 | updated-this-tick when `== tick & 1` (D3) | 0/1 | no — transient | every updating kernel |
| 28–31 | `life` | 4 | `0xF` | 28 | lifetime/decay counter (fire, smoke, ephemerals) | 0–15, stochastic decrement | sparse | decay kernel (§5.5) |

Named shift/mask constants `[S: derived, fixed by table above]`: SH_VARIANT=8, SH_AUX=12, SH_TEMP=16, SH_VEL=24, SH_PARITY=27, SH_LIFE=28, SH_FLOW=11; M_MATID=0xFF, M_VARIANT=0xF, M_AUX=0xF, M_TEMP=0xFF, M_VEL=0x7, M_LIFE=0xF, M_FLOW=0x1; full-field in-place masks are `~(M_x << SH_x)`.

```js
// Accessors — inline-expanded in hot kernels; shown as functions for spec clarity.
const matOf   = w => w & 0xFF;
const varOf   = w => (w >>> 8)  & 0xF;       // renderer masks to 3 bits for LIQUID/GAS matIds (§5.11.1)
const flowOf  = w => (w >>> 11) & 1;          // LIQUID/GAS classes only (§5.3.4)
const withFlow = (w, f) => (w & ~(1 << 11)) | (f << 11);
const auxOf   = w => (w >>> 12) & 0xF;
const tempOf  = w => (w >>> 16) & 0xFF;       // Kelvin = tempOf(w) * 8
const velOf   = w => (w >>> 24) & 0x7;
const parOf   = w => (w >>> 27) & 0x1;
const lifeOf  = w => (w >>> 28) & 0xF;

const withAux  = (w, a) => (w & ~(0xF  << 12)) | (a << 12);
const withTemp = (w, t) => (w & ~(0xFF << 16)) | (t << 16);
const withVel  = (w, v) => (w & ~(0x7 << 24)) | (v << 24);
const stamp    = (w, tick) => (w & ~(1 << 27)) | ((tick & 1) << 27);  // mark updated (D3)
const updated  = (w, tick) => ((w >>> 27) & 1) === (tick & 1);

const isMachine = w => (w & 0xF0) === 0xF0;   // matId ≥ 240 ⇔ high nibble of matId set (D10)

// Construction: variant from keyed RNG at creation (§5.1.7); parity pre-stamped so a
// freshly created cell is not re-updated in the same tick.
const makeCell = (mat, variant, temp8, tick) =>
  (mat | (variant << 8) | (temp8 << 16) | ((tick & 1) << 27)) >>> 0;

const CELL_AIR = 0x00000000;                   // zero-word invariant, §5.1.4
```

Encoding invariants (asserted by §6.10):
1. `CELL_AIR === 0` — zero-filled memory is legal empty world (§5.1.4).
2. `velOf(w) + 1 ≤ MAX_MOVE` by construction (3-bit field, MAX_MOVE=8) — the halo contract (D3/D4) is unviolable at the encoding level.
3. `variant` never influences simulation — bits 8–10 (8–11 for non-fluid classes); any kernel reading them outside the renderer fails review. Bit 11 on LIQUID/GAS cells is the sim-visible flowDir field, NOT variant. The determinism diff (§6.10) runs once with variants zeroed (bit 11 preserved on fluid cells) to prove it.
4. Persistence round-trip: `matId` exact; `aux`/`life` exact where stored sparse; `temp` within relaxation tolerance of ambient after cheap-tier reload. Cheap tier: `vel` zeroed and `parity` restamped to savedTick&1 on load (world wakes settled); full tier: vel and parity planes persisted and restored verbatim (§5.13.1/§5.13.2) so the §6.10 I7 round trip is byte-exact. Fluid `flowDir` (bit 11) zeroed at save AND load at every tier (D15).
5. Endianness: the Uint32Array is platform-endian; the R32UI upload (D12) reads the same buffer so decode is consistent; the Canvas2D fallback writes palette RGBA per cell and never reinterprets word bytes (§5.11) — no serialized format ever writes raw platform-endian words (D15 stores plane-split RLE, endian-free).

## 6.2 Material property table

Tag discipline: material names marked ● are confirmed game vocabulary [V: constitution §3 — Steam page + official wiki]; class assignments are [I]; every numeric value is [S] unless the cell carries an explicit [V]/[I]. Column-header tags apply column-wide. Densities are fixed by constitution §3 and repeated untouched; phase points are snapped to the 8 K temp lattice — the quantized values below are the normative thresholds. Temperature columns give Kelvin with the stored u8 (= round(K/8), D8) in parentheses; actual threshold is the quantized value.

### 6.2.1 Mechanical / movement (read by §5.3, §5.14)

| id | material | class | flags | ρ kg/m³ [S §3] | visc /255 [S] | disp cells/t [S] | repose cells [S] | hardness dig-ticks [S] |
|---|---|---|---|---|---|---|---|---|
| 0 | ●AIR | EMPTY | — | 1 | — | — | — | 0 |
| 1 | BEDROCK | IMMOVABLE | — | 3000 | — | — | — | 255 (unminable) [I: demo map uses Bedrock border cell [V: demo bundle]] |
| 2 | ●STONE | IMMOVABLE | — | 2600 | — | — | — | 30 |
| 3 | ●DIRT | IMMOVABLE→POWDER (§5.2.2) | POROUS | 1500 | — | — | 3 | 6 |
| 4 | ●SAND | POWDER | POROUS | 1600 | — | — | 2 (REPOSE_SAND §4) | 3 |
| 5 | ●WET_SAND | POWDER | — | 1900 | — | — | 8 (REPOSE_WET_SAND §4) | 5 |
| 6 | GRAVEL | POWDER | POROUS | 1800 | — | — | 1 (REPOSE_GRAVEL §4) | 8 |
| 7 | ●ORE_VEIN | IMMOVABLE | — | 2900 | — | — | — | 40 |
| 8 | ●ORE_POWDER | POWDER | — | 3000 | — | — | 2 | 2 |
| 9 | ●GOLD_DUST | POWDER | — | 19300 | — | — | 2 | 2 |
| 10 | ●SLAG | POWDER | FLAM | 2500 | — | — | 2 | 2 |
| 11 | COAL | POWDER | FLAM | 1300 | — | — | 2 | 4 |
| 12 | ASH | POWDER | POROUS | 700 | — | — | 1 | 2 |
| 13 | ●SNOW | POWDER | WISP | 300 | — | — | 4 | 2 |
| 14 | ●SPORE | POWDER | WISP+FLAM+POROUS | 200 | — | — | 2 | 2 |
| 15 | ●WATER | LIQUID | — | 1000 | 0 | 5 (DISPERSION_WATER §4) | — | 0 (pumped) |
| 16 | OIL | LIQUID | FLAM | 900 | 100 | 3 (DISPERSION_OIL §4) | — | 0 |
| 17 | ACID | LIQUID | EMIS | 1100 | 30 | 4 | — | 0 |
| 18 | ●LAVA | LIQUID | EMIS | 2700 | 230 | 1 (DISPERSION_LAVA §4) | — | 0 (unpumpable [V: official wiki — pumps cannot move Lava]) |
| 19 | ●STEAM | GAS | — | 0.6 | 0 | 4 | — | 0 |
| 20 | SMOKE | GAS | EPHEM | 0.5 | 0 | 3 | — | 0 |
| 21 | CLOUD | GAS | — | 0.7 | 0 | 2 | — | 0 |
| 22 | FIRE | GAS | EPHEM+EMIS | 0.3 | 0 | 2 | — | 0 |
| 23 | ●ICE | RIGID | — | 917 | — | — | — | 10 |
| 24 | GLASS | RIGID | — | 2500 | — | — | — | 12 |
| 25 | WOOD | RIGID | FLAM+POROUS | 600 | — | — | — | 15 |
| 26 | FUNGUS | ALIVE | FLAM+POROUS | 400 | — | — | — | 3 |
| 27 | ●SEED | POWDER→ALIVE (germinated) | FLAM+POROUS | 500 | — | — | 2 | 2 |
| 28 | ●SCORIA | IMMOVABLE | — | 2400 | — | — | — | 25 |
| 29 | ●FLUXITE | IMMOVABLE | EMIS | 3500 | — | — | — | 60 |
| 240–255 | MACHINE band | MACHINE | — | ∞ (never swapped, D10) | — | — | — | 255 (deconstructed, not mined) |

Density is read via P_swap with RHO_SCALE = 2000 (§3 displacement rule, evaluated in §5.3); GOLD_DUST at 19300 saturates P_swap = 1 against everything lighter — it always sinks, which is the shaker separation mechanic (§5.8) [I: heavy gold sinking is verified game behavior [V: official wiki], the value is our calibration].

### 6.2.2 Thermal / phase / combustion (read by §5.6, §5.5)

Only materials with nonzero thermal data listed; all others: conductivity as shown, no transitions, non-flammable. `heatCap` column omitted — dead (§5.2.4).

| id | material | κ /255 [S] | ignitionT K (u8) | burnRate /255 [S] | hot: T K (u8) → mat | cold: T K (u8) → mat |
|---|---|---|---|---|---|---|
| 0 | AIR | — (no per-cell temp: the zero-word invariant reads ambient directly, §5.1.4) | — | — | — | — |
| 1 | BEDROCK | 20 | — | — | — | — |
| 2 | STONE | 30 | — | — | 1448 (181) → LAVA [S] | — |
| 3 | DIRT | 20 | — | — | — | — |
| 4 | SAND | 25 | — | — | 1872 (234) → GLASS [§3] | — |
| 5 | WET_SAND | 60 | — | — | 376 (47) → SAND (moisture→STEAM ledgered, §5.4/D11) [§3-adjacent] | — |
| 6 | GRAVEL | 25 | — | — | 1448 (181) → LAVA [S] | — |
| 7 | ORE_VEIN | 80 | — | — | — (mined only) | — |
| 8 | ORE_POWDER | 70 | — | — | 1472 (184) → SLAG (gold yield rule §5.5) [§3 smelt point] | — |
| 9 | GOLD_DUST | 220 | — | — | — (no liquid-gold mat; out of scope, §6.11) | — |
| 10 | SLAG | 60 | 1072 (134) [§3] | 6 | — (burn product ASH via §5.5) | — |
| 11 | COAL | 15 | 672 (84) [§3] | 3 (long burn) | — | — |
| 12 | ASH | 10 | — | — | — | — |
| 13 | SNOW | 5 | — | — | 272 (34) → WATER [§3] | — |
| 14 | SPORE | 15 | — | — | 336 (42) → ASH ("dies" [§3]) | — |
| 15 | WATER | 50 | — | — | 376 (47) → STEAM [§3, [V]-adjacent boil loop] | 272 (34) → ICE [§3] |
| 16 | OIL | 30 | 520 (65) [§3] | 40 (fast) | — | — |
| 17 | ACID | 45 | — | — | — | — |
| 18 | LAVA | 90 | — | — | — | 976 (122) → SCORIA [S: range 800–1100 K; falsified if lava crusts too fast/slow vs Cryoblaster solidify behavior [V: demo bundle]] |
| 19 | STEAM | 30 | — | — | — | 368 (46) → WATER (trapped-steam 30 s path = §5.3.5 life decay; exits §5.4.3) |
| 20 | SMOKE | 15 | — | — | — (life decay → AIR) | — |
| 21 | CLOUD | 20 | — | — | — | 264 (33) → SNOW [S] (rain path is RAIN_DENSITY, §5.4) |
| 22 | FIRE | 120 | — | — | — (life decay → SMOKE) | — |
| 23 | ICE | 55 | — | — | 280 (35) → WATER | — |
| 24 | GLASS | 20 | — | — | 1872 (234) → LAVA [S: proxy — no molten-glass mat; flagged approximation] | — |
| 25 | WOOD | 12 | 576 (72) [§3] | 8 | — | — |
| 26 | FUNGUS | 15 | 536 (67) | 20 | 336 (42) → ASH [S] | — |
| 27 | SEED | 15 | 576 (72) | 15 | — | — |
| 28 | SCORIA | 40 | — | — | 1072 (134) → LAVA [direction V: official wiki cinder reheats to lava; value S] | — |
| 29 | FLUXITE | 100 | — | — | — | — |
| 240–255 | MACHINE | 128 | — | — | — | — |

Freeze/melt pairs are offset by one 8 K step (WATER cold ≤272, ICE hot ≥280) — deliberate hysteresis; with the `aux` latent counter (D8) this kills boundary flicker [I: engineering necessity]. Ignition is stochastic entry into burning state (details §5.6): requires T ≥ ignitionT, then consumes at `burnRate`, emitting FIRE and byproduct per §5.5. SNOW + FIRE → STEAM directly ("burning snow" [V: official wiki]) is a reaction-table entry, not a flammability of snow.

### 6.2.3 Water / chemical (read by §5.4, §5.5)

Only nonzero rows.

| id | material | satCap 1/16-cell [S] | corrodeRes /255 [S] | notes |
|---|---|---|---|---|
| 3 | DIRT | 16 | 60 | |
| 4 | SAND | 16 (= SAT_CAP §4) | 90 | sand+water→2 wet sand on contact — cell-count-conserving, water-mass-DUPLICATING parity rule [V: official wiki]; +16 u ledgered SRC_PARITY_DUP per §5.4.6; handled in §5.5 |
| 5 | WET_SAND | 16 (born full) | 90 | dries via hot-transition, moisture ledgered (§5.4) |
| 6 | GRAVEL | 4 | 120 | |
| 12 | ASH | 8 | 20 | |
| 14 | SPORE | 8 | 15 | moist spore germinates → FUNGUS (§5.5) [I: game grows things from watered seeds/spores [V: Steam page]] |
| 25 | WOOD | 8 | 40 | wet wood: ignitionT +64 u8 while aux>8 (§5.6) [S] |
| 26 | FUNGUS | 12 | 25 | |
| 27 | SEED | 16 | 30 | wet seed ρ treated as 1000 while aux = 15 (capEff, §5.4.1) — stays suspended in water [V: wiki.gg — Wet Seed density equals Water]; override lives in §5.3. Not a separate material in the base engine; T3 aliases this saturated state to WET_SEED=31 for recipe clarity (§5.9.2) |
| — | all others | 0 | see below | |

corrodeRes for non-porous: BEDROCK 255, STONE 140, ORE_VEIN 160, ORE_POWDER 100, GOLD_DUST 250, SLAG 130, COAL 70, SNOW 10, ICE 40, GLASS 255 [I: acid-proof glass = chemistry-intuitive container play], SCORIA 150, FLUXITE 220, WATER 200 (dilution rule §5.5), OIL 180, ACID/LAVA/gases 255 (self/immune), MACHINE 255 (acid never eats machines — gameplay choice [S]). ACID's attack probability per contact = (255 − corrodeRes)/255 × P_CORRODE base, owned by §5.5.

### 6.2.4 Rendering (read by §5.11, D12)

`color` base + `jitterAmp`: shader lightness offset = jitterAmp × (variant − 7.5)/7.5 per channel, variant from §5.1 bits 8–11. All values [S: pure aesthetics; falsified only by taste].

| id | material | hex | jitter | emissive /255 |
|---|---|---|---|---|
| 0 | AIR | #000000 (alpha 0) | 0 | 0 |
| 1 | BEDROCK | #1A1A1E | 6 | 0 |
| 2 | STONE | #8A8A92 | 14 | 0 |
| 3 | DIRT | #6B4A2B | 16 | 0 |
| 4 | SAND | #E3C77A | 20 | 0 |
| 5 | WET_SAND | #B49A55 | 12 | 0 |
| 6 | GRAVEL | #7C7468 | 24 | 0 |
| 7 | ORE_VEIN | #5A6B7A | 18 | 0 |
| 8 | ORE_POWDER | #8FA3B5 | 16 | 0 |
| 9 | GOLD_DUST | #FFD24A | 22 | 0 |
| 10 | SLAG | #4A4A55 | 14 | 0 |
| 11 | COAL | #26262B | 10 | 0 |
| 12 | ASH | #B9B4AC | 12 | 0 |
| 13 | SNOW | #F4F8FF | 8 | 0 |
| 14 | SPORE | #9ACD5A | 18 | 0 |
| 15 | WATER | #3D6EDB | 10 | 0 |
| 16 | OIL | #3B2F4F | 8 | 0 |
| 17 | ACID | #8FE839 | 14 | 40 |
| 18 | LAVA | #FF6A00 | 26 | 200 |
| 19 | STEAM | #C9D8E8 | 8 | 0 |
| 20 | SMOKE | #55525E | 12 | 0 |
| 21 | CLOUD | #E8EDF4 | 8 | 0 |
| 22 | FIRE | #FFB020 | 32 | 255 |
| 23 | ICE | #A8D8F0 | 8 | 0 |
| 24 | GLASS | #BFE8E4 | 6 | 0 |
| 25 | WOOD | #8A5A2B | 16 | 0 |
| 26 | FUNGUS | #7A4FA0 | 18 | 0 |
| 27 | SEED | #C8A83C | 14 | 0 |
| 28 | SCORIA | #5A3A34 | 16 | 0 |
| 29 | FLUXITE | #C04FE0 | 20 | 90 |
| 240–255 | MACHINE band | #6E7680 | 4 | 0 (machine entity sprites render on top, §5.8; grid color is minimap/fallback only) |

`variant` is set once at cell creation from the D6 position-keyed RNG and is never persisted (D15); jitter therefore survives save/load bit-identically only in appearance-class, not exact pixels — accepted (§5.13).

### 6.2.5 Machine band contract row (D10)

| ids | class | movement | density | thermal | reactions | mining | rendering |
|---|---|---|---|---|---|---|---|
| 240 MACHINE_HULL, 241 BELT_SURFACE, 242 PIPE_WALL, 243 PIPE_BORE, 244 PORT_IN, 245 PORT_OUT, 246 SLIDE_SURFACE, 247 SOAK_SURFACE, 248 PRESS_ANVIL, 249 GROW_SURFACE ([S], names/roles §5.8.1), 250–255 reserved | MACHINE | immovable to CA; BELT_SURFACE imparts CONVEYOR_SPEED lateral impulse to resting powder cells (§5.8) [V-anchored: conveyors move solid pixels physically resting on them [V: official wiki]]; PORT_IN deletes matching cells → buffer credit; PORT_OUT emits cells; all else solid wall | ∞ (never displaced) | κ=128, no transitions; machines may WRITE temp (heaters/coolers, §5.8) | inert; corrodeRes 255 | hardness 255; removed via deconstruct action refunding entity (§5.8) | flat band color, jitter 4; entity layer owns real visuals |

Extension band 30–39 [S]: reserved for T3 extension materials (final allocation table §5.9.2); property rows compiled per target build — not part of the core set above (§5.2.5).

### 6.2.6 Load-bearing [S] ranges and falsifying observables

| value | range | falsifying observable |
|---|---|---|
| viscosity LAVA = 230 | 180–250 | lava front advances > ~1 cell / 4 ticks → too runny vs game's slow creep [V: official wiki lava behavior]; crusts before spreading a pool → too thick |
| repose SNOW = 4 | 2–8 | snow piles flatter than sand → too low; vertical snow columns → too high |
| hardness STONE = 30 | 10–120 | player digs stone tunnel faster than dirt → wrong ratio; ratio to DIRT (5:1) is the tuned quantity |
| burnRate COAL = 3 | 1–10 | coal cell burns out in < 5 s at 60 Hz → too high (expected ~85 s mean = 255/3 ticks /60) |
| LAVA→SCORIA at 976 K | 800–1100 K | water contact fails to crust lava surface (§5.5 steam reaction should co-trigger crusting) |
| CLOUD→SNOW at 264 K | 248–272 K | no snowfall at world-top altitudes given LAPSE (§4) → raise; snow at mid-altitude rain bands → lower |
| satCap GRAVEL = 4 | 0–8 | gravel beds retaining as much water as sand beds → lower toward 0 |
| jitterAmp GRAVEL = 24 | 12–32 | gravel visually indistinct from stone → raise |

Systemic falsifier for the whole density column: the shaker separation test (§6.10) — WET_SAND/SLAG/GOLD_DUST mixture under agitation must stratify into distinct bands within 10 s sim time; failure indicts RHO_SCALE or the density spacing, not the movement kernel.

## 6.3 Reaction table

Schema and compiled form: §5.5. Tag discipline: the **existence** of a reaction marked ● is game ground truth (source inline); ALL probabilities, windows, and dT values are [S] unless marked otherwise. Temperatures shown in K are quantized to u8 K/8 at compile (D8) and, where they duplicate §3/§6.2 values, are references, not new constants. Unary temperature-threshold transitions (ICE→WATER, WATER→STEAM/ICE, SNOW→WATER, LAVA↔SCORIA, CLOUD→SNOW, WET_SAND→SAND drying, STEAM→WATER cold-condense, SAND→GLASS, STONE/GRAVEL→LAVA) are **not rows here** — they are §6.2's `hotT/coldT` columns, lowered to priority-0 unary rules by the compiler (§5.5). Coarse-field rules CLOUD→rain (RAIN_DENSITY) and evaporation (P_EVAP_BASE) are §5.4's. Unsettled-water despawn (DESPAWN_WATER_S [V: official wiki]) is a §5.4 per-tick probability roll on unsettled water (P_DESPAWN, §5.4.2), not a table rule.

| id | kind | reactants (self + other [+third]) | adj | condition | p /tick | products (self, other[, third]) | auxOp / ledger | dT K | pri |
|---|---|---|---|---|---|---|---|---|---|
| ●wet_sand | pair | SAND + WATER | any8 | — | 1.0 (instant on contact) | WET_SAND, WET_SAND | PARITY_DUP: both born FULL (16 u each); ledger SRC_PARITY_DUP += 16 (parity mode; closed-mass mode drops this row for §5.4.6 absorb T19) | 0 | 20 |
| ●seed_wet | pair | SEED + WATER | any8 | aux(self) < 15 | P_SEED_WET = 0.6 | SEED(aux 15), AIR | ABSORB15 (+1 HUMID); AIR = ledger destroy WATER cell | 0 | 20 |
| ●snow_water_ice | pair | SNOW + WATER | any8 | — | 1.0 (instant on contact, §5.4.5) | ICE, ICE | closed (16+16 u → 2×16 u; 2-cell count [S] mirroring wet-sand — OQ-5/EXP-5 discriminate) | +8 (latent release) | 20 |
| ●water_lava_steam | pair | WATER + LAVA | any8 | — | P_WATER_LAVA = 0.9 | STEAM, KEEP | closed (16u→16u) | +96 | 40 |
| ●snow_lava_scoria | pair | SNOW + LAVA | any8 | — | P_SNOW_LAVA = 0.8 | STEAM, SCORIA | closed both classes | −64 (quench) | 41 |
| ●snow_fire_steam | pair | SNOW + FIRE | any8 | — | P_SNOW_FIRE = 0.9 | STEAM, KEEP | closed | 0 | 30 |
| fire_water_out | pair | FIRE + WATER | any8 | — | 1.0 | dist{SMOKE 0.5, AIR 0.5}, KEEP | ledger destroy FIRE; water keeps class, quench-clamped to 368 K (u8 46) — STEAM only via real boil ≥ 376 K (§5.6.6 rule 1) | −80 | 50 |
| ●steam_trapped | life0 | STEAM | — | life == 0 (§5.3.5 trapped decay: P_GAS_LIFE = 1/120/trapped tick × 15 steps, Erlang-15 mean 30 s = CONDENSE_TRAPPED_S §4) | 1.0 | WATER | closed | +40 | — |
| steam_to_cloud | unary | STEAM | — | T ≤ 368 (latent 16) AND sky-open (y < skyline[x] − CLOUD_BASE) | 1.0 (at latent flip) | CLOUD | closed; detail §5.4.3 exit 2 (HUMID→CLOUD nucleation is the separate T12 path) | 0 | 24 |
| ore_smelt_yield | unary | ORE_POWDER | — | T(self) ≥ 1472 (§3 smelt) | 1.0 (at latent flip) | dist{GOLD_DUST SMELT_GOLD_P = 0.25 (§6.7.4), SLAG 0.75} | COUNT_UP_FLIP; shadows §6.2 column (V5 declared) | 0 | 10 |
| burn:SLAG (T1) | pair | SLAG + AIR | any4 | T ≥ 1072 (ignitionT §6.2) | burnRate[SLAG]/255 (§6.2) | SLAG(life+1; @15→ASH — T1 terminus) , FIRE | life count-up (compiled to combustStep §5.6.6); FIRE = ledger create | +48 | 30 |
| ●slag_burn (T3) | pair | SLAG + AIR | any4 | T ≥ 1072 (ignitionT §6.2) | burnRate[SLAG]/255 (§6.2) | SLAG(life+1; @15→BURNT_SLAG 30), FIRE | life count-up (combustStep §5.6.6); replaces burn:SLAG in the T3 compile (V5 shadows declared) | +48 | 31 |
| burn:COAL | pair | COAL + AIR | any8 | T ≥ 672 | burnRate[COAL]/255 (long burn, §6.2) | COAL(life+1; @15→ASH), FIRE | life count-up (combustStep §5.6.6) | +64 | 30 |
| burn:WOOD | pair | WOOD + AIR | any8 | T ≥ 576 | burnRate[WOOD]/255 | WOOD(life+1; @15→ASH), FIRE | life count-up (combustStep §5.6.6) | +32 | 30 |
| burn:OIL | pair | OIL + AIR | any8 | T ≥ 520 | burnRate[OIL]/255 (fast) | FIRE, FIRE | ledger destroy OIL | +48 | 30 |
| burn:FUNGUS/SPORE/SEED | pair | m + AIR | any8 | T ≥ ignitionT[m] | burnRate[m]/255 | m(life+1; @15→ASH), FIRE | life count-up (combustStep §5.6.6) | +32 | 30 |
| ●spore_germ | pair | SPORE + WATER | any8 | T 272–336 (§3 spore death bound) | P_GERM = 0.1 | FUNGUS(aux 0), AIR | ledger sink `biomass` 16 water units | 0 | 15 |
| spore_germ_moist | unary | SPORE | — | aux ≥ 8 (wicked moisture §5.4); T 272–336 | P_GERM | FUNGUS(aux 0) | moisture → `biomass` sink | 0 | 15 |
| ●seed_germinate | triple | SEED + WATER + DIRT | any8 / below3 (third, kept) | T 272–336 | P_GERM | FUNGUS(aux 0), AIR, KEEP | sink `biomass` 16 units | 0 | 15 |
| fungus_grow | pair | FUNGUS + AIR | above3∪lateral | aux(self) < 15; T 272–336 | P_GROW = 0.02 | FUNGUS(aux+1), FUNGUS(aux = self+1) | GROW; AIR→FUNGUS = ledger source `biomass` | 0 | 10 |
| acid_dissolve | pair | ACID + m (corrodeRes[m] < 255, §6.2.3) | any8 | — | P_CORRODE × (255−corrodeRes[m])/255 | ACID(aux+1; @15→AIR), AIR | COUNT_UP_FLIP (acid exhaustion); ledger destroy m | +16 | 20 |
| acid_dilute | pair | ACID + WATER | any8 | — | P_CORRODE × 55/255 ≈ 0.065 | AIR, WATER | ledger destroy ACID; water class untouched | 0 | 21 |
| fire_die | life0 | FIRE | — | life == 0 (decay §5.3) | 1.0 | dist{SMOKE 0.6, AIR 0.4} | ledger | 0 | — |
| smoke_die | life0 | SMOKE | — | life == 0 | 1.0 | AIR | ledger destroy | 0 | — |

Existence sources for ● rows: wet_sand — "both input cells become Wet Sand" [V: official wiki]; seed_wet — Seed+Water→Wet Seed, 2 cells→1, water absorbed [V: official wiki]; snow_water_ice, snow_lava_scoria (snow consumed) [V: official wiki]; water_lava_steam — "the amount of lava does not decrease" = catalytic KEEP partner [V: official wiki]; snow_fire_steam — "burning Snow → Steam", the game's only renewable water source [V: official wiki]; steam_trapped — 30 s trapped-condense [V: official wiki]; slag_burn — Residue→Burnt Residue under flame/lava [V: official wiki] (the T3 row; T1's burn:SLAG→ASH terminus is an [S] divergence for the extension-free build); spore/seed germination — game grows flora from watered seeds/spores [V: Steam page + official wiki Planter chain]. P_CORRODE = 0.3 [S: range 0.05–1; observable: seconds for acid to eat a 10-cell stone wall].

Notes and deliberate divergences:
- **No SNOW+heat→WATER row**: §6.2 gives snow a hot-transition to WATER at 272 K [S], but the game routes burnt snow straight to STEAM [V: official wiki] — snow_fire_steam (pri 30) plus fire's local heating makes the direct-flame path dominate, reproducing observed behavior while keeping slow ambient melt. If EA observation shows snow *never* melts to water, delete the §6.2 cold-path entry (one-line change; ledger unaffected).
- **Wet seed buoyancy**: seed_wet keeps matId SEED with aux=15; the [V: wiki.gg] "Wet Seed density == Water" behavior is the §5.3 density override on saturated SEED (§6.2.3 note), not a separate material.
- **ore_smelt_yield** is [S] engineering: the demo has no furnace (burning is Flamethrower/lava/Thermal Buffer [V: official wiki]); the 25% gold fraction deliberately mirrors the Shaker's 25% [V: official wiki] so thermal and mechanical refinement have equal expected yield — falsified/retuned if that parity proves imbalanced in playtest (§5.9).
- **Fire spread** has no pair rule: FIRE heats neighbors (§5.6, D8), ignition is the temp window on the burn rows. Cell-count note: burn rows convert an AIR cell to FIRE (ledger create, class c D11); fuel mass exits via the ASH terminal and destroy entries — combustion is deliberately not mass-closed and carries the `combustion` ledger tag (V6).
- Rows acid_dissolve, acid_dilute, burn:COAL/WOOD/OIL involve materials that are [S] additions (no coal/oil/acid/ash/smoke/glass exists in the game — §5.2) — T1 content, absent from the T3 default table.
- **Burnt-residue split, stated once (binding):** the verified chain is Residue→Burnt Residue [V: official wiki]. The T3 compile uses ●slag_burn (SLAG→BURNT_SLAG 30) so §5.9's R4→R5 press chain is closed; §5.8's Thermal Buffer and Kinetic Press produce/consume BURNT_SLAG. The T1 base set has no extension band, so its generic combustion terminus (burn:SLAG included) stays ASH — [S] divergence.

## 6.4 Update-order pseudocode

Normative tick spine. Every stage cites its owning section; internals live there — this section owns only the *order*, the barrier placement, and the cost class of each stage. Order is load-bearing: §5.4.10's audit rows (L2/L4/L5/L8/L15), §5.5's H5 resolution, and §5.8's parity argument all assume exactly this sequence. Any reordering is a spec change, not an optimization.

Cost classes (used in annotations; wall-clock figures are WORLD_BIG, ≤10% chunks awake, 8 workers — the §5.12 envelope; all ms are [I: derived from §6's 15–40 M cell-visits/s class anchor, re-measured at M1 §6.10] unless tagged otherwise):

| class | scales with | typical wall cost |
|---|---|---|
| A | awake cells (~943k visits/tick [I: arithmetic]) | 1.5–4 ms across 8 workers |
| B | coarse cells of awake chunks (~15k values) | 0.01–0.2 ms |
| C | entity/particle counts (machines, bodies, ≤ PARTICLE_CAP) | 0.05–1.5 ms |
| D | awake/dirty chunk count (~230) | <0.1 ms |
| E | O(1) or O(workers) bookkeeping | µs |

Fixed intra-visit kernel order inside the fused sweep (one visit per awake cell per tick, D3): **react → move → heat-relax → phase/latent → combust → water micro-kernels**. Reactions run first and consume the cell's action on firing (a cell reacts XOR moves per tick — §5.5 H5); heat relax and phase steps are field-coupled and ride the same visit (§5.6.3, §5.6.5); water micro-kernels re-read the live word so a converted cell is never double-processed (§5.4.10 L15).

Machines run **after** the CA phases, not before: machine writes are parity-stamped and consumed by the *next* tick's parity flip, so the CA never half-sees a machine edit mid-sweep (§5.8.1, §5.8.3). Input/commands run before the sweep so this tick's sweep sees the edited cells as neighbors/walls; the edited cells themselves are parity-stamped and act from the next tick (2-tick worst-case action latency, §5.14.1).

```js
// ============================ FRAME SCHEDULER (D7, §5.1.6) ============================
// rAF-paced render, fixed-step sim, catch-up capped, debt dropped (slow-mo, no spiral).
const STEP_MS = 1000 / TICK_HZ;                       // 16.667 [I: TICK_HZ=60 §4]
function frame(now) {
  acc += Math.min(now - last, FRAME_CLAMP_MS);        // FRAME_CLAMP_MS=50 [S §5.1.6: 20–100]
  last = now;
  let steps = 0;
  while (acc >= STEP_MS && steps < CATCHUP_MAX) {     // CATCHUP_MAX=2 [per D7]
    simTick(++tick); acc -= STEP_MS; steps++;
  }
  if (acc >= STEP_MS) acc = STEP_MS * 0.999;          // drop debt → time dilates (D7)
  render();                                           // §5.11; reads last committed snapshot (S9)
  requestAnimationFrame(frame);
}

// ============================ SIM TICK — D4 PREFERRED PATH ============================
// SAB grid, N_WORKERS = clamp(hardwareConcurrency − 2, 1, 8) sim workers
// [S: range 1–16; anchored to the game's hardwareConcurrency-2 topology [V: demo bundle]].
// 4 phase barriers per tick (D4, Atomics.wait/notify); serial stages run on worker 0
// after the 4th barrier while others park at the tick-end join.
function simTick(tick) {
  const tickBit = tick & 1;                           // parity epoch (D3)
  const substep = (tick % HEAT_SUBSTEP) === 0;        // coarse cadence gate (§4)

  // -- S1  INPUT / COMMAND APPLY -------------------------- §5.14 · class E–D · <0.1 ms [S]
  // Serial (worker 0). Player tool strokes (brush writes via put(): parity-stamp + wake,
  // §5.3.6c), build/demolish (entity create/remove + stamp/unstamp band cells + buffer
  // flush, §5.8.1), pause/config commands. Tool creates/destroys ledger as SRC_TOOL /
  // per-matId counters (D11). Runs first: edits are visible to this tick's sweep as neighbors/walls; edited cells act from the next tick (§5.14.1).
  applyCommandQueue(tick);

  // -- S2  CHUNK PHASE JOBS ×4 ------------- §5.3/§5.5/§5.6/§5.4 · class A · 1.5–4 ms [I]
  // The dominant stage. Phase p = (cx&1) + 2*(cy&1); chunks within a phase are never
  // 8-adjacent, so jobs write freely into own cells + ≤MAX_MOVE halo, lock-free (D4).
  for (let phase = 0; phase < 4; phase++) {
    enqueueAwakeChunks(phase);                        // Atomics work-queue; sleeping chunks
                                                      //   skipped wholesale (§5.12)
    // each worker, pulling chunk jobs until queue empty:
    //   chunkJob(c):
    //     wakeFixups(c);                             // analytic ambient catch-up + lazy
    //                                                //   temp snap if slept > TEMP_SNAP_TICKS (§5.6.8)
    //     for (y = c.y1; y >= c.y0; y--)             // bottom-up (D3)
    //       for (x in tickBit ? R→L : L→R) {         // alternating scan (D3)
    //         w = grid[i]; if (mat==AIR || parity==tickBit) continue;
    //         RX(i, w);                              // reactions FIRST; firing consumes
    //                                                //   the action — react XOR move (§5.5 H5)
    //         moveDispatch(i, w);                    // CLASS[] switch: powder/wisp/liquid/
    //                                                //   gas/ephemeral (§5.3.0); all writes
    //                                                //   via put() → parity + dirty + wake
    //         heatRelax(i, w);                       // cell↔ambient transfer, stochastic
    //                                                //   8 K rounding (§5.6.3)
    //         phaseStep(i, w);                       // latent aux 0→15, hysteresis (§5.6.5/§5.4.9)
    //         combustStep(i, w);                     // fuel-life, O2 surrogate (§5.6.6 — the compiled form of §6.3's burn rows; they are lowered out of RX, never double-run)
    //         waterMicro(i, w);                      // ambient evap / absorb / wick / drip /
    //                                                //   despawn rolls (trapped-steam condensation lives in stepGas, §5.3.5) —
    //                                                //   skip-when-full + claim-or-defer (§5.4)
    //       }
    //     if (substep) ambientDiffuse(c);            // §5.6.2: 5-pt FTCS over the chunk's 64
    //                                                //   coarse values; sleeping neighbors read
    //                                                //   as analytic Dirichlet; wake-on-gradient
    //                                                //   > WAKE_GRAD_K. Runs INSIDE the phase
    //                                                //   job (Gauss–Seidel-flavored, §5.6.2) —
    //                                                //   class B, ~0.01 ms amortized [I]
    //     coarseSubPass(c);                          // §5.4.1: rebuild cloudCount/airFrac
    //                                                //   (exact, no drift); drain this chunk's
    //                                                //   pending event queue with re-validation
    //                                                //   (nucleate/dew/precip — §5.4.10 L2)
    //     commitChunkMeta(c);                        // dirty rect union, activity counter
    //                                                //   (failed dense-over-light swaps count —
    //                                                //   §5.3.1 inversion-wake rule)
    phaseBarrier(phase);                              // Atomics.wait/notify (D4) — 4/tick
  }

  // ---- serial tail: worker 0 runs S3–S8; workers 1..N-1 park at tickEndJoin ----

  // -- S3  PARTICLE INTEGRATION (D9) -------------------- §5.3/§5.14 · class C · <0.2 ms [I]
  // For each live particle: vy += GRAVITY (0.06 [V: demo bundle]); clamp per-word cap
  // (RAIN_VMAX for rain words [S §5.4.5]); trace trajectory ≤ MAX_MOVE cells/tick against
  // grid; on hitting support, claim-or-defer reinsertion (claim AIR above support; failure
  // ⇒ particle survives to next tick — never dropped, §5.4.10 L4/L7). SOAK_SURFACE zeroes
  // velocity on reinsert (§5.8.2). Expensive tier: in-flight word flips vs ambient (§5.4.5).
  // Mass: the cell word rides inside the particle — closure counts the list (D11).
  integrateParticles(tick);

  // -- S4  SERIALIZED COARSE CLIMATE PASS (every HEAT_SUBSTEP) - §5.4 · class B · 0.1–0.2 ms/pass [I]
  if (substep) coarseClimatePass(tick);
  // Fixed row-major order, one worker → deterministic, race-free (D6). Contents (§5.4.4/
  // §5.4.7/§5.4.8): HUMID diffusion (flux-limited, airFrac-gated, ×HUMID_BUOY up, +wind at
  // expensive tier); nucleation/dew TRIGGERS → enqueued per-chunk events
  // (apply at S2 drain next tick, re-validated; never direct writes into awake chunks) +
  // wake pokes for decks with cloudCount ≥ RAIN_DENSITY — precipitation itself fires
  // inside the chunk's own S2 coarseSubPass (§5.4.5); ocean capture/emission/reservoir-evap on oceanU; sleeping-chunk
  // slow processes via waterTop/skyline (surface evap, soil drying, dew — render-dirty
  // only, destabilizing edits wake instead); water-table equalization (medium tier) or
  // coarse pressure solve, PRESSURE_ITERS Gauss–Seidel (expensive tier).

  // -- S5  MACHINE PHASE ------------------------------------ §5.8 · class C · 0.1–0.5 ms [S]
  // Serial, machine-list id order, keyed RNG rnd(mx, my, tick, STREAM_MACHINE) (D6) — worker count
  // cannot perturb shaker rolls. Machines never sleep; their writes wake chunks (§5.8.1).
  for (const m of machinesByIdOrder()) {
    machineIntake(m);      // PORT_IN: delete matching cell + credit buf, ONE op (L8, §5.4.10)
    machineProcess(m);     // recipes/state: shaker transform, smelt batch, planter growth,
                           //   pump network share, logic/sensor eval, power nets (§5.8)
    machineOutput(m);      // PORT_OUT: debit buf + claim-or-defer emit; failed claim ⇒
                           //   backpressure, buffer holds (L9). Belts: phase-accumulator
                           //   carry, front-first column shift (§5.8.3). Launchers: velocity
                           //   boost on particles at tile → S3 next tick (§5.8.2).
  }
  // Writes land via put() with parity stamped for THIS tick — consumed by next tick's
  // flip, so no CA interference (§5.8.3). Cross-owner discipline (compare-guarded op
  // lists) is a D5 concern; under D4's serial tail all CA workers are parked.

  // -- S6  RIGID-BODY STEP ------------------------- §5.7 · class C · ≤1.5 ms budget [S §5.7]
  // Island detection (budget ISLAND_BUDGET cells, ISLAND_MS/tick cap), Box2D-lite body
  // integration, settled-body rebake into grid cells (REBAKE_MS cap). All grid writes via
  // put(). Skipped entirely at cheap terrain tier (crumble-only, §6.8).
  stepRigidBodies(tick);

  // -- S7  LEDGER MERGE (D11) ------------------------------------ §6.10 · class E · µs
  mergeWorkerLedgers();                               // sum per-worker create/destroy counters
                                                      //   + named water channels (§5.4.10)
  if (tick % AUDIT_EVERY === 0) auditClosure();       // full-scan U(t) vs ledger; mismatch ⇒
                                                      //   bisect + single-worker replay (§6.10)

  // -- S8  DIRTY-RECT FINALIZE + SLEEP/WAKE COMMIT -------- §5.12 · class D · <0.1 ms [I]
  for (const c of awakeChunks()) {
    if (c.activityThisTick === 0 && ++c.quiet >= SLEEP_TICKS) sleepChunk(c);   // §4
    else c.quiet = 0;
  }
  applyWakeQueue();                                   // gradient wakes (§5.6.2), coarse pokes
                                                      //   (§5.4.4), machine/put() wakes (§5.3.6c)
  publishDirtyList(tick);                             // per-chunk dirty rects → render side,
                                                      //   double-buffered list (S9)

  // -- S9  RENDER SNAPSHOT / UPLOAD HANDOFF ----------- §5.11 · class D (sim side ≈ 0)
  // D4: renderer reads the grid SAB directly — no copy. The handoff is only the atomic
  // publish of {tick, dirtyChunkList}: two list buffers swapped by index so render never
  // walks a half-written list; per-cell tearing is impossible (whole-word cells, D2) and a
  // one-tick-stale rect is self-healing (redrawn next publish). Upload strategy, coalescing,
  // and LOD source-switch are §5.11.2's; that cost lands on the render thread, not here.
  Atomics.store(shared.publishedTick, 0, tick);
  tickEndJoin();                                      // workers 1..N-1 resume for next tick
}
```

### 6.4.1 D5 fallback variant (no COOP/COEP — postMessage stripes)

Same stage semantics, different transport: persistent stripe ownership (each worker owns a contiguous band of chunk columns, D5), no shared grid, exchange by transferables. Seam band (width 2×MAX_MOVE) has alternating tick ownership — left owner even ticks, right owner odd ticks — so seam matter simulates at 30 Hz (accepted artifact, mitigations §5.12). Serial stages (S4–S8 equivalents) run on the manager worker, which mirrors the shipped game's manager-worker role [V: demo bundle].

```js
// ================= D5 TICK — per stripe worker w, band B[w] ==========================
onTickMessage(tick, inbox) {
  // -- F1  HALO EXCHANGE (apply) --------------------------------- §5.12 · class D
  // inbox (from both neighbors + manager, sent at their previous F4): halo bands (edge
  // cell columns, width MAX_MOVE — read-only ghost copies), wake pokes, guarded machine
  // op-lists (QueueSetCell pattern: op carries expected current matId; mismatch voids op
  // AND its ledger entry — §5.8.0/[V: demo bundle], kept).
  applyHalos(inbox); applyGuardedOps(inbox);

  // -- F2  MIGRANT APPLY ----------------------------------------- §5.12 · class C
  // Cells/particles that crossed into B[w] last tick (their words travel in the migrant
  // list — mass rides the message, D11; closure counts in-flight lists like L7 §5.4.10).
  // Claim-or-defer insertion; failed claims bounce back into next tick's migrant list.
  applyMigrants(inbox);

  // -- F3  OWNED-BAND TICK ------------------------- §5.3–§5.6 · class A (per band)
  // Identical fused chunk jobs as S2 (react→move→relax→phase→combust→water micro, plus
  // substep ambientDiffuse + coarseSubPass), but NO phase checkerboard needed: one writer
  // per band. Interior chunks always; seam-band chunks only on this band's ownership
  // parity (tick&1) — the other tick they are frozen (30 Hz seam). Writes that would
  // exceed the band + owned seam are emitted as migrants, never applied locally.
  tickOwnedChunks(tick);
  integrateOwnedParticles(tick);                      // S3 equivalent, partitioned by x

  // -- F4  COMMIT (send) ----------------------------------------- §5.12 · class D
  postToNeighbors({ halos: exportEdgeBands(),        // width MAX_MOVE, transferables
                    migrants: exportMigrants() });
  postToManager({ ledgerPartial, dirtySummary,       // per-chunk dirty rects + sleep votes
                  renderPayload: exportDirtyChunkPixels() });   // D5 has no SAB: dirty
                                                     //   chunk cell-words copied out for the
                                                     //   render-side mirror (§5.11.2)
}

// ================= D5 MANAGER, per tick (after all F4s arrive) =======================
//   S4 coarse climate pass (owns the global coarse fields under D5; sleeping-chunk
//      surface edits ship as guarded ops to stripe owners' F1 inboxes — §5.4.1)  · class B
//   S5 machine phase → guarded op-lists routed to stripe owners (F1)    · class C
//   S6 rigid step (bodies span stripes; manager owns them)              · class C
//   S7 ledger merge + audit                                             · class E
//   S8 sleep/wake commit from dirty summaries; wake pokes → owners      · class E
//   S9 render mirror update from renderPayloads + publish dirty list    · class D
//   then broadcast tick+1 start messages (the F1 inboxes).
```

D5 costs one message round-trip of latency per stage that crosses ownership (machine ops land one tick later than under D4) and ~2–8 structured-clone/transfer hops per tick per worker (µs–0.1 ms each [I: class estimate]); determinism holds because seam ownership is a fixed function of tick parity and all serial stages run in fixed order on the manager (D6). The shipped game's verified topology (hardwareConcurrency−2 workers, 80-cell thread columns, MessageChannel mesh, SABs without Atomics) and our critique of it are §5.12's (§6.6 diagram).

### 6.4.2 Stage → owner → cost summary

| stage | owner | class | wall @ envelope | barrier after? |
|---|---|---|---|---|
| S1 input/commands | §5.14 | E–D | <0.1 ms [S] | no (serial head) |
| S2 phase jobs ×4 (fused sweep + ambient substep + coarse sub-pass) | §5.3/§5.5/§5.6/§5.4 | A | 1.5–4 ms [I] | 4 phase barriers (D4) |
| S3 particle integration | D9/§5.3 | C | <0.2 ms [I] | no (serial tail) |
| S4 coarse climate pass (per HEAT_SUBSTEP) | §5.4 | B | 0.1–0.2 ms/pass [I] | no |
| S5 machine phase | §5.8 | C | 0.1–0.5 ms [S] | no |
| S6 rigid bodies | §5.7 | C | ≤1.5 ms budgeted [S] | no |
| S7 ledger merge (+ periodic audit) | §6.10/D11 | E | µs | no |
| S8 dirty/sleep commit | §5.12 | D | <0.1 ms [I] | tick-end join |
| S9 render handoff | §5.11 | D | ≈0 sim-side | — |

Typical sim total 2–6 ms/tick at the envelope [I: sum of above]; render budget separately ≤4 ms on the render thread (§5.11.11). Single-thread WORLD_MED runs the same simTick with S2 as one plain sweep, no barriers.

## 6.5 Water cycle state machine

Normative diagram + transition table for the ten constitution §5 states (mechanics §5.4; phase thresholds §6.2; movement §5.3). BUFFER (D10 machine/pipe/item stores) and SINK (parity-mode ledger sinks) appear as explicitly-marked non-state stores; SRC is the parity-duplication source. Edge ids T1–T30 are referenced throughout §5.4.

```mermaid
stateDiagram-v2
    direction TB

    state "ATMOSPHERE" as ATMO {
        HUMID: HUMID — coarse u8 field, u per coarse cell
        STEAM: STEAM — gas cells (matId 19)
        CLOUD: CLOUD — gas cells (matId 21)
        RAIN: RAIN — label. falling water-family word (D9 particle or cell vel>0)
    }
    state "SURFACE / FREE PHASE" as SURF {
        WATER: WATER — liquid cells (matId 15)
        SNOW: SNOW — powder cells (matId 13)
        ICE: ICE — rigid cells (matId 23)
    }
    state "SUBSTRATE" as SUBS {
        MOIST: MOIST — aux 1..15 of porous cells, WET_SAND = 16u
        AQUIFER: AQUIFER — label on flooded subsurface WATER
    }
    state "BOUNDARY STORES" as BND {
        OCEAN: OCEAN — reservoir counter oceanU
        BUFFER: BUFFER — pump, pipe, item counters (D10)
        SINK: SINK — despawn and open-edge ledger lines (parity mode)
    }

    WATER --> STEAM: T1 boil >=376K latent16
    STEAM --> WATER: T2 trapped 30s or contact <=368K
    WATER --> ICE: T3 freeze <=272K latent16
    ICE --> WATER: T4 melt >=280K latent16
    SNOW --> WATER: T5 melt >=272K latent16
    SNOW --> ICE: T6 compact depth>=12 or +WATER
    SNOW --> STEAM: T7 burn (FIRE or LAVA adj)
    WATER --> HUMID: T8 surface evap, skip-if-full
    MOIST --> HUMID: T9 soil evap x0.25
    STEAM --> HUMID: T10 wisp absorb P=.01
    STEAM --> CLOUD: T11 <=368K above skyline
    HUMID --> CLOUD: T12 h>=192 sky-open, -16u
    CLOUD --> HUMID: T13 dissolve h<96
    HUMID --> WATER: T14 dew h>=204 cool
    CLOUD --> RAIN: T15 tally>=6 warm, drop
    CLOUD --> RAIN: T16 tally>=6 Tamb<=264K, flake
    RAIN --> WATER: T17 land + claim (flake lands as SNOW)
    RAIN --> RAIN: T18 in-flight flip (E tier)
    WATER --> MOIST: T19 absorb 16u multi-nbr
    MOIST --> MOIST: T20 wick 4u down-lat-up
    MOIST --> WATER: T21 drip-gather 16u
    MOIST --> STEAM: T22 flash-dry >=376K vent req
    WATER --> AQUIFER: T23 reclassify only
    AQUIFER --> WATER: T23 reclassify only
    AQUIFER --> BUFFER: T24 pump intake R_PUMP
    BUFFER --> WATER: T25 vent emit + claim
    WATER --> OCEAN: T26 enter ocean region +16u
    OCEAN --> WATER: T27 shore emit below level
    OCEAN --> HUMID: T28 reservoir evap
    HUMID --> HUMID: T29 diffuse + buoyant + wind
    WATER --> SINK: T30 unsettled 45s (parity mode)

    note right of BND
        SRC (parity mode) — SAND+WATER makes 2 WET_SAND, +16u into MOIST,
        ledgered SRC_PARITY_DUP. Closed-mass mode replaces with T19.
    end note
```

### 6.5.1 Transition table

Kind per D11: (a) in-place rewrite, (b) swap, (c) ledgered store transfer; "label" = reclassification, no mutation. Tier: C cheap / M medium / E expensive (cumulative — §5.4.11). Evidence tags: direction vs value tagged separately where they differ. All temperatures are §6.2 quantized thresholds.

| id | edge | kind | trigger condition (exact) | rate / latency | tier | evidence |
|---|---|---|---|---|---|---|
| T1 | WATER → STEAM | a | per-cell T ≥ 376 K (u8 47); `aux` latent counter reaches 16 driven ticks (§5.4.9) | 16 driven ticks ≈ 0.27 s [I: arithmetic]; boil-front speed ≈ 2.5 cells/s [I] | C | direction [V: Steam page]; threshold [S §3] |
| T2 | STEAM → WATER | a | (i) up/up-L/up-R all non-passable this tick → life nibble exhausted (P_GAS_LIFE = 1/120 per trapped tick × 15 steps, §5.3.5; mean 30 s); (ii) T ≤ 368 K with solid/liquid 4-neighbor → latent 16 | (i) mean 30 s [V: official wiki value; Erlang-15 shape [S], Open Q]; (ii) ≈ 0.27 s at contact | C | [V: official wiki "condenses after 30 seconds, falls as rain"] |
| T3 | WATER → ICE | a | T ≤ 272 K (u8 34); latent 16 | freeze-front ≈ 1.7 cells/s vs strong source [I: §5.4.9 arithmetic] | C | direction [V: Cryoblaster freezes water, demo bundle]; threshold [S §3] |
| T4 | ICE → WATER | a | T ≥ 280 K (u8 35); latent 16; 8 K hysteresis gap vs T3 is deliberate (§5.4.9) | as T3 | C | direction [V: Steam page "ice melts into water"] |
| T5 | SNOW → WATER | a | T ≥ 272 K (u8 34); latent 16 | as T3 | C | direction [I: slush behavior class]; threshold [S §6.2] |
| T6 | SNOW → ICE | a / §5.5 pair | (i) compaction: ≥ SNOW_COMPACT_DEPTH = 12 contiguous SNOW above, P_COMPACT = 0.01/tick, 1:1; (ii) SNOW + WATER → 2 ICE (conserving, §5.4.5) | (i) mean 100 ticks ≈ 1.7 s once buried [I]; (ii) instant on contact | M / C | (ii) direction [V: official wiki]; counts + (i) entirely [S] |
| T7 | SNOW → STEAM | §5.5 pair | FIRE/LAVA adjacency (reaction table §5.5; not a flammability — §6.2 note) | instant on contact | C | [V: official wiki "when burned, creates Steam… only renewable source of Water besides duplication"] |
| T8 | WATER → HUMID | c | surface (AIR above); P = EVAP_LUT[t8] × (255 − h)/255; **skip if h > 239** | P_EVAP_BASE = 0.002/tick at 300 K dry [§4]; ×2 per EVAP_T_DOUBLE = 16 K [S: 8–32] | M | route existence [S]; game's ambient evap is a despawn sink instead [V: official wiki] |
| T9 | MOIST → HUMID | c | porous surface cell, m > 0; P = T8 formula × EVAP_SOIL_MULT = 0.25; moves ≤ 4 u; skip if room < 4 | [S: 0.05–1] | M | [S] |
| T10 | STEAM → HUMID | c | ≤ 1 STEAM 8-neighbor, T ≤ 368 K, not sky-open, h ≤ 239 | P_STEAM_ABSORB = 0.01/tick [S: 0.001–0.05] | M | [S: performance transition, §5.4.3] |
| T11 | STEAM → CLOUD | a | T ≤ 368 K (latent 16) AND y < skyline[x] − CLOUD_BASE = 16 | condensation ceiling ≈ skyline + 10–30 cells [I: §5.4.3 arithmetic] | M | product specialization of §6.2 coldMat, deferred to §5.4 by that table |
| T12 | HUMID → CLOUD | c | coarse h ≥ CLOUD_SPAWN = 192 [§4], sky-open coarse cell; event re-validated at drain (§5.4.4); −16 u, +1 CLOUD at keyed-random valid cell | ≤ 1 nucleation / coarse cell / coarse pass (4 ticks) [S] | M | [S] |
| T13 | CLOUD → HUMID | c | h < 96 AND cloudCount < RAIN_DENSITY AND h ≤ 239 | P_CLOUD_DISSOLVE = 0.002/tick [S: 1e-4–0.01] | M | [S] |
| T14 | HUMID → WATER | c | h ≥ DEW_THRESHOLD = 204 [I: 0.8 × 255, §4] AND coarse ambient ≤ 288 K [S: 278–298]; −16 u, droplet on claimed solid-adjacent AIR cell | P_DEW-class, ≤ 1/coarse cell/pass [S] | M | [S: closes the underground loop, §5.4.4] |
| T15 | CLOUD → RAIN | c → D9 | cloudCount[c8] ≥ RAIN_DENSITY = 6 [§4], ambient at consumed cell > 264 K; CLOUD cell deleted, WATER-word particle spawned | 1 drop / coarse cell / RAIN_PERIOD = 4 ticks = 15 drops/s [S: 1–16] | M | sky-rain existence [V: Steam page]; all values [S] |
| T16 | CLOUD → RAIN (snow) | c → D9 | as T15 with ambient ≤ 264 K [S §6.2]; SNOW-word particle (WISP drift on landing class) | as T15 | M | snow-as-wisp [V: official wiki]; branch [S] |
| T17 | RAIN → WATER / SNOW cells | D9 reinsertion | particle reaches non-passable support; claim AIR above it; on claim failure particle survives (never dropped) | fall at GRAVITY = 0.06 cells/tick² [V: demo bundle], capped RAIN_VMAX = 3 cells/tick [S: 1–8] | C (cell rain) / M (particles) | [I: D9 mechanics] |
| T18 | RAIN → RAIN (word flip) | a (on particle word) | crossing ambient ≤ 264 K → SNOW word; ≥ 280 K → WATER word; mass unchanged | 1 ambient probe / particle / tick | E | [S] |
| T19 | WATER → MOIST | c | ≥ 1 porous 4-neighbor AND Σ room across 4-neighborhood ≥ 16; distributes 16 u priority down/lat/up; **insufficient room → refuse (ponding)** | P = 1 when eligible (instant wetting) | M (conserving); C uses S1 instead | absorb behavior [V: official wiki]; conserving variant [S] |
| T20 | MOIST → MOIST | c (u move) | porous cell m > 0: drain down (4 u) ≻ equalize lateral (2 u, Δm ≥ 2) ≻ capillary rise (4 u, m ≥ WICK_UP_MIN = 12, P_WICK_UP = 0.25) | WICK_QUANTUM = 4 u/transfer [§4]; fringe height ~2–4 cells [I: flux balance] | M | [S]; wet-sand-holds-shape anchor [V: official wiki] |
| T21 | MOIST → WATER | c | saturated cell (m = capEff), AIR below, gather ≥ 16 u from self + ≤ DRIP_GATHER = 4 cells above, claim succeeds | P_DRIP = 0.05/tick gate [S: 0.01–0.25] | M | percolation-into-caves existence [I: FogWater pockets under terrain [V: demo bundle]]; mechanism [S] |
| T22 | MOIST → STEAM | c | WET_SAND T ≥ 376 K, latent 16, adjacent claimable AIR (**no vent → no flip**, §5.4.6) | as T1 | C | [S; §6.2 WET_SAND hot row defers here] |
| T23 | WATER ↔ AQUIFER | label | free surface of connected component below skyline (flood-fill label, lazy) | — (no mutation, no ledger) | M | [S] |
| T24 | AQUIFER/WATER → BUFFER | c | PORT_IN intake mask (D10), machine phase; delete cell + credit buffer in one owner op | R_PUMP owned by §5.8/§6.7; sustainable yield ≈ min(R_PUMP, DISPERSION_WATER × aperture) [I] | C | pumping loop [V: official wiki]; lava refusal §5.8 [V] |
| T25 | BUFFER → WATER | c | PORT_OUT with claim success; failure → backpressure (buffer holds) | vent rate §5.8 | C | pipes/vents [V: official wiki] |
| T26 | WATER/RAIN → OCEAN | c | cell or particle enters worldgen-designated ocean region; delete, oceanU += 16 | instant | M | store design [S] per D11 |
| T27 | OCEAN → WATER | c | region AIR cell below OCEAN_LEVEL adjacent to sea body, oceanU ≥ 16, claim; oceanU −= 16 | coarse-pass cadence; self-repairs toward OCEAN_LEVEL | M | [S] |
| T28 | OCEAN → HUMID | c | §5.4.2 formula on virtual surface columns; skip-when-full; oceanU −= 16 per event | as T8 | M | [S] |
| T29 | HUMID ↔ HUMID | c (u move) | coarse diffusion HUMID_DIFF = 0.05/pass × airFrac gate; ×HUMID_BUOY = 2 upward; +wind ≤ WIND_MAX = 0.2 cells/pass (E); flux-limited both ends | every HEAT_SUBSTEP = 4 ticks [§4] | M (wind E) | [S] |
| T30 | WATER → SINK | c | parity mode only: unsettled (moved this tick or open fall) → P_DESPAWN = 1/2700/tick | mean 45 s [V: official wiki value]; T2: off or redirected to oceanU | C | [V: official wiki] |
| S1 | ∅ → MOIST (+16 u) | §5.5 pair + ledger | parity mode: SAND + WATER → 2 WET_SAND; ledger SRC_PARITY_DUP += 16 every firing | instant on contact | C | reaction [V: official wiki]; duplication accounting [I: arithmetic, §5.4.6] |

### 6.5.2 Load-bearing [S] rates — ranges and falsifiers

Constitution-§4 constants (P_EVAP_BASE, CLOUD_SPAWN, RAIN_DENSITY, LAPSE, SAT_CAP, WICK_QUANTUM, HUMIDITY_MAX, CONDENSE_DEW, DESPAWN_WATER_S, CONDENSE_TRAPPED_S) carry their ranges there and in §6.7; this table covers the constants THIS section introduces. Derived [I] values (P_GAS_LIFE = 1/120 — §5.3.5's trapped-steam decay, P_DESPAWN = 1/2700, DEW_THRESHOLD = 204) inherit their parents' ranges.

| constant | value | range | falsifying observable |
|---|---|---|---|
| EVAP_T_DOUBLE | 16 K | 8–32 | instrumented pond pair: warm (+16 K) pond must shrink ≈ 2× faster; solar ponds vanishing in minutes → raise |
| EVAP_SOIL_MULT | 0.25 | 0.05–1 | beach stays damp ~minutes after flood recedes; seconds → lower, hours → raise |
| P_STEAM_ABSORB | 0.01 | 0.001–0.05 | thin indoor steam trails should fade in 1–2 s; lingering minutes → raise (watch: sky chunks never sleeping) |
| P_CLOUD_DISSOLVE | 0.002 | 1e-4–0.01 | orphan cloud puffs persisting after humidity collapse → raise |
| CLOUD_BASE | 16 cells | 0–64 | ground fog over every pond → raise; clouds only at world top → lower |
| HUMID_DIFF | 0.05/pass | 0.01–0.2 | sealed cave reaching outdoor humidity in seconds → lower; dry canyon beside lake for minutes → raise |
| HUMID_BUOY | 2.0 | 1–4 | clouds nucleating at pond level → raise; vapor never reaching deck altitude → raise; all humidity pinned at world top → lower |
| HUMID_INIT | 64 u | 0–128 | initial-condition only; equilibrates ~10³ ticks — no steady-state observable |
| WIND_MAX | 0.2 cells/pass | 0–0.5 | rain always refalling into source lake → raise; decks racing across sky → lower |
| RAIN_PERIOD | 4 ticks | 1–16 | cloudburst emptying deck < 1 s → raise; drizzle never draining deck → lower |
| RAIN_VMAX | 3.0 cells/tick | 1–8 | rain visibly slower than falling sand → raise |
| SNOW_COMPACT_DEPTH | 12 | 6–24 | 20-deep drifts never glaciate → lower; surface dustings icing → raise |
| P_COMPACT | 0.01/tick | 1e-3–0.1 | buried snow should glaciate in ~2–20 s, not frames |
| WICK_UP_MIN | 12 u | 8–15 | capillary fringe above pool line ~2–4 cells; whole beach saturates → raise |
| P_WICK_UP | 0.25 | 0.05–0.5 | no visible damp line above waterline → raise |
| P_DRIP | 0.05/tick | 0.01–0.25 | cave ceiling under lake drips within seconds of saturation; shower → lower |
| DRIP_GATHER | 4 cells | 1–8, hard ≤ MAX_MOVE | gravel-under-sand columns never percolating → raise (bounded by D4 halo) |
| TABLE_EQ_RATE | 1 cell/component/tick | 1–8 | stair-stepped pool surfaces persisting > 2 s → raise; audible snap-flat → lower |
| PRESSURE_ITERS | 12 | 4–40 | artesian fountain height oscillating tick-to-tick → raise; solve > 0.5 ms → lower |
| AUDIT_EVERY | 3600 ticks | 600–36000 | overhead/latency trade only; no gameplay observable |
| STREAM_WATER_COARSE / STREAM_WICK | 11 / 12 | — | D6 stream registry ids [S]; changing either changes every outcome (save-compat surface, §5.1.7) |

### 6.5.3 Machine invariants (asserted by §6.10)

1. Every edge above is exactly one D11 kind; T23 is the only no-op label edge; S1/T30 are the only parity-mode source/sink edges; closed-mass mode runs with SRC_PARITY_DUP = SNK_DESPAWN = SNK_BOUNDARY ≡ 0.
2. No transition writes a field without the skip-when-full precheck (L1) and no transition writes a cell without claim-or-defer or ownership (L4/L5).
3. Every u leaving a store arrives in exactly one other store in the same tick, or in a named sink — verified by the §5.4.10 closure equation each AUDIT_EVERY ticks and per-tick in debug soaks.
4. The graph is strongly connected through the ambient cycle (WATER → HUMID → CLOUD → RAIN → WATER and WATER → MOIST → WATER) — no water state is a dead end except via BUFFER/OCEAN, which re-emit (T25/T27). A reachability check over the compiled transition set guards refactors.
5. Determinism: identical seeds produce identical edge firings at any worker count (D6 keyed streams; serialized coarse pass; fixed drain order) — the 1-vs-8-worker grid diff (§6.10) covers every edge in this table.

## 6.6 Chunk/worker topology diagram

Three diagrams: the shipped game's verified reconstruction, our D4 path, our D5 path. Legend: `═▶` SAB read/write (no message), `──▶` postMessage, `▲/▼` per-tick direction, `S#` sim worker.

### 6.6.1 Shipped topology (verified reconstruction, `[V: demo bundle]`; §5.12.4)

```
 world 1280×1280, chunkSize 40; vertical thread columns 80 cells wide, round-robin
 (example: hardwareConcurrency 6 → 4 sim workers; 16 columns c0..c15)

  c0  c1  c2  c3  c4  c5  c6  c7  c8  c9  c10 c11 c12 c13 c14 c15
 ┌───┬───┬───┬───┬───┬───┬───┬───┬───┬───┬───┬───┬───┬───┬───┬───┐
 │S1 │S2 │S3 │S4 │S1 │S2 │S3 │S4 │S1 │S2 │S3 │S4 │S1 │S2 │S3 │S4 │  interleaved ownership
 └───┴───┴───┴───┴───┴───┴───┴───┴───┴───┴───┴───┴───┴───┴───┴───┘
   ↑ every internal column edge (15 of them × 1280 rows) = seam cells
     (isCellXAtThreadSeam) → cross-thread reports, machine-count-dependent layout

              MAIN (UI, React, PixiJS render, input)
               │ boot: spawn; steady-state: SABs only (EA: SAB = ONLY main→worker channel)
               ▼
          ┌─────────┐   MessageChannel mesh: every pair {S_i,S_j}, plus managerPort each
          │ MANAGER │◀───────────┬───────────┬───────────┐
          └─────────┘            │           │           │
               ▲             ┌───┴──┐    ┌───┴──┐    ┌───┴──┐    ┌──────┐
               └────────────▶│  S1  │◀──▶│  S2  │◀──▶│  S3  │◀──▶│  S4  │   seam reports,
                             └──┬───┘    └──┬───┘    └──┬───┘    └──┬───┘   deferredChunkReports,
      authoritative state:      │           │           │           │       orchestration
      plain-JS 2D cell array    ▼           ▼           ▼           ▼
      + particle objects,   ╔═══════════════════════════════════════════╗
      PER-WORKER, sliced    ║ SharedArrayBuffers (projections, NO Atomics)║
      by owned columns      ║  frame RGBA w×h×4 ─▶ read by MAIN render   ║
                            ║  obstacle plane; mapData/wallData/+1 (w×h) ║
                            ║  small sync SABs: 4,3,27,4,2,32f,8 bytes   ║
                            ╚═══════════════════════════════════════════╝
 per tick: sim in-worker → seam/deferred reports over mesh → all workers blit
 owned columns into SAB planes → main composites frame SAB via Pixi. No barrier
 primitive visible; cadence via rAF-clamped loop (20 ms delta clamp) + manager.
```

### 6.6.2 D4 path — SAB + Atomics, 4-phase checkerboard (§5.12.5a, §5.12.6)

```
 chunk phases (phase = (cx&1) + 2·(cy&1)); same digit = may run concurrently:
      cx→ 0   1   2   3   4   5                ownership: NONE persistent —
 cy  ┌───┬───┬───┬───┬───┬───┐                 any worker may run any chunk job;
  0  │ 0 │ 1 │ 0 │ 1 │ 0 │ 1 │                 same-phase chunks never 8-adjacent
  1  │ 2 │ 3 │ 2 │ 3 │ 2 │ 3 │                 halos: none copied — a job writes
  2  │ 0 │ 1 │ 0 │ 1 │ 0 │ 1 │                 ≤MAX_MOVE=8 past its border into
  3  │ 2 │ 3 │ 2 │ 3 │ 2 │ 3 │                 neighbors; safe because
     └───┴───┴───┴───┴───┴───┘                 2×MAX_MOVE ≤ CHUNK (16 ≤ 64)

 MAIN                          SAB: grid Uint32Array + chunk-meta SoA + job array + barrier cell
  │ tick start: UI/input command apply (S1, §6.4) ═▶ grid
  │ build awake-phase job lists ═▶ job array;  Atomics.store(barrier); Atomics.notify
  ├────────── phase p = 0,1,2,3 : ──────────────────────────────────────────────┐
  │   W1..W8: loop { j = Atomics.add(jobIdx,1); j<n ? simChunk(job[j]) : break }│
  │           simChunk: sweep cur rect, touch/wake, reactions, heat — all ═▶ SAB│
  │   W_i done: Atomics.sub(remaining,1)==1 ? Atomics.notify(MAIN)             │
  │   MAIN/W: Atomics.wait until remaining==0        ← barrier (4 per tick)    │
  └────────────────────────────────────────────────────────────────────────────┘
  │ serial tail (worker 0): particles S3 · coarse climate S4 · machines S5 · rigid S6 ═▶ grid
  │ end tick: MAIN ═▶ read dirty summaries from SAB → texSubImage2D per rect → draw
  ▼
 messages per tick: 0. copies per tick: 0. barriers: 4.
```

### 6.6.3 D5 path — persistent stripes + halo exchange (§5.12.5c→D5, §5.12.6)

```
 virtual stripes every VSTRIPE_COLS=8 chunk columns (512 cells) — fixed by world,
 not by worker count; workers own CONTIGUOUS runs (example: 8 workers, WORLD_BIG):

   x=0      512     1024                                            4096
   ┌────────┬────────┬────────┬────────┬────────┬────────┬────────┬────────┐
   │   W1   ║   W2   ║   W3   ║   W4   ║   W5   ║   W6   ║   W7   ║   W8   │
   └────────┴────────┴────────┴────────┴────────┴────────┴────────┴────────┘
            ║ each ║ = seam band 2×MAX_MOVE=16 cells wide, full height
            ║ owner(band, tick): even tick → left worker, odd tick → right
            ║ (band simulates at 30 Hz effective; §5.12.6 mitigations)
   halo view: each worker keeps read-only copies of the MAX_MOVE=8-cell strip
   beyond each of its outer edges, refreshed every tick by the exchange.

 per-tick message flow (t → t+1):
   MAIN ──▶ W_i : input intents for cells W_i owns (brush, machine writes)   [8 msgs]
   W_i  : apply migrants_in (canonical (y,x,streamId) order, parity pre-set)
          then sweep own stripe + owned seam bands (uses halo copies as
          read-only boundary), collect: migrants_out, halo strips, dirty rects
   W_i ──▶ W_{i±1} : { haloStrip 8×2304×4B ≈ 73.7 KB, migrants, seq# }
                     (transferables; 14 msgs total at 8 workers)
   W_i ──▶ MAIN    : { dirty-rect pixel patches, activeCounts, ledger }      [8 msgs]
   MAIN : merge ledgers, upload patches, draw; next tick begins when all
          seq#(t) arrived (exchange doubles as the barrier)
 messages: ~30/tick.  copies: ~1.03 MB halo + patches.  no SAB, no Atomics.
```

Cross-checks: per-tick costs of 6.6.2/6.6.3 are modeled in §5.12.5; seam correctness invariants in §5.12.6; tier selection between them at boot in §5.12.7; tick-loop pseudocode hosting either path in §6.4.

## 6.7 Tunable parameter sheet

Every constitution §4 parameter plus every load-bearing tunable introduced by §5.1–§5.8 and §5.10–§5.14 with a fixed default (economy/recipe rates are §5.9-owned — see the closing note). Names verbatim (§4 / owning section). "Symptom low ‖ high" = observable failure below/above the valid range; single symptom where the failure is symmetric. All defaults tagged; ranges for [S]/[I] values are the falsification envelope.

### 6.7.1 Core / scheduler / substrate

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| TICK_HZ | 60 [I: observed cadence, D7] | 30–120 | sim step rate; all per-tick probabilities calibrated to it | visible stepping, timings double ‖ CPU budget halves, catch-up dilation constant |
| CATCHUP_MAX | 2 [per D7] | 1–4 | sim ticks honored per frame before debt drop | permanent slow-mo on minor hiccups ‖ death-spiral risk returns |
| FRAME_CLAMP_MS | 50 [S §5.1.6] | 20–100 | max frame delta fed to accumulator | dilation on every hiccup ‖ post-tab-switch fast-forward lurch |
| CHUNK | 64 [S, D1] | 32–128 | job granularity, sleep granularity, dirty-rect size | scheduling/metadata overhead ‖ coarse sleep — one grain keeps 16k cells awake |
| MAX_MOVE | 8 [S, D3] | 4–31 (≤ CHUNK/2) | per-tick influence radius; halo width (D4/D5) | slow terminal fall, sluggish liquids ‖ halo cost up; >CHUNK/2 breaks phase isolation (races) |
| N_WORKERS | clamp(hardwareConcurrency−2, 1, 8) [S; hc−2 anchor V: demo bundle] | 1–16 | D4/D5 parallelism | sweep exceeds budget at WORLD_BIG ‖ queue contention, barrier overhead dominates |
| PARTICLE_CAP | 16384 [S, D9] | 4k–64k | freefall/ejecta/rain particle budget; overflow spawns as cells | storms/explosions truncate to cell-rain (chunk wakes) ‖ memory + S3 cost creep |

### 6.7.2 Movement (§5.3)

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| GRAVITY | 0.06 cells/tick² [V: demo bundle] | fixed (adopted) | fall acceleration (grid vel counter + D9 particles) | — (deviating from [V] changes game feel; retune only with RAIN_VMAX/launcher aim) |
| UPFLOW | −0.36 cells/tick [V: demo bundle] | fixed (adopted) | gas rise speed; P_RISE_GAS derives from it | — |
| RHO_SCALE | 2000 [S, §3] | 500–8000 | density→swap-probability slope | instant unnatural sorting, shaker trivializes ‖ gold won't sink, separation stalls |
| DISPERSION_WATER | 5 [S, §4] | 1–12 | liquid lateral raycast budget | syrupy water, terraced pools ‖ sheet-flash flattening, halo bound stress (≤ MAX_MOVE) |
| DISPERSION_OIL | 3 [S, §4] | 1–8 | as above, oil | — as water, scaled |
| DISPERSION_LAVA | 1 [S, §4] | 1–3 | lava creep | lava freezes in place visually ‖ lava flows like water — reads wrong |
| DISPERSION_GAS | 4 [S §5.3.5] | 2–8 | ceiling-crawl CAP — the per-material `disp` column (§6.2.1: STEAM 4, SMOKE 3, CLOUD 2, FIRE 2) is authoritative; this constant only caps it | gas pockets never find escapes ‖ gas teleports along ceilings |
| REPOSE_SAND | 2 [S, §4] | 1–4 | stable step height (rise:run) | flat cones ‖ sheer unnatural columns |
| REPOSE_WET_SAND | 8 [S, §4] | 4–12 | sandcastle cliffs | wet sand slumps like dry ‖ 1-px towers stand |
| REPOSE_GRAVEL | 1 [S, §4] | 1–2 | loose 45° piles | — ‖ gravel stacks like sand |
| VEL_DRAG_LIQUID | 1 [S §5.3.2] | 0–2 | vel clamp entering liquid | powder punches through ponds, no splash-drift ‖ powder hangs at surface |
| IMPACT_LIQUEFY_VEL | 2 [S §5.3.2] | 1–4 | min landing speed to fluidize supports | walking powder churns constantly ‖ cemented piles, no craters |
| WISP_DRIFT_P | 0.5 [S §5.3.3] | 0.2–0.8 | snow/spore lateral drift per fall step | column-fall snow (sand-like) ‖ snow never lands where aimed |
| P_RISE_GAS | 0.36 [I: = \|UPFLOW\|] | derived | per-tick gas rise probability | tracks UPFLOW |
| P_GAS_LIFE | 1/120 ≈ 0.0083 [I: 15/(CONDENSE_TRAPPED_S×TICK_HZ)] | derived | trapped-gas life decay | tracks CONDENSE_TRAPPED_S |

### 6.7.3 Water cycle (§5.4)

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| P_EVAP_BASE | 0.002/tick [S, §4] | 1e-4–1e-2 | surface evap at 300 K dry air | stagnant climate, rain never returns ‖ ponds vanish in minutes |
| EVAP_T_DOUBLE | 16 K [S §5.4.2] | 8–32 | evap rate doubling interval | lava-side ponds evaporate no faster ‖ warm ponds flash-dry |
| EVAP_SOIL_MULT | 0.25 [S §5.4.2] | 0.05–1 | soil-drying rate vs open water | beaches damp for hours ‖ damp line gone in seconds |
| HUMIDITY_MAX | 255 u [§4, fixed by u8] | fixed | coarse vapor ceiling | — (storage-width constant) |
| CONDENSE_DEW | 0.8 [S, §4] | 0.5–0.95 | dew threshold fraction of saturation | caves drip constantly ‖ underground return path never fires |
| CLOUD_SPAWN | 192 u [S, §4] | 128–240 | nucleation threshold | permanent overcast ‖ rain never forms |
| RAIN_DENSITY | 6 [S, §4] | 2–16 | CLOUD cells per coarse cell to precipitate | drizzle from wisps ‖ decks grow forever, no rain |
| RAIN_PERIOD | 4 ticks [S §5.4.5] | 1–16 | drop cadence per saturated coarse cell | cloudburst dumps deck <1 s ‖ deck never drains |
| RAIN_VMAX | 3.0 cells/tick [S §5.4.5] | 1–8 | raindrop terminal velocity | rain slower than falling sand ‖ drops tunnel-risk toward MAX_MOVE |
| LAPSE | 0.5 K / 8 cells [S, §4] | 0.1–2 | altitude cooling; sets snow line ≈ 416 cells [I] | no snow anywhere ‖ snow at pond level |
| SAT_CAP | 16 u [S, §4] | fixed (= 2^aux_bits: aux 0–15 + the WET_SAND matId flip as the 16th unit, §5.4.1) | moisture per porous cell = 1 water cell | — (encoding constant, §5.4.1) |
| WICK_QUANTUM | 4 u [S, §4] | 1–8 | moisture moved per capillary transfer | percolation crawls ‖ soil moisture teleports |
| WICK_UP_MIN | 12 u [S §5.4.6] | 8–15 | saturation floor for capillary rise | whole beach saturates above waterline ‖ no damp fringe |
| P_WICK_UP | 0.25 [S §5.4.6] | 0.05–0.5 | capillary rise gate | no visible damp line ‖ fringe grows unboundedly |
| P_DRIP | 0.05/tick [S §5.4.6] | 0.01–0.25 | saturated-ceiling re-emission gate | stalactite-timescale drip ‖ shower through every roof |
| DRIP_GATHER | 4 cells [S §5.4.6] | 1–8 (≤ MAX_MOVE) | gather column for 16 u drip | low-satCap soils never percolate ‖ D4 halo bound at risk |
| HUMID_DIFF | 0.05/pass [S §5.4.4] | 0.01–0.2 | coarse vapor diffusion | dry canyon beside lake for minutes ‖ sealed caves reach outdoor humidity in seconds |
| HUMID_BUOY | 2.0 [S §5.4.4] | 1–4 | upward vapor bias | clouds nucleate at pond level ‖ all vapor pinned at world top |
| CLOUD_BASE | 16 cells [S §5.4.3] | 0–64 | min height above skyline for CLOUD product | ground fog over every pond ‖ clouds only at world ceiling |
| DESPAWN_WATER_S | 45 s [V: official wiki] | fixed (parity mode) | unsettled-water sink; T2: off/redirected (§4) | — (ledgered either way, D11) |
| CONDENSE_TRAPPED_S | 30 s [V: official wiki] | fixed | trapped steam → rain latency | — |
| TABLE_EQ_RATE | 1 cell/component/tick [S §5.4.7] | 1–8 | water-table leveling speed (medium tier) | stair-stepped pools persist >2 s ‖ audible snap-flat |
| PRESSURE_ITERS | 12 [S §5.4.7] | 4–40 | Gauss–Seidel depth (expensive tier) | artesian fountains oscillate ‖ solve >0.5 ms |

### 6.7.4 Heat / combustion (§5.6)

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| AMBIENT_RELAX | 0.05/tick [S, §4] | 0.01–0.2 | cell↔ambient coupling rate | cells ignore climate, fronts stall ‖ per-cell temp = ambient, no local hotspots |
| HEAT_SUBSTEP | 4 ticks [S, §4] | 1–8 | coarse pass cadence (ambient + climate) | cost ×4 ‖ laggy thermal/humidity response; CFL margin shrinks (§5.6.2) |
| AMBIENT_DIFF | 0.15 [S §5.6.2] | 0.05–0.24 (CFL < 0.25) | coarse diffusion coefficient | caverns warm over minutes ‖ checkerboard oscillation (instability) |
| BASELINE_PULL | 0.01/substep [S §5.6.2] | 0.002–0.05 | pull toward biome/lapse baseline (τ ≈ 6.7 s [I]) | burn sites stay hot for minutes ‖ heated rooms revert in <10 s |
| WAKE_GRAD_K | 64 K [S §5.6.2] | 16–128 | thermal wake threshold at sleep seams | idle map churns awake thermally ‖ lava fails to melt ice one chunk away |
| GEOTHERM_LAPSE | 1.0 K/coarse row [S §5.6.2] | 0.25–4 | warming with depth | deep rock inert ‖ bedrock ambient ignites wood |
| LATENT_STALL_BAND | 16 K [S §5.6.5] | 8–64 | energy gate around phase points | melt/freeze flicker returns ‖ Stefan fronts stall permanently |
| LATENT_ICE / LATENT_BOIL | 80 / 240 cell-K [S §5.6.5] | 40–160 / 80–540 | latent heat magnitudes | phase fronts race (no self-limiting) ‖ ice sheets effectively unmeltable |
| FIRE_TEMP_K | 1200 K [S §5.6.4] | 900–1600 | flame pin temp | fires can't ignite coal ‖ campfires vitrify sand (>1873 K) |
| LAVA_TEMP_K | 1500 K [S §5.6.4] | 1473–2000 | lava pin temp (≥ smelt 1473 K) | ore in lava never smelts ‖ lava vitrifies everything it touches |
| SCORIA_K | 976 K (u8 122) [S §6.2.2, single source] | 800–1100 | lava freeze threshold (LAVA_PINNED=false); remelt at 1072 K (§6.2.2 SCORIA hot row — deliberate hysteresis) | lava lakes self-freeze at baseline ‖ water contact never crusts lava |
| FIRE_HEAT_STEP | 64 K/tick [S §5.6.6] | 16–128 | flame contact heating | fires die before spreading (< 2 cells/s) ‖ explosive spread (> 30 cells/s) |
| O2_STARVE_TICKS | 8 [S §5.6.6] | 4–30 | smothered-ember cooldown | buried fires extinguish instantly ‖ sealed embers survive minutes |
| TEMP_SNAP_TICKS | 600 [S §5.6.8] | 120–3600 | sleep duration after which cell temps snap to ambient on wake | stale hotspots resurrect after long sleeps ‖ short naps erase local temps |
| SMELT_GOLD_P | 0.25 [S §5.6.7; anchor V: shaker 25%] | 0.1–0.5 | in-world ore→gold split | economy starves ‖ lava dumping outyields machines |

### 6.7.5 Automation (§5.8)

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| CONVEYOR_SPEED | 0.05 cells/tick [V: demo bundle] | fixed (adopted) | belt carry rate (1 cell / 20 ticks) | — |
| CONVEYOR_SPEED_MK2 | 0.1 [S §5.8.2] | 0.075–0.2 | Mk2 belt | upgrade imperceptible ‖ Mk1 obsolete instantly |
| SURFACE_SPEED_SHAKER | 0.005 cells/tick [V: demo bundle] | fixed (adopted) | shaker/filter dwell (≈10 s across surface) | — |
| GOLD_P | 0.25 [V: official wiki] | fixed (adopted) | shaker WET_SAND → +GOLD_DUST chance | — (economy calibration anchor, §5.9) |
| BELT_STACK_H | 8 [S §5.8.3] | 4–16 | rideable stack height (game cap 100 [V]) | tall piles shear visibly ‖ belt shoves whole silos (cost) |
| R_PUMP | 8 cells/s [I: demo 2×2 @ 2 Hz] | 4–32 | pump intake rate | pumps feel broken ‖ ponds vanish in seconds |
| R_VENT | 8 cells/s [I: demo] | 4–32 | vent emission cap (demand-driven) | tracks R_PUMP |
| PIPE_BUF | 64 quanta [S §5.8.4] | 16–256 | network FIFO capacity | constant backpressure sputter ‖ huge invisible water stores (closure still holds, D11) |
| SNAP_GRID | 4 cells [V: demo bundle snapGridCellSize] | fixed (adopted) | build lattice / machine claim alignment | — |
| PLANTER_GROW_S | 30 s [S §5.8.2] | 10–120 | planter seed→flower time | flower spam ‖ planter feels dead |
| PRESS_MIN_DROP | 25 cells [V: official wiki; blocks→cells reading I] | fixed (adopted) | press conversion drop height | — |
| PRESS_MIN_V | 1.7 cells/tick [I: √(2·GRAVITY·PRESS_MIN_DROP)] | derived | anvil impact-speed threshold | tracks PRESS_MIN_DROP |
| F_AGIT | 0.25 [S §5.8.5] | 0.05–0.5 | shaker bed agitation probability | separation stalls ‖ bed boils |
| SHAKE_DEPTH | 4 cells [S §5.8.5] | 2–8 | agitated depth above shaker surface | thin sorting layer ‖ whole hopper churns |
| SMELT_PERIOD | 60 ticks [S §5.9.3] | 15–300 | smelter batch cadence | instant compression ‖ late-game bottleneck |
| FLUX_GROW_S | 30 s/crystal [S §5.9.3] | 10–120 | Flux Emanator growth | fluxite trivial ‖ upgrades unreachable |
| TURBINE_RATE | 2 STEAM cells/s [S §5.8.2] | 1–8 | turbine steam intake | power starves ‖ steam trivially valuable |
| ENERGY_PER_STEAM | 1 [S §5.8.2] | fixed [S] | energy per STEAM cell | — |
| BATTERY_CAP | 16 energy/tile [V: official wiki] | fixed (adopted) | battery storage | — |
| MACHINE_DRAW | per-type table (§5.8.2) [S] | per type | consumer demand read by §5.8.8 powerTick | brownouts never occur ‖ everything browns out |
| DRONE_SPEED | 30 cells/s [S §5.8.2] | 10–60 | drone flight speed | hauling irrelevant ‖ teleport feel |
| DRONE_CAP | 64 cells [S §5.8.2] | 16–256 | drone buffer | constant shuttling ‖ one trip empties a mine |

### 6.7.6 Performance / sleep / render

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| SLEEP_TICKS | 4 [S, §4] | 2–30 | quiet ticks before chunk sleeps | sleep/wake thrash at settling edges ‖ settled world keeps burning budget |
| WAKE_MARGIN | 1 cell [I §5.3.6c] | 1–2 | cross-chunk wake band on edge writes | piles freeze at chunk borders (missed wake) ‖ wake cascades widen |
| AUDIT_EVERY | 3600 ticks [S §5.4.10] | 600–36000 | full closure-scan cadence | overhead ‖ leak localization latency (no gameplay effect) |
| VIEW_MARGIN | 1 chunk [S §5.11.2] | 1–2 | upload cull border | pop-in at screen edges ‖ wasted uploads |
| UPLOAD_COALESCE | 0.3 [S §5.11.2] | 0.15–0.5 | dirty-fraction threshold: per-chunk vs span upload | call-count overhead at high churn ‖ over-upload of clean cells |
| LIGHT_ITERS / LIGHT_PERIOD | 4 / 4 [S §5.11.7] | 2–8 / 1–8 | light bleed distance / refresh cadence | hard-edged dark caves ‖ light lags flame movement |
| JITTER_AMP | 0.06 [S §5.11.4] | 0.02–0.12 | positional grain luminance | flat plastic look ‖ noise on smooth stone |
| MINIMAP_HZ | 10 [S §5.11.8] | 2–30 | minimap redraw cap | visible minimap lag on floods ‖ wasted Canvas2D time |
| ISLAND_BUDGET / ISLAND_MS | 8192 cells / 0.5 ms [S §5.7] | 2048–65536 / 0.2–2 | unsupported-region flood-fill caps | large overhangs never detach ‖ tick spikes on demolition |
| BODY_MAX_CELLS / BODY_CAP | 4096 / 64 [S §5.7] | 1024–16384 / 16–256 | rigid-body size/count ceilings (overflow → crumble) | everything crumbles ‖ physics cost unbounded |
| REBAKE_MS | 1.0 ms/tick [S §5.7] | 0.5–3 | settled-body reinsertion budget | bodies queue frozen mid-air ‖ tick spikes |
| REWIND_STRIDE_TICKS / REWIND_SLOTS | 60 / 10 [S §5.14.5] | 30–120 / 5–30 | T1 rewind ring: snapshot stride × slots (10 s window) | rewind too coarse to help ‖ memory (≤24 MB worst) |

### 6.7.7 Persistence (§5.13)

| parameter | default | range | effect | symptom low ‖ high |
|---|---|---|---|---|
| FORMAT_VERSION | 1 [S §5.13.5] | append-only | chunk/world schema key; migration registry entry point | — (never reuse a number) |
| AUTOSAVE_PERIOD_S | 30 s [S §5.13.4] | 10–120 | incremental autosave cadence | I/O churn ‖ larger crash-loss window |
| AUTOSAVE_MAX_DEFER_S | 120 s [S §5.13.4] | 60–600 | forced flush for never-sleeping dirty chunks | active-factory chunks saved every period (jank risk) ‖ crash loses minutes of churn |
| SPARSE_CUTOFF | 680 entries [I: 2048/3 arithmetic, §5.13] | fixed by encoding | sparse↔dense aux/life plane switch | — (storage optimum, not gameplay) |

Not repeated here: material-table columns (density, κ, BURN_P, ignition points — §6.2 owns), reaction rates (§6.3 owns), water-cycle transition rates already tabled in §6.5.2, worldgen noise constants (§5.10), economy/recipe rates (§5.9).

## 6.8 Fidelity tier matrix

Rows = subsystems; columns = cheap / medium / expensive. Each cell: what is implemented — and its cost at the reference envelope (WORLD_BIG 4096×2304, ≤10% chunks awake, 8 workers, per tick unless noted; all costs [S: class-estimate ranges derived from §6 anchors, re-measured at M1 (§6.9, under the §6.10 harness)]). Tiers are cumulative left→right. Water row = §5.4.11 verbatim summary; threading row = D4/D5. Derivative mapping (per-target assignments: §7's table): T1 = movement/heat/reactions/terrain at expensive, water medium; T2 = water/heat expensive, automation off (scripted boundary ops only, §7); T3 = automation expensive, water/terrain cheap (constitution §8).

| subsystem | cheap | medium | expensive |
|---|---|---|---|
| movement (§5.3) | classic falling-sand: fall/diagonal/lateral, density swaps (P_swap), gases in-sweep; no momentum, no flowDir field — 1.5–3 ms [S: fewer branches but poorer sleep (surface shimmer keeps liquid chunks awake)] | + vel momentum counter, impact liquefaction, persistent flowDir field + dispersion raycast, wisp drift, repose table — 1.5–4 ms [S] (adds ops but restores sleep: net ≈ wash) | + D9 particle ballistics for splashes/ejecta/knockback, per-material drag caps, liquid surface-tension nudge [S] — +0.1–0.5 ms |
| water cycle (§5.4.11) | boil→steam, trapped-condense rain (30 s [V]), latent counters + hysteresis, parity wet-sand rule + ledger, 45 s despawn sink, pump/vent buffers — 0.1–0.3 ms | + HUMID field, ambient/soil evap, dew, CLOUD nucleation + RAIN_DENSITY precipitation (D9 drops), snow branch + compaction, conserving absorb/wick/drip, per-column water table, OCEAN counter, sleeping-chunk climate, closed-mass mode — +0.3–0.7 ms | + coarse pressure solve (artesian, drawdown), wind advection, in-flight freeze/melt, fetch multiplier, per-tick closure assert — +0.5–1.5 ms |
| heat (§5.6) | no temperature field: [V] thermal behaviors as contact reactions only (water+lava→steam, flamethrower burns…) — ≈0 ms (rides reaction table; game-faithful [I: how the shipped game reads]) | D8 hybrid: per-cell u8 temp + coarse ambient (diffusion on HEAT_SUBSTEP, lapse/biome baseline), relax piggybacked on sweep, latent aux counters, combustion with O2 surrogate, pinned sources — <0.5 ms total | + energy-conserving latent debits vs ambient at full strength, LAVA_PINNED=false finite-heat lava (SCORIA cycle), per-material heat capacity column [S] — +0.1–0.3 ms |
| reactions (§5.5) | hardwired [V] rule subset (wet sand, seed, snow trio, lava/steam, residue burn) as inline branches — ≈0.1 ms | full data-driven compiled table (JSON → per-material neighbor-keyed flat arrays, D13), catalyst/absent tests, deterministic role resolution, hot-reload — 0.1–0.4 ms [S: gather + probe per awake non-AIR visit] | + dissolved-cargo chemistry via aux, growth systems (fungus/planter chains), N-ary staged reactions [S] — +0.1–0.3 ms |
| terrain / rigid (§5.7) | destructible terrain, unsupported regions crumble to powder (Tier A); no bodies — ≤0.5 ms (ISLAND_MS cap) | + anchored-island detection with budget/fail-safe, coherent chunk-fall as clustered powder with shared vel [S] — ≤1 ms | marching squares → Douglas-Peucker → convex pieces → Box2D-lite bodies (BODY_CAP 64), settle + rebake to grid — ≤1.5 ms budgeted (ISLAND_MS + REBAKE_MS), Noita-pattern [V: Noita GDC] |
| automation (§5.8) | open-surface machines only: belts, shaker, splitter/dropper geometry, launcher, collector — 0.05–0.2 ms | + ported machines (pump/pipe/vent networks with FIFO + contamination), filters, planter, press, sensors/logic gates — 0.1–0.5 ms | + power nets (battery/turbine/energy), drones (mobile ports), smelter/thermal machines coupled to §5.6 heat, recipe research gating (§5.9) — +0.2–0.8 ms |
| lighting / render (§5.11) | Canvas2D per-chunk ImageData + putImageData dirty rects, flat palette, no lighting — 0.5–5 ms render-thread (viewport-culled) | WebGL2 R32UI grid texture + palette/variant decode + positional jitter + emissive + coarse propagated light (LIGHT_ITERS Jacobi) — 1–4 ms render-thread | + MRT bloom, fluid surface shading, LOD summary texture for zoom-out, minimap service — +0.5–2 ms render-thread (GTX-960 floor [V: Steam page]) |
| persistence (§5.13) | D15 core: per-chunk plane-split RLE matId, sparse aux/life, temp dropped (rebuilt from ambient), variant regenerated; save/load whole world at once — ~50–200 ms per save [S], amortized 0 | + incremental autosave (asleep-first, AUTOSAVE_PERIOD_S), version-byte migrations, particle/entity/ledger persistence, IndexedDB async — <0.1 ms/tick amortized | + full-tier planes (temp/vel stored), rewind ring buffer, deterministic replay logs (input stream + SEED), gzip file level — +0.1–0.3 ms/tick amortized |
| threading (§5.12) | single thread, no workers: whole-world sweep — 24–63 ms/tick at this envelope [I: 943k visits at 15–40 M/s] — **not realtime at WORLD_BIG**; fine for WORLD_MED ≤25% moving (§6) | D5 stripes (no COOP/COEP): postMessage halos/migrants, 30 Hz seams, manager-serialized tail — sim 3–8 ms + 0.5–2 ms messaging/copy overhead [S] | D4: SAB + Atomics work-queue, 4-phase checkerboard, zero-copy render reads — sim 2–6 ms, no per-tick copies; bitwise-deterministic across worker counts (D6) |

What visibly improves at each step up:

| subsystem | cheap → medium | medium → expensive |
|---|---|---|
| movement | craters and landslide chains; coherent streams instead of instantly-flat sheets; standing pools stop shimmering (and chunks actually sleep); snow drifts | splashes, debris arcs, blast ejecta with real trajectories; liquids read distinct (drag differentiates powder entering water vs oil) |
| water cycle | weather exists: evaporated water returns as rain; caves drip; beaches wick; ponds freeze over; droughts end; T2 closure holds | aquifers behave like aquifers: wells draw down and recover, sealed basins pressurize, springs at slope toes; weather gains direction (wind) |
| heat | melt/freeze/boil fronts move at watchable speeds; distance-to-lava matters; fires spread and smother; biome/altitude climate | big thermal masses self-limit (Stefan stalls); lava is finite and freezes to scoria — the [V] scoria→cinder→remelt loop gets a temperature basis |
| reactions | modders/designers add rules without engine edits; catalysts and inhibitors; deterministic product placement (no sweep-direction flicker) | solutes and staged chemistry: contaminated water, brews, growth chains — T1's alchemy depth |
| terrain/rigid | undermined cliffs collapse as coherent masses rather than instant sand | cut-loose slabs tumble, wedge, and bridge — Noita-class demolition reads; settled wreckage rejoins the CA and burns/melts normally |
| automation | closed-loop factories: pump→pipe→vent, filters sort, presses and planters run, sensors gate machines | power as a resource layer; drones remove player busywork; heat-coupled machinery (turbines eat steam the water cycle produced) |
| lighting/render | 60 fps at WORLD_BIG viewports; per-material glow; caves darken with soft light bleed; temperature-driven lava glow | zoomed-out live overview of the whole factory (LOD); bloom sells emissives; fluid surfaces read as liquid, not colored sand |
| persistence | saves stop janking (incremental, async); old saves survive schema changes | crash-proof rewind; shareable deterministic replays — also the debugging tool the closure audit bisects with (§6.10) |
| threading | WORLD_BIG becomes playable at all; degraded no-COOP/COEP hosting still works (D5) | full 60 Hz headroom with zero-copy rendering; determinism across core counts — same save, same world, any machine (D6) |

Cross-tier rule [S: design constraint]: tiers vary *cost and visible richness*, never invariants — mass closure (D11), determinism (D6), MAX_MOVE clamp (D3), and the §6.5 state-machine edge semantics hold at every tier; a cheap-tier world loaded into an expensive-tier build must only *gain* behavior, never break saves (D15 migration covers the added planes).

## 6.9 Build order

Ten milestones, strictly ordered. Rule 1: M1 is a running powder sim. Rule 2: the water cycle (M6) lands only after the chunk scheduler (M4) — the cycle's coarse humidity field, evaporation scans, and cloud layer are per-chunk constructs (D8, D11); building them against an unchunked grid produces throwaway code. Every milestone ends with its acceptance test wired into the harness (§6.10) and left running in CI; tests are cumulative — M7's suite runs M1–M6's tests first.

All acceptance-test numbers `[S]` unless tagged otherwise; seeds are arbitrary fixed values and any change to them invalidates recorded golden hashes.

| M | Scope | Definition of done (one sentence) |
|---|---|---|
| M1 | Powder, single thread | WORLD_MED-capable grid (D1, D2 bitfield) runs SAND/GRAVEL/GOLD_DUST/DIRT under the D3 parity sweep with repose (REPOSE_*) and renders via Canvas2D putImageData. |
| M2 | Liquids, gases, density | WATER/OIL/LAVA disperse laterally (DISPERSION_*), STEAM/SMOKE rise (UPFLOW), and the stochastic density swap (RHO_SCALE) stratifies mixed columns. |
| M3 | Heat + reaction table | Per-cell `temp` + 8×8 ambient field (D8) drive phase changes, and ALL transforms route through the data-driven reaction table (D13) hot-loaded from the JSON block. |
| M4 | Chunk scheduler | 64×64 chunks (CHUNK) with dirty rects, sleep after SLEEP_TICKS quiet, neighbor-wake on writes within MAX_MOVE of a border, exposed via `chunkStates()`. |
| M5 | Workers + determinism hash | D4 checkerboard over SAB+Atomics (D5 stripe fallback behind the same interface) produces bitwise-identical `hash()` across worker counts (D6). |
| M6 | Water cycle + mass ledger | Full §5.4 state machine (WATER↔STEAM↔CLOUD↔RAIN↔SNOW↔ICE + MOIST/HUMID/AQUIFER/OCEAN) closes the D11 ledger exactly in a sealed box. |
| M7 | Terrain, islands, rigid bodies | Destructible terrain with connectivity islands: unsupported regions detach and fall (tiered rigid bodies per §5.7; particle-crumble tier is the floor). |
| M8 | Machines + pixel↔item | MACHINE band (D10) footprints, ports, intake/output duality, and the shaker/press/filter set of §5.8 run with ledgered separation. |
| M9 | Worldgen + persistence | `gen(x,y,SEED)` (D14) fills chunks on demand and D15 save/load round-trips byte-exactly through `hash()`. |
| M10 | Progression + harness + perf gates | Research tree/economy (§5.9) functional, harness invariant suite (§6.10) complete, and both perf gates pass on the reference machine. |

Acceptance tests (machine-checkable; run under §6.10 harness, `window.__eng` API):

```js
// M1 — pile conservation + settling + repose
init(0xC0FFEE, 256, 256);            // BEDROCK floor row, else AIR
fillRect(96, 0, 64, 64, SAND);       // 4096 cells via setCell
tick(600);
assert(counts().byMat[SAND] === 4096);                 // no creation/loss
tick(10);
assert(counts().movedThisTick === 0);                  // fully settled by t=610
assert(pileMaxHeight() / pileHalfWidth() <= 1/REPOSE_SAND + 0.25); // slope obeys repose ±tolerance
```

```js
// M2 — communicating vessels + density stratification
init(0xBEEF01, 256, 128);  buildUTube();               // two 40-wide arms, 20-wide throat
pour(WATER, leftArmTop, 2000);
tick(2000);
assert(Math.abs(surfaceY(leftArm) - surfaceY(rightArm)) <= 2);   // levels within 2 rows
drop(GOLD_DUST, 50); drop(SAND, 50);                    // into left arm
tick(3000);
assert(meanY(GOLD_DUST) > meanY(SAND));                 // gold below sand (ρ 19300 vs 1600)
assert(counts().byMat[WATER] === 2000);
```

```js
// M3 — melt/boil conservation + hot-reload
init(0xF00D02, 128, 128);  // sealed BEDROCK box
fillRect(48, 48, 32, 32, ICE);                          // 1024 ICE at temp≈260K
setAmbient(400);                                        // Kelvin, whole box
tick(5000);
assert(counts().byMat[ICE] === 0);
assert(counts().byMat[WATER] + counts().byMat[STEAM] === 1024);  // 1:1 phase transforms
reloadReactions({waterBoilK: 9999});                    // hot-swap table (D13)
tick(2000);
assert(counts().byMat[STEAM] === deltaOnlyFromCondensation());   // no new boiling
```

```js
// M4 — global sleep + minimal wake
init(0xC0FFEE, 1024, 576); loadSettledWorld();          // M1 output, pre-settled
tick(SLEEP_TICKS + 116);                                 // SLEEP_TICKS quiet + settling headroom
assert(chunkStates().filter(c => c.awake).length === 0); // whole world asleep
setCell(512, 300, AIR);                                  // undermine one cell
tick(1);
assert(chunkStates().filter(c => c.awake).length <= 4);  // only the touched neighborhood wakes
```

```js
// M5 — worker-count invariance (D6)
const hashes = [];
for (const wc of [1, 2, 4, 8]) {
  init(12345, 1024, 576, {workers: wc}); genTestWorld();
  tick(10000);
  hashes.push(hash());
}
assert(new Set(hashes).size === 1);                      // bitwise identical
```

```js
// M6 — sealed-box water closure (D11)
init(0xAA00A5, 512, 512);  // sealed box, heated floor strip at 400K, cold ceiling band
pour(WATER, mid, 5000);
for (let i = 0; i < 20; i++) {
  tick(5000);                                            // 100k ticks total
  assert(ledger().water.closureSixteenths === 5000 * 16); // exact, every audit (SAT_CAP=16 units/cell)
}
```

```js
// M7 — no floating islands
init(0x7E4401, 512, 512); buildStoneShelf();             // 96×8 STONE shelf on two pillars
explodeAt(pillarLeft); explodeAt(pillarRight);
tick(60);
assert(floatingComponents(STONE, minSize: 4).length === 0); // all unsupported rock detached & landed
assert(ledger().stone.created - ledger().stone.destroyed === 0 || crumbleLedgered());
```

```js
// M8 — shaker throughput + conservation (§5.8; 25% gold chance [V: official wiki])
init(0x5A4E08, 384, 256); placeShakerLine(n: 20); feedBelt(WET_SAND, everyN: 10);  // 20 shakers × 1 input/200 ticks (§5.8.5 conveyance limit) = feed rate
tick(40000);                                             // 4000 WET_SAND consumed (0.1/tick aggregate)
const out = counts().machineOutputs;
assert(out[SLAG] === 4000);                              // 1:1 residue
assert(out[GOLD_DUST] >= 890 && out[GOLD_DUST] <= 1110); // binomial(4000,.25): 1000±4σ (σ≈27.4)
assert(pixelsIn() === pixelsOut() + bufferedItems());    // D10 duality closes
```

```js
// M9 — worldgen determinism + save round-trip
init(777, 1024, 576, {worldgen: true});
assert(hash() === GOLDEN_HASH_777);                      // recorded once, frozen
tick(1000);
const h1 = hash(), blob = save();
init(777, 1024, 576); load(blob);
assert(hash() === h1);                                   // byte-exact restore (D15)
```

```js
// M10 — perf gates (reference machine of §5.12; numbers [S], falsified by M1/M5 profiling)
init(999, 1024, 576, {workers: 1}); genFloodScenario(0.25);  // ≤25% cells moving
assert(medianTickMs(1000) <= GATE_MED_TICK_MS);              // 12 ms → 60 Hz w/ render headroom
init(999, 4096, 2304, {workers: 8}); genSparseScenario(0.10); // ≤10% chunks awake
assert(medianTickMs(1000) <= GATE_BIG_TICK_MS);              // 8 ms
assert(researchUnlockPath().length >= 10);                    // §5.9 tree traversable
```

`GATE_MED_TICK_MS = 12` `[S: range 8–16; falsified if M1 measured cell-visit rate (§5.12) puts 147k moving cells above 12 ms]`, `GATE_BIG_TICK_MS = 8` `[S: range 4–16; consistent with §5.12's 1.5–4 ms estimate ×2 safety]`, `GOLDEN_HASH_777` recorded at M9 sign-off and never regenerated silently.

Dependency notes: M5 before M6 because the ledger merge is per-worker (D11) and designing it single-threaded then retrofitting merge is rework. M7 before M8 because machines sit on terrain that must already handle undermining. M9 after M8 because save format must cover machine buffers on first freeze (D15 version byte starts at the full schema, avoiding an immediate migration).

## 6.10 Headless test harness spec

Primary driver: **Playwright headless Chromium**. One-line justification: the deliverable is a single HTML file whose D4 path (SAB + Atomics + workers) exists only under real COOP/COEP browser conditions, which Node cannot exercise. Secondary driver: Node — a build script slices the engine `<script>` blocks out of the HTML (they contain no DOM references below the render layer by construction, enforced by this very extraction compiling) and runs M1–M3-era logic tests at ~10× iteration speed. Playwright serves the file from a local server that sets `Cross-Origin-Opener-Policy: same-origin` + `Cross-Origin-Embedder-Policy: require-corp` for the D4 path, and omits them to force the D5 fallback path — both configurations run the full suite.

### Engine test surface

The HTML file exposes exactly one global when `?harness=1`:

```js
window.__eng = {
  init(seed, w, h, opts?),   // opts: {workers: int, tier: 'cheap'|'medium'|'expensive', worldgen: bool}
  tick(n),                   // run n full sim ticks synchronously (awaits worker barriers); returns actual ticks run
  hash(),                    // canonical state hash (below); only legal between ticks
  ledger(),                  // D11 counters: per-material {created, destroyed}, water closure sum, per-worker merged
  counts(),                  // {byMat: Uint32Array(256), movedThisTick, awakeChunks, particles, machineOutputs}
  setCell(x, y, wordOrMatId),// direct write; wakes chunk; ledgered as create+destroy
  getCell(x, y),
  chunkStates(),             // [{cx, cy, awake, sleepCounter, dirtyRect}]
  save(), load(blob),        // D15 blobs
  perf()                     // {medianTickMs, p95TickMs, perWorkerMs[]} over a ring buffer
};
```

Playwright calls it via `page.evaluate`; all returns are structured-clonable (typed arrays cross fine). `tick(n)` with n>600 yields to the event loop every 600 ticks to keep the driver connection alive `[S]`.

### Canonical state hash

FNV-1a 32-bit (`FNV_BASIS = 0x811C9DC5`, `FNV_PRIME = 0x01000193` `[V: FNV reference constants]`) — chosen over xxhash because it is 6 lines of allocation-free JS in a file with no dependencies, and hash speed is test-cadence, not tick-cadence. Byte stream, in this exact order, all integers little-endian:

```
u8   HASH_VERSION            // = 4 once M8 lands; 1 = grid+ledger (M5), 2 = +particles+coarse (M6/M7), 3 = +machines, 4 = +oceanU, machine state.phase, world-level humidity
u32  tick
u32  W, u32 H, u32 SEED
grid   : grid[i] as 4 bytes, i = 0 .. W*H-1 (row-major, D1)   // parity bit INCLUDED — see below
ledger : for matId 0..255: created as u32 lo, u32 hi; destroyed as u32 lo, u32 hi
         (Numbers are exact to 2^53; hi = floor(c / 2^32))
oceanU : u32 lo, u32 hi                                  // authoritative D11 water store (§5.4.8)
particles (v≥2): sorted ascending by tuple (f32bits(y), f32bits(x), cellWord, f32bits(vx), f32bits(vy));
         each: f32bits(x), f32bits(y), f32bits(vx), f32bits(vy), cellWord   // 20 bytes; sort kills
         insertion-order dependence across workers (D9 lists are per-worker)
coarse planes (v≥2): ambient — chunks in index order cy*ChunksX+cx, only chunks with allocated aux planes, prefixed by chunk index u32: f32bits ×64;
         humidity — one world-level pass over the FULL coarse extent, row-major, u8 each (the humid plane is world-level, §5.4.1 — never skipped for untouched chunks)
machines (v≥3): sorted by (originY, originX): typeId u8, x u16, y u16, w u8, h u8, f32bits(state.phase),
         then buf entries in the per-type declared slot order (catalog-owned slot→matId map, §5.8.2) as u32 — fixed length per type
```

**Parity handling — no masking.** The `parity` bit hashes as part of the cell word. Rationale: parity is a deterministic function of update history (a cell's parity equals `lastUpdatedTick & 1`), so two correct runs at the same tick count have identical parity planes; masking it would hide the exact bug class (double-update / missed-update) that determinism testing exists to catch. The alignment rule instead: `hash()` is only legal at a tick boundary (after the 4th D4 barrier / after the D5 seam merge), and hashes are only ever compared between runs **at equal `tick` values** — the `u32 tick` prefix makes accidental cross-phase comparison fail loudly rather than collide. A world loaded from save resumes at its saved tick counter (D15), so save/load comparisons align automatically. At the full persistence tier the parity plane round-trips via its stored bitplane (§5.13.1), which is what lets I7 hash it unmasked.

### Invariants

Each runs as a named Playwright test; sketches use the `__eng` surface.

**I1 — Mass conservation per material (ledger closure).** Sealed BEDROCK box, mixed churn (heater floor, cold ceiling, powder columns), no machines, no gameplay sinks (DESPAWN_WATER disabled in harness mode).

```js
init(0x11AA22, 512, 512); genSealedChurnBox();
const base = snapshotByMat();                     // counts + ledger at t=0
for (let k = 0; k < 10; k++) {
  tick(10000);
  for (let m = 0; m < 240; m++) {                 // all non-machine materials
    const L = ledger();
    assert(counts().byMat[m] + inFlight(m)        // particles + machine buffers + aux-bound (water: MOIST/HUMID sixteenths /16)
           === base.byMat[m] + L.created[m] - L.destroyed[m]);  // EXACT — all units integer (D11)
  }
}
```

Closure is exact-integer, never epsilon: cell counts, sixteenth-units, and ledger counters are all integers `[I: engineering necessity — float drift in a conservation audit is undetectable from real leaks]`.

**I2 (T-det) — Deterministic hash across runs and worker counts (D6).**

```js
const ref = runAndHash({seed: 12345, w: 1024, h: 576, ticks: 10000, workers: 1});
for (const wc of [0, 2, 4, 8])                            // 0 = workerless single path
  assert(runAndHash({...same, workers: wc}) === ref);     // D4 path: invariant across worker counts
const refD5 = runAndHash({...same, workers: 1, forceNoSAB: true});
for (const wc of [2, 4, 8])
  assert(runAndHash({...same, workers: wc, forceNoSAB: true}) === refD5);  // D5 path: invariant WITHIN the tier (D6: within each scheme)
assert(diffGrids(ref, refD5, {maskSeamBands: true}).length === 0);  // cross-tier: differences confined to D5 seam bands (§5.12.7); replays record the tier byte
assert(runAndHash({...same, workers: 1}) === ref);        // re-run: no wall-clock leakage
```

**I3 — No NaN/undefined.** The Uint32 grid cannot hold NaN by construction (D2); the exposure is the Float32 surfaces: ambient planes, particle x/y/vx/vy, and machine-rate accumulators.

```js
tick(50000);
for (const ch of chunkStates()) if (ch.aux)
  assert(ch.aux.ambient.every(Number.isFinite));
const P = particlesRaw();                          // SoA views
assert(P.x.every(Number.isFinite) && P.vy.every(Number.isFinite));
assert(!Object.values(perf()).some(v => v === undefined));
```

**I4 — Sleeping-chunk correctness (undermined column).** The canonical false-sleep bug: a settled sand column whose support lives in the *neighbor* chunk; removing the support must wake the sleeping chunk within `WAKE_K = 3` ticks `[S: range 1–8; 1 = same-tick wake via write-through-halo, 3 allows one propagation tick + sleep-counter reset; falsified by visible hanging columns]`.

```js
init(0x51EE93, 256, 256);
buildColumn(SAND, x: 63, yTop: 40, len: 80);       // column in chunk (0,*), base cell at x=63
buildSupport(STONE, x: 63, y: 120);                 // support directly under the column base (y=40..119)
tick(SLEEP_TICKS + 200); assert(chunkAt(0,1).awake === false);
setCell(63, 120, AIR);                              // undermine from the neighbor side's edit path
tick(WAKE_K);
assert(chunkAt(0,1).awake === true);                // column's chunk woke
tick(600);
assert(topOf(SAND, 63) > 40 + 70);                  // and the column actually fell
```

**I5 — Active-cell ceiling (flood plateau).** A dam-break flood must not keep the whole world awake after the front passes: awake-chunk fraction must plateau at ≤ `AWAKE_CHUNK_CEIL = 0.30` `[S: range 0.15–0.5; falsified upward if dispersion jitter keeps settled water chunks dirty — that is itself the bug this test exists to catch]`.

```js
init(0xDA80CE, 1024, 576); genDamBreak(waterCells: 60000);
tick(4000);                                         // front crosses the world
const frac = () => counts().awakeChunks / totalChunks();
tick(2000);
assert(frac() <= AWAKE_CHUNK_CEIL);
tick(4000);
assert(frac() <= 0.05);                             // and eventually near-total sleep [S: range 0.01–0.15]
```

**I6 — Throughput stability.** Shaker fed a constant mixed stream (WET_SAND + GRAVEL contaminant filtered upstream); output rate measured in windows of `THROUGHPUT_WINDOW = 4000` ticks over 40k ticks must have coefficient of variation ≤ `THROUGHPUT_CV_MAX = 0.15` `[S: range 0.05–0.3; dominated by the 25% gold binomial — SLAG line must sit near CV 0.02 at 400/window, GOLD line near binomial CV ≈ 0.087 at 100/window; 0.15 headroom catches jam/oscillation bugs, not noise]`.

```js
init(0x77AB1E, 384, 256); placeShakerLine(n: 20); feedBelt(mixed, everyN: 10);   // 20 × 1/200 ticks (§5.8.5)
tick(4000);                                         // warm-up, machines primed
const windows = [];
for (let k = 0; k < 10; k++) { const a = counts().machineOutputs[SLAG]; tick(THROUGHPUT_WINDOW);
                               windows.push(counts().machineOutputs[SLAG] - a); }
assert(cv(windows) <= THROUGHPUT_CV_MAX && windows.every(w => w > 0));   // no stall windows
```

**I7 — Save → load → hash round trip.**

```js
init(424242, 1024, 576, {worldgen: true}); tick(5000);
const h = hash(), blob = save();
init(424242, 1024, 576); load(blob);
assert(hash() === h);                               // byte-exact (D15: variant regenerated, so variant
                                                    // regeneration MUST be position-pure — this test enforces it)
tick(1000); const h2 = hash();
load(blob); tick(1000);
assert(hash() === h2);                              // and the restored world EVOLVES identically
```

Note on I7 × D15: the byte-exact asserts above run at the FULL tier — vel, temp, and parity planes stored and restored verbatim (§5.13.1/§5.13.2), fluid flowDir (bit 11) zeroed at save AND at load (§6.1) so both sides of the comparison see 0 there while flow re-establishes in one tick. Cheap tier drops temp/vel and restamps parity, so it instead runs §5.13.6's scoped variant: run both worlds to quiescence, then assert equality of `hash({maskTransient: true})` (temp, vel, parity masked — the ONLY masking the harness permits, cheap tier only).

**I8 — Seam cadence bounds (D5).** The two mitigation thresholds promised by §5.12.6 and §5.5.8, asserted at a virtual seam:

```js
init(0x5EA111, 1024, 576, {workers: 2, forceNoSAB: true});
const tSeam = fallTimeOfColumn(SAND, x: seamX), tInt = fallTimeOfColumn(SAND, x: seamX + 200);
assert(tSeam / tInt <= 1.1);                        // §5.12.6 vel-credit mitigation holds
buildDyeLine(SAND, WATER, across: seamX);           // vertical SAND|WATER interface
assert(Math.abs(seamBandReactionRate() / interiorReactionRate() - 0.5) <= 0.1);   // §5.5.8 half-rate artifact
```

§5.15's invariant handles map onto this suite: INV-MASS→I1 · INV-HASH→I2 (T-det) · INV-SEAL→I1's sealed-box census (§5.15 item 4 scene) · INV-SLEEP→I4/I5 · INV-BOUND→I3 · INV-PERF→M10 gates · INV-SAVE→I7.

Suite cadence `[S]`: I1–I5, I7 on every CI run; I6 and the 8-worker I2 nightly; T2's 10⁶-tick soak (§7) weekly.

## 6.11 Divergence list

Deliberate departures from the shipped game. Column 2 states what Sandustry does with evidence tag; column 3 is our design `[S]` throughout; column 4 the reason.

| # | Sandustry | Ours | Why |
|---|---|---|---|
| 1 | Demo: fixed hand-authored 1280×1280 world from 5 blueprint PNG layers, identical for all players, no seed; EA: hybrid random-tiles-fixed-connections `[V: demo bundle; mod tooling]` | Pure seeded `gen(x,y,SEED)` procgen (D14) | Reproducibility is load-bearing for the harness (§6.10 I2/I7 need seed→world purity); unbounded worlds for T2; no asset pipeline in a single-file deliverable. |
| 2 | SAB assumed present with **zero** Atomics and no `crossOriginIsolated` check; Electron relaunch flag as the crutch; full MessageChannel mesh + dedicated manager worker `[V: demo bundle; mod tooling]` | SAB-first with Atomics work-queue + phase barriers (D4); explicit feature-detect; D5 stripe/postMessage fallback | On the 2026 web, COOP/COEP headers are deployable on any static host, so SAB is the common case worth designing *for* rather than around — but never assumable (no Electron flag on the open web). Atomics-free SAB access is tolerable only for projection planes; our authoritative state lives in the SAB, which requires the barriers. Manager worker + N² port mesh replaced by one Atomics queue: less orchestration state, no message-ordering hazards. |
| 3 | Sim state = plain 2D JS arrays of cell objects, separate particle representation `[V: demo bundle]` | Packed Uint32 per cell in one typed array, SoA property tables (D2) | Fixes the dev's stated core pain ("can't share arbitrary memory" = can't share object graphs `[V: dev itch comment]`) at the root: a flat typed plane *is* shareable, eliminating the duplicated flat projections of their "convoluted solution". Also: GC-free inner loop, cache density, 4 B/cell known memory bound (§5.12). |
| 4 | Two disjoint matter taxonomies — 30 cell types + 20 particle types, with duplicates spanning both (wet sand, ice) `[V: demo bundle]` | One material table (§6.2); freefall particles are a *transient state* of the same cell word (D9), not a second type system | Two type systems means every material×behavior pair implemented twice and converted at the boundary; the demo's duplicate wet-sand/ice entries are the symptom. Single table also makes the reaction schema (D13) total. |
| 5 | One fixed fidelity; config has no quality tiers `[I: demo config enumerates none]`; forum-reported 15–20 fps dips underground/near big factories `[U: forum snippet]` | Tiered subsystems per the fidelity matrix (§6.8): cheap/medium/expensive per subsystem, chosen per derivative target (§7) | Three targets on one core is only possible if expensive subsystems (water cycle, rigid bodies, heat) degrade independently; also the direct answer to the reported perf cliffs. |
| 6 | `chunkSize: 40`, thread columns 80 cells `[V: demo bundle]` | CHUNK = 64 (D1) | Power-of-two: index math is shift/mask, halo and MAX_MOVE arithmetic stay branch-free, matches the Noita-proven size `[V: Noita GDC]`. Full argument §5.12. |
| 7 | Wall-clock gameplay sinks: unsettled water despawns in 45 s; trapped steam condenses at 30 s `[V: official wiki]` | Tick-denominated (DESPAWN_WATER_S × TICK_HZ) and **ledgered** as explicit destroys (D11); disabled entirely in T2 closed-mass mode | Wall-clock rules are nondeterministic under variable frame rate and unbookkeepable; a sink that isn't in the ledger makes I1 (§6.10) unprovable. The gameplay effect is preserved, the accounting is not optional. |
| 8 | Resources counted as loose physical pixels; gold only becomes spendable when banked in Collectors (~16/block `[U: JP guide]`); no rate/throughput instrumentation surfaced `[V: official wiki]` | Keep the pixel↔item duality exactly (D10) but make item counters first-class: per-machine buffer readouts, per-port rate meters, factory-wide material totals in UI | The duality is the game's good idea; the clunk is that players cannot audit flow. The counters already exist for the ledger (D11) — surfacing them is free and the harness (I6) requires them anyway. |
| 9 | Conveyors/launchers move solid pixels physically resting on them; no slot-based item belts `[V: official wiki; demo bundle]` | **Keep** — physics transport is T3's identity; we consciously do NOT add Factorio-style item-entity belts | Slot belts would bypass the pixel sim and collapse T3 into a conventional factory game; contamination, spillage, and density separation only exist because transport is physical. Divergence here is the *refusal* to diverge under genre pressure. |
| 10 | No rigid-body pipeline; unsupported terrain crumbles to particles `[I: no physics engine in the 2.5 MB bundle; crumble behavior observed]` | Tiered rigid bodies (§5.7): T1 full (marching squares → simplify → convex decomposition, Noita pipeline `[V: Noita GDC]`), T2/T3 crumble-only tier | Crumble is kept as the cheap tier because it is cheap and the game proves it reads fine; full bodies are a per-target conscious buy, not an accident of engine capability. |
| 11 | Save = uncompressed newline-split text, no compression library, IndexedDB+localStorage `[V: demo bundle]` | Per-chunk plane-split RLE, version byte, migration registry (D15) | WORLD_BIG raw is 37.75 MB (§5.12 constitution §6); text-per-cell multiplies that; versionless saves make every format change a breaking change — the demo's own EA renames (Slag→Residue `[V: mod tooling]`) are the cautionary tale. |
| 12 | PixiJS 7 + React + Electron, 34 GLSL shaders, ~26 Canvas2D contexts `[V: demo bundle]`; browser build reportedly hurt by lighting shaders `[U: forum snippet]` | Single self-contained HTML, vanilla JS, one WebGL2 R32UI pass or Canvas2D fallback (D12) | Stack constraint (constitution §0) and shader-budget discipline: one integer-texture decode pass replaces the sprite/filter composite; per-cell color derives from `variant` + position hash, zero framework weight. |
| 13 | rAF-driven with 20 ms delta clamp, optional fps cap `[V: demo bundle]` | Fixed accumulator, TICK_HZ = 60, catch-up cap 2, then time dilation (D7) | Frame-coupled stepping makes tick count a function of machine speed → kills replay and I2. Dilation over spiral-of-death is the standard fix. |
| 14 | RNG scheme unknowable from outside beyond per-thread usage — one line, per constitution §0. | Stateless keyed RNG `mix32(SEED ^ h(x,y,tick,streamId))` (D6); sequential xorshift32 only in single-owner subsystems | Any shared sequential stream makes results depend on worker scheduling; keyed RNG is what makes I2's across-worker-count assertion possible at all. |

## 7 Derivative targets — shared core and per-target deltas

Shared core = D1–D9, D11–D15 plus subsystems §5.1–§5.6, §5.7 at crumble tier, §5.10–§5.15, built once through M1–M6 + M9 of §6.9. Tier names (cheap / medium / expensive) are the §6.8 fidelity matrix's columns; **off** (defined here) means compiled out; this section assigns them per target. A subsystem marked **off** is compiled out (its reaction-table rows dropped at D13 compile, its matIds render as inert STONE-class if encountered in a foreign save).

| Subsystem | T1 sandbox | T2 hydrology | T3 automation |
|---|---|---|---|
| Substrate, movement (§5.1–5.3) | expensive | medium | medium |
| Heat (§5.6, D8) | expensive | expensive (drives evaporation) | cheap (machine heat sources only) |
| Reactions (§5.5) | full table | water-chain subset | recipe-relevant subset |
| Water cycle (§5.4) | medium | **expensive** | cheap (no CLOUD/weather — §5.4.11's T3 default) |
| Chunks/sleep/workers (D4/D5) | expensive | expensive | expensive |
| Particles (D9) | expensive, PARTICLE_CAP=16384 | cheap (rain/splash only, cap 4096 `[S]`) | medium |
| Terrain/islands/rigid (§5.7) | **expensive** (Box2D-class bodies) | cheap (crumble) | cheap (crumble) |
| Machines (§5.8, D10) | **off** | **off** (one diegetic sink/source pair only) | **expensive** |
| Economy/research (§5.9) | **off** | **off** | **expensive** |
| Worldgen (§5.10, D14) | medium | expensive (climate-aware) | medium |
| Persistence (D15) | medium | expensive (plane-exact, no temp drop) | expensive + blueprint strings |
| Rendering (§5.11, D12) | expensive (it IS the product) | medium + field-overlay views | medium + machine overlay |
| Determinism/harness hooks | medium | medium + soak suite | **expensive** (hash cadence in prod) |

### T1 — pixel-physics sandbox

Deletions: entire MACHINE band 240–255 unused; §5.8/§5.9 code absent; reaction rows referencing ports dropped at compile. What remains is §5.1–5.7 at expensive tier — every material, the full reaction table, expensive-tier heat, and the only target that buys expensive-tier rigid bodies (§5.7 marching-squares pipeline), because thrown/toppling debris is the sandbox's payoff. UI emphasis: the tool layer is the product — brush size/shape, material palette with the full §6.2 set, eyedropper, cell inspector (decoded bitfield tooltip: matId/temp/aux/vel live), pause + single-step tick button wired to the same `tick(1)` path as the harness, and a heat-view toggle rendering `temp` as false color `[S]`. World: WORLD_MED default; procgen optional (blank canvas is a first-class start). Perf posture: worst-case all-active tolerance matters more than average — accepts the §5.12 correction (floods at 25–50 fps single-thread) and ships workers-on-by-default.

### T2 — hydrological world sim

The water cycle at expensive tier: per-cell moisture everywhere (aux sixteenths), full HUMID coarse field, CLOUD layer with advection, LAPSE-driven altitude effects, AQUIFER flood-fill components recomputed on terrain change, OCEAN boundary reservoir (§5.4 owns the machinery). Climate fields added on top of D8's ambient: a coarse **wind field** (Float32 ×2 per 8×8 coarse cell, advects HUMID and CLOUD) and a seasonal insolation curve modulating ambient baseline `[S: both cheap — coarse-grid only, no per-cell cost]`. **Closed-mass mode is mandatory**: divergence #7's despawn sinks off; every source/sink is a ledger line; I1 (§6.10) runs continuously in dev builds.

Long-horizon stability (target 10⁶ ticks, `SOAK_TICKS = 1000000` `[S: from constitution §8 T2 spec]`) adds two scheduled passes: a **drift audit** every `AUDIT_TICKS = 65536` ticks `[S: range 2¹⁴–2¹⁸; falsified if audits show drift accumulating faster than one audit period can localize]` — a t=0-baseline full-closure diff layered ON TOP of the regular AUDIT_EVERY (= 3600, §6.7.6) running-ledger scan; two distinct knobs, stated once: AUDIT_EVERY localizes a leaking tick, AUDIT_TICKS catches cross-epoch drift against the baseline — hard-fail in dev, logged in prod; and a **canonicalization pass** every `CANON_TICKS = 16384` ticks `[S: range 2¹²–2¹⁶]` — re-sort the particle list into §6.10 canonical order, compact freed particle slots, clamp any aux moisture above SAT_CAP back into HUMID (ledgered), and renormalize ambient cells that have relaxed to within 1 unit of baseline to exactly baseline, so float dust cannot masquerade as weather `[I: engineering necessity — unbounded-horizon float fields must be periodically snapped to a canonical form or hashes of long runs become machine-dependent]`.

Deletions: machines and economy off (one scripted sink/source pair — a spring and a drain — remains for scenario authoring, implemented as ledgered boundary ops, not D10 machines); rigid bodies at crumble tier; FIRE chain reduced to what the water cycle needs (heat sources, no combustion spread).

### T3 — automation layer

Full §5.8–5.9: MACHINE band, ports and the pixel↔item duality (D10), shaker/press/filter/planter separation chains, pumps+pipes+vents, belt/launcher physical transport (divergence #9 — no slot belts), research tree gold-costed after the demo's verified shape `[V: demo bundle]`, energy as late-game per §5.9. Movement at medium tier and water at cheap tier: good enough that density separation and contamination gameplay work; no CLOUD/weather layer (steam condenses at ceilings per the verified 30 s rule, tick-denominated per divergence #7).

Determinism emphasis is the identity here: factories are contracts. Prod builds hash every `HASH_CADENCE_T3 = 3600` ticks (1 min at TICK_HZ) into a ring log `[S: range 600–36000; cost is one grid scan, amortized invisible]`; desync-vs-savefile is a user-facing bug tool. Blueprint strings (machine layout + settings, serialized like a D15 chunk without the grid plane) must replay to identical machine state on any seed — the harness gains a T3-only invariant: place blueprint, feed fixed stream, 10k ticks, assert output counters equal golden values within I6's variance bound. Per-machine rate meters and ledger deltas surface in UI (divergence #8).

Deletions: rigid bodies at crumble tier (a falling rock entering a machine footprint damages it — event, not physics); heat at cheap tier (machine-local sources, ambient field static per biome); reaction table compiled down to the recipe-relevant subset.

## Open Questions

Consolidated from every section; each maps to a discriminating experiment in the next section. "Demo bundle" = v0.0.5; EA-build internals (2026-08-13) are unverified wherever noted.

| # | Open question | State of evidence |
|---|---|---|
| OQ-1 | Does the shipped engine enforce a sim cadence independent of rAF (manager-driven), and is there any per-tick barrier, or do sim workers free-run against the SAB planes between messages? | Bundle shows rAF + 20 ms delta clamp and zero Atomics `[V: demo bundle]`; no barrier found; chunk 336 (worker code) not datamined. |
| OQ-2 | Are the 45 s water-despawn and 30 s trapped-steam timers sharp per-cell timers or probabilistic, wall-clock or tick-counted, and do they survive in EA? | Wiki states the durations `[V: official wiki]`; mechanism unknown. |
| OQ-3 | Does the shipped game hold any scalar temperature state, or is every thermal behavior a discrete material-pair contact rule? | No thermal field found in demo config `[V: demo bundle]`; FreezingIce/Flame exist as particle types; conduction never observed. |
| OQ-4 | Is rain produced by any cloud/humidity aggregate, or purely per-steam-cell logic (sky-band + timer)? | No cloud type in any datamined enum `[V: demo bundle]`. |
| OQ-5 | In 2→1 reactions (Seed+Water→Wet Seed; Snow+Water→Ice), which input cell receives the product, and is Sand+Water→2 Wet Sand exact in EA? | Wiki gives stoichiometry `[V: official wiki]`; placement semantics unknown. |
| OQ-6 | Is lava a literally infinite catalyst when boiling water, or does it deplete/cool on any timescale? | "Amount of lava does not decrease" `[V: official wiki]`; long-horizon behavior untested. |
| OQ-7 | How often does the zero-Atomics seam scheme duplicate or lose matter at 80-cell thread-column boundaries, and does behavior depend on core count? | Topology verified `[V: demo bundle]`; race consequences unmeasured; seam-report payload/ordering unknown. |
| OQ-8 | Did the reported post-demo "multithreading rewrite" ship in EA, and did it change the 80-cell round-robin column decomposition or the worker count formula (hardwareConcurrency−2, behavior on ≤2 cores)? | Rewrite claim is `[U: forum snippet]`; EA bundle not datamined. |
| OQ-9 | What are the EA world dimensions, and is the "fully procedural beyond the tiles" generation noise-based or tile-assembly? | Demo 1280×1280 `[V: mod tooling]`; EA FAQ describes hybrid `[V-ish]`; no measurement. |
| OQ-10 | Is particle motion fully continuous (float positions/velocities) with collision, with no CA lateral-dispersion rule at all — and do grains pass diagonal pinches? | Two-tier cells/particles model verified `[V: demo bundle]`; kinematics not decompiled. |
| OQ-11 | What are the real per-material angles of repose, and does wet sand ever dry back to sand? | No numeric properties datamined; drying never documented. |
| OQ-12 | Does terrain-Ice ever float (ρ<ρ_water) or melt from ambient (biome) warmth, and what does destroyed Ice drop? | Ice appears only as terrain/cell type `[V: demo bundle]`; wiki says heat melts it `[V: official wiki]`. |
| OQ-13 | What cadence do machine tasks run at (belt advance, Shaker processing), and what is Mk2's exact speed multiplier? | conveyorDefaultSpeed 0.05 `[V: demo bundle]`; task intervals in un-datamined worker chunk. |
| OQ-14 | Is the Kinetic Press's ≥25-block rule an impact-speed threshold or a tracked fall-distance counter? | Rule stated `[V: official wiki]`; mechanism unknown. |
| OQ-15 | Does the Filter actively suck its target from one block above through other material (forum claim), and at what rate? | `[U: forum snippet]` only. |
| OQ-16 | Is Collector capacity really ~16 gold per block, and is the Shaker's 25 % gold chance unchanged in EA? | 16/block `[U: JP guide]`; 25 % `[V: official wiki]` demo-era. |
| OQ-17 | What is the .save line format (per-cell dump vs RLE vs dirty-only), and are in-flight particle velocities persisted? | Plaintext newline-split confirmed `[V: mod tooling]`; schema not reversed. |
| OQ-18 | Does the shipped game run any island/connectivity analysis on undermined terrain, or is there strictly local unsupported-cell crumble (and any rigid bodies at all)? | No Box2D-like library or body types found `[V: demo bundle]`; behavior not systematically observed. |
| OQ-19 | What do the 34 shipped GLSL shaders compute (fog/light model), does the frame SAB upload fully or by dirty rects, and what would useExperimentalRenderer have enabled? | Shader count + uniform names only `[V: demo bundle]`. |
| OQ-20 | What does obstacleBreakpoint=100 threshold, and are playerSize units sim cells? | Constants only `[V: demo bundle]`. |
| OQ-21 | Is anything in the sim deterministic run-to-run (no seed exists in the demo) — i.e., is Math.random used raw throughout? | Fixed map but stochastic behaviors; RNG discipline not decompiled. |
| OQ-22 | What are Planter Box grow time, Flux Emanator growth rate, Smelter ratio/cycle (2:1 nominal?), Steam Turbine/Depleted Steam behavior in EA? | Wiki gives shapes, not rates `[V: official wiki]` / `[U]`. |

## In-Game Experiments

Each experiment resolves the same-numbered question. "Count cells" = zoom to 1:1, screenshot, count by color histogram — or diff the plaintext .save before/after (EXP-17 makes save-diffing a tool for all the others). Demo (free, moddable, DevTools built in) is the preferred instrument; EA where the feature is EA-only.

| # | Procedure | Discriminating outcomes |
|---|---|---|
| EXP-1 | In DevTools, throttle CPU 6× in a heavy scene; poll the Sandkit `time.getTick` (EA) or instrument the demo loop, comparing tick count vs wall clock; then block the main thread 2 s with a modal `alert()` and observe whether matter keeps moving. | Ticks track wall clock while render drops → manager-driven cadence + free-running workers. Ticks stall with render → rAF-coupled. Matter moves during alert() → workers free-run without main-thread barrier. |
| EXP-2 | Seal a chamber (placed Blocks); Copier-spawn 200 steam cells with no rise path; video at 60 fps; per-cell condensation times. Repeat at 6× CPU throttle. Same protocol for 200 unsettled water droplets on a dry slope. | Variance ≈ 0 → sharp timer; exponential spread → per-tick probability. Times stretch under throttle → tick-counted; unchanged → wall-clock. Repeat in EA for survival of the rule. |
| EXP-3 | Build a 1-cell stone wall between a lava pool and a water pool; wait 30 min; then remove lava, immediately touch a fresh water droplet to the still-"hot" wall. | Water never boils through the wall and the wall never ignites residue after lava removal → no conduction, contact-rules only. Any delayed boiling → hidden temperature state. |
| EXP-4 | Release 500 steam cells under open sky; track with frame-stepping where and when rain spawns (immediately above each steam cell at the sky band vs pooled/delayed emergence); vary release rate. | Per-cell timer: rain count = steam count, spawn positions uncorrelated. Aggregate: rain onset lags, spawns clustered, sub-linear in steam count. |
| EXP-5 | Frame-step one Seed falling into one Water cell at known coordinates; record which coordinate holds the Wet Seed. Sealed box: Copier-count 100 sand + 100 water; count wet sand at equilibrium (expect 200 if 1+1→2 holds in EA). | Product at A's cell vs B's cell vs random; wet-sand count 200 vs 100 settles the EA stoichiometry. |
| EXP-6 | Meter water onto a counted 300-cell lava pool at ~5 cells/s for 30 min (≈9 000 water); save-diff the lava count. | Δlava = 0 → true infinite catalyst; any decrease → hidden depletion; scoria appearance → hidden cooling. |
| EXP-7 | Aim a dense continuous waterfall exactly at x = 800 (a thread-column seam for any core count, since 800 ≡ 0 mod 80); run 10 min; save-diff total water. Repeat the identical scenario on machines with 4, 8, 16 logical cores (or launch Electron with taskset/affinity). | Mass drift ≠ 0 localized at seams → benign-race loss/dup confirmed; drift magnitude varying with core count → race frequency scales with column count per worker. |
| EXP-8 | Datamine the EA app.asar: extract with `npx asar extract`, grep worker files for `hardwareConcurrency`, `2 * chunkSize`/column math, and Atomics; run the game on a forced 2-core VM. | Presence/absence of the same column code answers the rewrite; 2-core VM shows clamp vs crash (hardwareConcurrency−2 = 0). |
| EXP-9 | In EA, grapple/jetpack to all four world extremes reading debug coordinates (demo debug mode exists — r/SandustryGame unlock); alternatively datamine map/gen assets per EXP-8. | Hard coordinates = map size; gen code shows noise calls vs tile tables. |
| EXP-10 | Build an hourglass whose neck is two corner-touching solid cells (diagonal pinch); pour 100 sand. Separately frame-step a single splash droplet and log per-frame positions. | Sand passes pinch → continuous kinematics or diagonal-permissive rules; sub-cell per-frame displacements at varying angles → float positions/velocities, not CA steps. |
| EXP-11 | Pour 1 000-cell columns of sand, wet sand, dirt, snow onto a flat floor; measure rise:run of settled slopes from screenshots. Leave a wet-sand pile in a sealed dry chamber 30 min; recount. | Slope ratios calibrate REPOSE_*; wet-sand count change → drying mechanic exists. |
| EXP-12 | Cryoblast the surface of a deep pool to make an ice slab; sever its supports. Separately park ice 3 cells from lava (no contact) for 10 min. Shoot terrain ice; inventory the debris. | Slab floats/falls as loose matter vs stays anchored → ice mobility class; non-contact melt → ambient heat exists; debris type answers the drop table. |
| EXP-13 | Timestamp one gold pixel traversing a 40-cell Mk1 belt, then Mk2 (expect Mk1 ≈ 0.05 cells/tick ≈ 13.3 s if belts move matter every tick); frame-step Shaker output spacing on a saturated feed. | Transit time → real belt cadence; output inter-arrival ticks → Shaker task interval; Mk2/Mk1 ratio → multiplier. |
| EXP-14 | Drop Burnt Residue 24 blocks onto a Kinetic Press but boost it with a downward Launcher (impact speed above free-fall-25); then drop from 40 blocks through a water layer that bleeds speed before impact. | Launcher-boosted short drop converts → impact-speed threshold. Tall-but-slowed drop converts → fall-distance counter. |
| EXP-15 | Bury a Filter set to Gold under 3 cells of packed sand; place 10 gold cells on top of the sand; measure extraction count and rate; raise burial depth until extraction stops. | Extraction through overburden → active suction confirmed; cutoff depth = suction range; none → Filter is only a pass/block predicate. |
| EXP-16 | Feed exactly 400 counted Wet Sand through one Shaker (EA); count output gold (95 % CI for p=0.25 is 100±17). Feed counted gold into a 1-block Collector until the bank stops crediting. | Gold ≈ 100 → 25 % survives in EA; bank plateau value = per-block capacity (16?). |
| EXP-17 | Export a .save mid-explosion (debris airborne); inspect the plaintext: line count vs world cells, per-line fields, any velocity terms; reload and compare debris trajectories frame-by-frame against a pre-save recording. | Line schema read directly; identical post-load trajectories → velocities persisted; debris frozen/dropped → settled-state-only saves. |
| EXP-18 | Carve a 60-cell stone slab bridging two pillars; remove one pillar, then both, frame-stepping. Repeat with a 200-cell overhang undermined from below. | Slab hangs forever → no island analysis; crumbles cell-by-cell from unsupported edge → local support rule; falls as a coherent unit → hidden rigid bodies. |
| EXP-19 | DevTools performance capture in a cave with lighting on/off (players' shadow toggle); dump WebGL calls (Spector.js injected via DevTools) for one frame; diff texSubImage2D rectangle sizes while one pixel changes. | Shader list + upload rectangles read directly; full-frame upload vs dirty-rect confirmed by upload byte counts. |
| EXP-20 | Dig tunnels exactly 12, 11, and 13 px wide (map-editor precision via Custom Map Loader); walk the player through. Shoot one obstacle pixel repeatedly, counting hits until it breaks. | Pass/fail at 12 px → playerSize units are cells; hits-to-break ≈ 100 → obstacleBreakpoint is per-pixel damage. |
| EXP-21 | Script (Sandkit/Fluxloader) two fresh demo runs with identical injected inputs; hash the .save after 10 000 ticks. | Equal hashes → deterministic core with hidden seed; unequal → raw Math.random throughout (expected). |
| EXP-22 | Stopwatch: Wet Seed placed on Planter Box → Flower completion; Voidbloom fed to Flux Emanator → Fluxite cells/minute (save-diff); 100 Gold through Smelter → Liquid Gold count; steam metered into Turbine → energy gained and Depleted Steam emitted. | Direct rate measurements; Smelter count answers whether 2:1 is exact; Depleted Steam presence/absence validates the EA turbine model. |

## Appendix A — Canonical decision record ("constitution")

The normative decision record the whole document conforms to. In-text references of the form "constitution §N", "(DN)", and bare D-numbers resolve here; section-owned artifacts (§6.1 bitfield, §6.2 materials, §6.7 tunables) elaborate these entries and, where a fix was adopted later (e.g. the bit-11 flowDir carve-out, §6.1), the owning section is normative. Style/tagging rules in §0 governed the writing of this document itself.

### Constitution §0 — Style rules and target stack
- Terse engineering register. No preamble, no praise, no "let me know", no marketing, no opinions on game quality.
- Every non-trivial claim and EVERY number carries a tag: `[V]` (verified, source nameable), `[I]` (inferred from observed behavior or engineering necessity), `[S]` (our design proposal). Never emit an untagged constant.
- For `[S]` values: give valid range and the observable that would falsify/detect a bad value where the section calls for it.
- If a subsystem is unknowable from outside, say so in ONE line, then give the `[S]` design.
- Markdown. Tables for enumerables. Fenced pseudocode (JS-flavored or language-agnostic) for algorithms. No other languages.
- Target stack (all recommendations written against it): single self-contained HTML file, vanilla JS, no build step; typed arrays, struct-of-arrays, zero per-cell object allocation; Canvas2D ImageData or WebGL2 texture upload; Web Workers with SharedArrayBuffer+Atomics when COOP/COEP available, documented degraded path otherwise; seeded xorshift32/PCG; headless verification via Node or Playwright.
- Cross-reference other sections by their § number only (section map at bottom). Do not restate tables owned by other sections; reference them.
- They/them for any person mentioned. Refer to the developer as "the developer" or "Lantto".

### Constitution §1 — Canonical architecture decisions (D-series). Cited document-wide as (D1)…(D15).

- **D1 Grid**: 2D side-view, gravity +y (down). Row-major index `i = y*W + x`. Single flat plane per world (no z). Chunked: **CHUNK = 64×64 cells** `[S: range 32–128; falsified by profiling — see §5.12]`. Reference world sizes: `WORLD_MED = 1024×576` (single-thread target), `WORLD_BIG = 4096×2304` = 64×36 = 2304 chunks (multithread target) `[S, user-specified targets; corrected in §5.12]`.
- **D2 Cell encoding**: one packed **Uint32 per cell** in a single Uint32Array (`grid`), plus static per-material property tables (SoA, indexed by matId, length 256), plus sparse auxiliary planes allocated per chunk on demand. NOT one-object-per-cell, NOT multiple dense per-cell planes in the cheap tier. Exact bitfield in §2 below — owned by §5.1/§6.1; other sections reference fields by name (`matId`, `variant`, `aux`, `temp`, `vel`, `parity`, `life`).
- **D3 Update**: in-place, single buffer, **parity-bit** updated-flag (cell counts as updated this tick when `parity == tick & 1`; no clearing pass). Sweep bottom-up (y = H−1 … 0); horizontal direction alternates per tick (even tick L→R, odd R→L) to kill lateral bias. Gases handled in the same sweep (parity prevents double-move). Movement per cell per tick clamped to **MAX_MOVE = 8 cells** `[S: must be ≤ CHUNK/2 for halo correctness; range 4–31]`.
- **D4 Multithread scheme (preferred path)**: SharedArrayBuffer grid + **4-phase chunk checkerboard** (phase = (cx&1) + 2*(cy&1)); chunks within a phase are never 8-adjacent, so a chunk update may freely write into its own cells and ≤MAX_MOVE into neighbors with no locks. Workers pull chunk jobs from an Atomics work-queue; Atomics.wait/notify barrier between phases. 4 barriers per tick.
- **D5 Multithread fallback (no COOP/COEP)**: persistent **stripe ownership** — each worker permanently owns a contiguous band of chunk columns; only halo bands (width = MAX_MOVE) + migrant-cell lists + dirty summaries are exchanged per tick via postMessage (transferables). Seam band (width 2×MAX_MOVE) has **alternating tick ownership** (left owner even ticks, right owner odd ticks) → seam matter effectively simulates at 30 Hz; accepted artifact, mitigations in §5.12. NOTE — the shipped game's ACTUAL topology is now largely `[V]` from the datamined demo bundle (see §5.12): `hardwareConcurrency − 2` simulation workers + 1 manager worker, full MessageChannel mesh, world split into interleaved vertical **thread columns 80 cells wide** (2×chunkSize) assigned round-robin, seam cells flagged (`isCellXAtThreadSeam`) and resolved by cross-thread reporting, bulk state shared via SharedArrayBuffers (frame RGBA, obstacle plane, three w×h byte planes) with **zero Atomics usage** and no SAB feature detection. D5 is our cleaned-up derivative of that scheme for the no-SAB case; D4 is what we do when SAB+Atomics is available. §5.12 presents the verified topology first, then critiques it.
- **D6 RNG**: determinism across worker counts requires **stateless keyed RNG**, not sequential PRNG streams: `r = mix32(SEED ^ lowbias32(x*0x9E3779B1 ^ y*0x85EBCA77 ^ tick*0xC2B2AE3D ^ streamId))` where mix32 = xorshift-multiply finalizer. Every stochastic decision keys on (x, y, tick, streamId); no shared RNG state, so scheduling order can't perturb results. Sequential xorshift32 is allowed ONLY inside single-owner subsystems (worldgen per chunk, particle spawner per chunk) where consumption order is fixed. Bitwise determinism across worker counts IS achievable under D4 (phase-disjoint writes + fixed intra-chunk sweep) and under D5 (fixed seam-ownership schedule); state this plainly.
- **D7 Tick**: fixed **TICK_HZ = 60** sim `[I: matches observed falling-sand cadence; range 30–120]`, render decoupled (rAF), no interpolation; catch-up cap 2 sim ticks per frame, then slow-motion (sim time dilates) rather than spiral-of-death.
- **D8 Temperature**: hybrid — per-cell 8-bit `temp` field in the cell word (Kelvin/8: `T_K = temp*8`, range 0–2040 K, resolution 8 K) `[S]` + coarse **ambient field 8×8 cells** (Float32, 64 values/chunk) that carries diffusion, altitude lapse, and biome baseline. Per-cell temp relaxes toward ambient by material conductivity; sources (fire, lava, machines) write both. Phase changes read per-cell temp. Latent heat = the `aux` nibble counts 0→15 at a phase boundary before the material flips (prevents flicker, models latent heat).
- **D9 Particles**: cells knocked into freefall (explosions, splashes, shaker ejecta) leave the grid into a sparse particle list (SoA: x,y,vx,vy Float32 + cellWord Uint32; capacity **PARTICLE_CAP = 16384** `[S: range 4k–64k]`), reinserted on landing. Grid never stores 2D velocity; grid `vel` field is a 3-bit falling-momentum counter only.
- **D10 Machines**: entity layer above the grid. A machine occupies an axis-aligned cell rectangle; its footprint cells get matIds in the reserved **MACHINE band 240–255**; the CA treats machine cells as immovable except at declared ports. Intake ports delete matching cells (credit machine buffer); output ports emit cells. **1 cell = 1 unit** of raw resource; items exist only as counters in buffers/inventory, never as physical crates. Pixel→item at intake port; item→pixel at output port. That is the entire duality.
- **D11 Mass accounting**: every material transform is either (a) an in-place rewrite of one cell, (b) a swap of two cells, or (c) an explicit **ledger entry** (per-material Number counters of creates/destroys, per worker, merged per tick). Water additionally closes over: free WATER cells + STEAM + CLOUD + ICE + SNOW + bound moisture (aux nibbles, in 1/16-cell units) + coarse humidity field (u8 per 8×8 coarse cell, in 1/16-cell units) + ocean reservoir counter + machine/pipe buffers. Invariant checked by the harness (§6.10).
- **D12 Rendering**: WebGL2 preferred — upload raw cell words as R32UI integer texture, texSubImage2D per dirty rect, fragment shader decodes matId/variant/temp → palette texture lookup + per-cell jitter + emissive. Canvas2D fallback — per-chunk ImageData + putImageData dirty rects. `variant` bits are the ONLY per-cell color storage; all other texture is derived in-shader from position hash.
- **D13 Reactions**: data-driven table (JSON in a `<script type="application/json">` block, hot-reloadable at runtime), compiled at load into per-material neighbor-keyed flat arrays. Schema owned by §5.5/§6.3.
- **D14 Worldgen**: pure function `gen(x, y, SEED)` layered noise + prefab vault stamping in fixed order; chunks generated on demand, output written directly as final cell words. (Shipped game `[V]`: the demo world is a fixed hand-authored 1280×1280 map loaded from 5 blueprint PNG layers (terrain/fog/lights/sensors/authorization), identical for every player, no seed; the Early Access build uses hybrid generation — randomized tiles with fixed connections through the first portal, fully procedural beyond. Our derivatives diverge: pure seeded procgen. Divergence list item.)
- **D15 Persistence**: per-chunk, plane-split then RLE: matId plane RLE'd; temp plane dropped at cheap tier (reconstructed from ambient); `variant` NEVER stored (regenerated from position hash); aux/life stored sparse. Version byte per chunk + migration registry.

### Constitution §2 — Cell word — the ONE bitfield (normative form incl. flowDir carve-out: §6.1)

| bits | field | width | meaning | values |
|---|---|---|---|---|
| 0–7 | `matId` | 8 | material ID | 0–255, table §3 |
| 8–11 | `variant` | 4 | color-jitter seed, set at creation | 0–15 |
| 12–15 | `aux` | 4 | per-material payload: moisture 0–15 (porous), latent-heat progress (at phase boundary), growth stage (alive), dissolved-cargo (liquid) | 0–15 |
| 16–23 | `temp` | 8 | temperature, T_K = temp×8 | 0–2040 K, step 8 K |
| 24–26 | `vel` | 3 | falling-momentum counter (extra fall attempts this tick) | 0–7 |
| 27 | `parity` | 1 | updated-this-tick when == tick&1 | 0/1 |
| 28–31 | `life` | 4 | lifetime/decay counter (fire, smoke, spark, ephemerals) | 0–15 |

All widths/allocations `[S]` (design proposal; the shipped game's actual packing is unknowable without decompilation — say so once in §5.1).

### Constitution §3 — Canonical material set (full property table in §6.2)

IDs: 0 AIR, 1 BEDROCK, 2 STONE, 3 DIRT, 4 SAND, 5 WET_SAND, 6 GRAVEL, 7 ORE_VEIN, 8 ORE_POWDER, 9 GOLD_DUST, 10 SLAG, 11 COAL, 12 ASH, 13 SNOW, 14 SPORE, 15 WATER, 16 OIL, 17 ACID, 18 LAVA, 19 STEAM, 20 SMOKE, 21 CLOUD, 22 FIRE, 23 ICE, 24 GLASS, 25 WOOD, 26 FUNGUS, 27 SEED, 28 SCORIA (aka cinder — frozen lava), 29 FLUXITE, 240–255 MACHINE band (240 MACHINE_HULL, 241 BELT_SURFACE, 242 PIPE_WALL, 243 PIPE_BORE, 244 PORT_IN, 245 PORT_OUT).

Confirmed-vocabulary materials (game ground truth, `[V]` — Steam page + official wiki wiki.hoodedhorse.com/Sandustry): sand, wet sand, gold, slag, water, steam, ice, snow, seeds, spores, ore, lava, scoria/cinder, Fluxite. Still `[S]` our additions: OIL, ACID, GLASS, WOOD?, FUNGUS (the game grows things from watered seeds `[V]`; exact grown material unknown). The game's OWN taxonomy `[V wiki]`: terrain, solid, liquid, gas, slushy, wisp — map it to our engine classes in §5.2 (terrain→immovable; solid→powder/loose solid; slushy→wet intermediates like WET_SAND; wisp→ephemerals like FIRE/SMOKE).

Densities (game units ≈ kg/m³, `[S]` calibrated to real values so density gameplay reads intuitively): AIR 1, FIRE 0.3, SMOKE 0.5, STEAM 0.6, CLOUD 0.7, SPORE 200, SNOW 300, SEED 500, WOOD 600, ASH 700, OIL 900, ICE 917 (floats on water — deliberate), WATER 1000, ACID 1100, COAL 1300, DIRT 1500, SAND 1600, GRAVEL 1800, WET_SAND 1900, SCORIA 2400, SLAG 2500, GLASS 2500, STONE 2600, LAVA 2700, ORE_POWDER 3000, FLUXITE 3500, GOLD_DUST 19300.
Displacement rule: falling mover swaps with lighter neighbor with `P_swap = clamp((ρ_mover − ρ_below) / RHO_SCALE, 0, 1)`, **RHO_SCALE = 2000** `[S: range 500–8000; too low → instant unnatural sorting, too high → gold won't sink]`. Gradual stochastic settling is what makes the shaker mechanic work (§5.8).

Phase points `[S unless noted]`: water freeze 273 K / boil 373 K (`[V]`-adjacent: game shows ice melt + steam condense loops); sand→glass 1873 K; ore smelt 1473 K; slag ignite 1073 K; wood ignite 573 K; coal ignite 673 K; oil ignite 523 K; spores die > 333 K.

### Constitution §4 — Canonical parameter names (full tunables sheet: §6.7)
TICK_HZ=60, CHUNK=64, MAX_MOVE=8, RHO_SCALE=2000, PARTICLE_CAP=16384,
DISPERSION_WATER=5 `[S: lateral spread budget cells/tick, range 1–12]`,
DISPERSION_OIL=3, DISPERSION_LAVA=1,
REPOSE_SAND=2 (slope ratio run:rise before slip `[S]`), REPOSE_WET_SAND=8, REPOSE_GRAVEL=1,
P_EVAP_BASE=0.002 `[S: per surface water cell per tick at 300 K, dry air; range 1e-4–1e-2]`,
HUMIDITY_MAX=255 (u8 coarse cell, 1/16-cell units), CONDENSE_DEW=0.8 (fraction of saturation),
CLOUD_SPAWN=192 `[S: coarse humidity threshold to nucleate CLOUD]`, RAIN_DENSITY=6 `[S: CLOUD cells per coarse cell to precipitate]`,
LAPSE=0.5 K per 8 cells altitude `[S]`, SAT_CAP=16 (moisture units a SAND cell holds = 1 full water cell),
WICK_QUANTUM=4 (moisture units moved per capillary transfer),
SLEEP_TICKS=4 (quiet ticks before chunk sleeps `[S: range 2–30]`),
AMBIENT_RELAX=0.05 `[S: per-tick per-cell relaxation toward ambient]`,
HEAT_SUBSTEP=4 (ambient diffusion every Nth tick `[S]`),
GRAVITY=0.06 cells/tick² `[V: demo bundle, gravity: 0.06*60*60 in per-second form]` (we adopt the game's value),
UPFLOW=−0.36 cells/tick `[V: demo bundle, upflow: 60*-0.36]` (gas rise speed; we adopt),
CONVEYOR_SPEED=0.05 cells/tick `[V: demo bundle conveyorDefaultSpeed]`,
DESPAWN_WATER_S=45 s `[V: official wiki — unsettled water evaporates/disappears]` (gameplay-exception sink; T2 closed-mass mode replaces it with a ledgered sink),
CONDENSE_TRAPPED_S=30 s `[V: official wiki — steam that cannot rise condenses to rain]`.
Real-game anchors we deliberately do NOT adopt: chunkSize 40 `[V demo bundle]` (we use 64, see §5.12), cellSize 4 screen px/cell `[V]` (render concern), obstacleBreakpoint=100 `[V]`, matrixCompression padding=100 `[V]`, minimapSize=1600 `[V]`.

### Constitution §5 — Water-cycle state names

Owned by §5.4/§6.5: WATER, STEAM, CLOUD, RAIN (falling WATER, vel>0 or particle), SNOW, ICE, MOIST (bound moisture in porous cells, aux 1/16ths), HUMID (coarse vapor field, 1/16ths), AQUIFER (WATER in flooded subsurface component), OCEAN (boundary reservoir counter). Mass closure per D11.

### Constitution §6 — Performance ground truth to keep consistent (elaborated in §5.12)
- Citable comparanda anchors (all `[V]`, sources in §5.12 and the sourcing register in the front matter §F): Noita — 64×64 chunks with dirty rects, 4-pass checkerboard via thread pool, 32-pixel max-travel guarantee, single-buffered, 512×512 streaming regions (~12 resident), marching-squares→Douglas-Peucker→triangulation→Box2D rigid bodies. The Powder Toy — 612×384 sim, air/pressure on a 4×-coarse 153×96 grid. Sandspiel — 300×300 @ 60 fps in Rust/WASM (≈5.4 M cell-updates/s `[I arithmetic]`), 4-byte cell {species, ra, rb, clock}, generation-parity scan flip + clock guard; its 2015 pure-JS predecessor managed only 100×100. Sandustry demo — 1280×1280 world @ 60 fps with hardwareConcurrency−2 workers, plain-JS-array cells (not typed arrays) `[V demo bundle]`.
- JS single-thread in-place falling-sand inner loop over packed typed arrays: ~15–40 M cell-visits/s (settled early-out ~5–10 ops/visit), ~5–15 M moving-cell updates/s `[I: class estimate bracketed by Sandspiel-WASM 5.4 M full-updates/s and typed-array JS being within ~2× of WASM for branchy code; must be measured in M1]`.
- Consequence — CORRECT THE USER (they asked to be corrected): "60 fps at 1024×576 all-active single-threaded" is NOT achievable in JS if all 589k cells are moving (that's 35 M full updates/s minimum). Restate: 1024×576 world, ≤25% cells moving, 60 fps single-thread = achievable; full-motion floods degrade to 25–50 fps. Multithread target 4096×2304 @ ≤10% chunks awake ≈ 943k cell-visits/tick across 8 workers ≈ 1.5–4 ms — sound.
- Memory: WORLD_BIG grid plane = 4096×2304×4 B = 37.75 MB; second buffer NOT allocated (D3 in-place).

### Constitution §7 — Section map & table ownership (cross-reference targets)
§5.1 substrate (owns cell word w/ §6.1) · §5.2 materials (owns §6.2 table) · §5.3 movement · §5.4 water cycle (owns §6.5 diagram) · §5.5 reactions (owns §6.3 schema+table) · §5.6 heat · §5.7 terrain/rigid bodies · §5.8 automation · §5.9 progression/economy · §5.10 worldgen · §5.11 rendering · §5.12 performance (owns §6.6 topology diagram; owns perf corrections) · §5.13 persistence · §5.14 interaction/feel · §5.15 failure modes · §6.4 tick pseudocode · §6.7 tunables (owns full param sheet) · §6.8 fidelity matrix · §6.9 build order · §6.10 test harness · §6.11 divergence list · §T derivative deltas T1/T2/T3 · Open Questions · In-Game Experiments.

### Constitution §8 — Derivative targets
- T1 pixel-physics sandbox: materials, reactions, heat, destructible terrain; NO economy/machines. Core + §5.1–5.7 at full fidelity.
- T2 hydrological world sim: full closed-mass water cycle, long-horizon stable (10⁶ ticks); core + §5.4 expensive tier + coarse climate fields.
- T3 automation layer: machines/belts/pipes/pumps/separation/recipes/research on the same pixel field; core + §5.8–5.9.
All three share one engine core (D1–D9, D11–D15).
