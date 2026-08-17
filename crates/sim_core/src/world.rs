//! The world: cell storage, chunk bookkeeping, sleeping, and the tick loop.
//!
//! Storage is one flat `Vec<u32>` in row-major order. Chunks are a *view* over
//! it — an activity bookkeeping grid, not a storage layout — which keeps
//! chained falls exact: the sweep runs globally bottom-up, and chunks only
//! decide which spans get visited at all.
//!
//! That distinction matters. Sweeping chunk-by-chunk (the usual arrangement,
//! and the one a parallel scheduler eventually forces) makes a column of sand
//! spanning a chunk boundary fall in two stages. Here the single-threaded
//! reference stays exact, and the seam-equivalence tests pin the behaviour a
//! future parallel implementation has to reproduce.

use crate::cell::{self, Cell, CELL_AIR};
use crate::heat;
use crate::ledger::Ledger;
use crate::material::{self, Class, MatId, MAX_MOVE};

/// Chunk edge in cells. Must be at least `2 * MAX_MOVE` so a single tick's
/// travel can never skip a whole chunk.
pub const CHUNK: i32 = 64;

/// Consecutive motionless ticks before a chunk stops being visited.
pub const SLEEP_TICKS: u8 = 4;

/// Anything outside the world reads as immovable rock, so matter can neither
/// escape nor be created at the boundary.
pub const OOB_CELL: Cell = material::BEDROCK as Cell;

#[derive(Clone, Copy)]
pub struct ChunkMeta {
    pub awake: bool,
    pub quiet: u8,
    /// Successful moves/changes recorded in this chunk this tick.
    pub active: u32,
}

#[derive(Clone, Copy, Default)]
pub struct Stats {
    pub examined: u64,
    pub moves: u64,
    pub reactions: u64,
    pub awake_chunks: u32,
}

pub struct World {
    pub w: i32,
    pub h: i32,
    pub seed: u32,
    pub tick: u64,
    pub cells: Vec<Cell>,

    pub cw: i32,
    pub chh: i32,
    pub chunks: Vec<ChunkMeta>,

    /// Coarse temperature field, one value per 8x8 block. See `heat`.
    pub ambient: Vec<i32>,
    pub heat_grid: heat::Grid,
    /// Surface temperature the air returns to, in K8 units. See `heat`.
    pub climate_k8: i32,
    pub(crate) heat_scratch: Option<Vec<i32>>,

    counts: [i64; 256],
    pub ledger: Ledger,
    pub initial: [i64; 256],
    pub stats: Stats,

    /// Wakes requested while the sweep is running, applied at the start of
    /// the next tick. See `wake_around` for why they cannot apply instantly.
    pending_wake: Vec<bool>,
    in_sweep: bool,

    /// Reused across ticks so the inner loop never allocates.
    scratch_cols: Vec<i32>,
}

impl World {
    pub fn new(w: i32, h: i32, seed: u32) -> Self {
        assert!(w > 0 && h > 0, "world must be non-empty");
        assert!(
            CHUNK >= 2 * MAX_MOVE as i32,
            "CHUNK must be at least 2*MAX_MOVE for halo correctness"
        );
        let cw = (w + CHUNK - 1) / CHUNK;
        let chh = (h + CHUNK - 1) / CHUNK;
        let mut counts = [0i64; 256];
        counts[material::AIR as usize] = (w as i64) * (h as i64);
        World {
            w,
            h,
            seed,
            tick: 0,
            cells: vec![CELL_AIR; (w * h) as usize],
            cw,
            chh,
            chunks: vec![
                ChunkMeta {
                    awake: false,
                    quiet: SLEEP_TICKS,
                    active: 0
                };
                (cw * chh) as usize
            ],
            ambient: heat::initial_field(heat::Grid::for_world(w, h), heat::BASE_K8),
            heat_grid: heat::Grid::for_world(w, h),
            climate_k8: heat::BASE_K8,
            heat_scratch: None,
            counts,
            ledger: Ledger::new(),
            initial: counts,
            stats: Stats::default(),
            pending_wake: vec![false; (cw * chh) as usize],
            in_sweep: false,
            scratch_cols: Vec::new(),
        }
    }

    /// Freeze the current contents as the conservation baseline. Call after
    /// scenario setup so that setup writes are not mistaken for leaks.
    pub fn seal_baseline(&mut self) {
        self.initial = self.counts;
        self.ledger = Ledger::new();
    }

    #[inline(always)]
    pub fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h
    }

    #[inline(always)]
    pub fn idx(&self, x: i32, y: i32) -> usize {
        (y * self.w + x) as usize
    }

    #[inline(always)]
    pub fn get(&self, x: i32, y: i32) -> Cell {
        if self.in_bounds(x, y) {
            self.cells[self.idx(x, y)]
        } else {
            OOB_CELL
        }
    }

    #[inline(always)]
    pub fn mat_at(&self, x: i32, y: i32) -> MatId {
        cell::mat(self.get(x, y))
    }

    #[inline(always)]
    pub fn chunk_index(&self, x: i32, y: i32) -> usize {
        ((y / CHUNK) * self.cw + (x / CHUNK)) as usize
    }

    pub fn count_of(&self, m: MatId) -> i64 {
        self.counts[m as usize]
    }

    pub fn counts_snapshot(&self) -> [i64; 256] {
        self.counts
    }

    // ---- the three mutation primitives (see `ledger`) ----

    /// Primitive 1: conservative exchange. Counts unchanged, nothing ledgered.
    #[inline(always)]
    fn swap_cells(&mut self, i: usize, j: usize) {
        self.cells.swap(i, j);
    }

    /// Primitive 2: in-place transformation. Ledgered.
    #[inline]
    pub(crate) fn transform_at(&mut self, x: i32, y: i32, to: MatId) {
        let i = self.idx(x, y);
        let from = cell::mat(self.cells[i]);
        if from == to {
            return;
        }
        self.counts[from as usize] -= 1;
        self.counts[to as usize] += 1;
        self.ledger.transform(from, to);
        // A transformed cell keeps its variant so colour does not pop, but
        // loses momentum and payload: it is a different substance now.
        let c = self.cells[i];
        let c = cell::with_mat(c, to);
        let c = cell::with_vel(c, 0);
        self.cells[i] = cell::with_aux(c, 0);
        self.wake_around(x, y);
    }

    /// Primitive 3: external command. Ledgered.
    pub fn set_cell(&mut self, x: i32, y: i32, m: MatId) {
        if !self.in_bounds(x, y) {
            return;
        }
        let i = self.idx(x, y);
        let from = cell::mat(self.cells[i]);
        if from != m {
            self.counts[from as usize] -= 1;
            self.counts[m as usize] += 1;
            self.ledger.transform(from, m);
        }
        let v = crate::rng::keyed(self.seed, x, y, self.tick, crate::rng::stream::VARIANT) & 0xF;
        // New matter arrives at the temperature of the air around it. Leaving
        // it at zero would put every placed cell at 0 K and freeze the world.
        let t = (self.ambient[self.heat_grid.index(x, y)] >> heat::AMB_SHIFT).clamp(0, 255) as u32;
        let base = cell::with_variant(cell::with_mat(CELL_AIR, m), v);
        let pinned = material::info(m).pinned;
        self.cells[i] = cell::with_temp(base, if pinned != 0 { pinned as u32 } else { t });
        self.wake_around(x, y);
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, w: i32, h: i32, m: MatId) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                self.set_cell(x, y, m);
            }
        }
    }

    /// Wake every chunk whose cells could be reached from `(x, y)` within one
    /// tick's maximum travel. Conservative by design: over-waking costs one
    /// cheap sweep, under-waking silently freezes matter mid-air.
    ///
    /// Wakes raised *during* a sweep are deferred to the next tick. That is
    /// safe — matter travels at most `MAX_MOVE`, and this wakes everything
    /// within `MAX_MOVE`, so a chunk is always awake by the tick matter can
    /// actually reach it — and it is necessary, because waking a chunk resets
    /// the parity of its cells, which mid-sweep would clear the "already
    /// moved" marks of cells that just arrived there.
    #[inline]
    pub fn wake_around(&mut self, x: i32, y: i32) {
        let m = MAX_MOVE as i32;
        let cx0 = ((x - m).max(0) / CHUNK).min(self.cw - 1);
        let cx1 = ((x + m).max(0) / CHUNK).min(self.cw - 1);
        let cy0 = ((y - m).max(0) / CHUNK).min(self.chh - 1);
        let cy1 = ((y + m).max(0) / CHUNK).min(self.chh - 1);
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let i = (cy * self.cw + cx) as usize;
                if self.in_sweep {
                    self.pending_wake[i] = true;
                } else {
                    self.wake_now(i, (self.tick & 1) as u32);
                }
            }
        }
    }

    /// Bring a chunk into the awake set.
    ///
    /// A sleeping chunk's cells were not visited, so their parity bit is
    /// stale: with one bit, "stamped last tick" and "stamped an odd number of
    /// ticks ago" are indistinguishable, and a woken cell would be skipped
    /// for a tick. Stamping the whole chunk with `eligible` on the wake edge
    /// removes the ambiguity. It costs one pass per sleep cycle, not per tick.
    fn wake_now(&mut self, ci: usize, eligible: u32) {
        let was = self.chunks[ci].awake;
        self.chunks[ci].awake = true;
        self.chunks[ci].quiet = 0;
        if was {
            return;
        }
        let cx = (ci as i32 % self.cw) * CHUNK;
        let cy = (ci as i32 / self.cw) * CHUNK;
        for y in cy..(cy + CHUNK).min(self.h) {
            for x in cx..(cx + CHUNK).min(self.w) {
                let i = self.idx(x, y);
                self.cells[i] = cell::with_parity(self.cells[i], eligible);
            }
        }
    }

    pub fn wake_all(&mut self) {
        let eligible = (self.tick & 1) as u32;
        for i in 0..self.chunks.len() {
            self.wake_now(i, eligible);
        }
    }

    /// Record thermal work. A cell whose temperature is still moving is doing
    /// something, so its chunk must not sleep — otherwise sleeping would be
    /// observable, and heat would stop propagating into settled matter.
    /// Unlike a move this does not wake neighbours: heat crosses chunk
    /// boundaries through the ambient field, which raises its own wakes.
    #[inline(always)]
    pub(crate) fn note_thermal(&mut self, x: i32, y: i32) {
        let ci = self.chunk_index(x, y);
        self.chunks[ci].active += 1;
    }

    #[inline(always)]
    pub(crate) fn note_move(&mut self, x: i32, y: i32) {
        let ci = self.chunk_index(x, y);
        self.chunks[ci].active += 1;
        self.stats.moves += 1;
        self.wake_around(x, y);
    }

    /// Attempt to relocate the cell at `from` into `to`, subject to the
    /// density rule. Both endpoints are stamped with the current parity so
    /// neither moves again this tick.
    #[inline]
    pub(crate) fn try_move(&mut self, fx: i32, fy: i32, tx: i32, ty: i32, going_up: bool) -> bool {
        if !self.in_bounds(tx, ty) {
            return false;
        }
        let src = self.get(fx, fy);
        let dst = self.get(tx, ty);
        let mover = cell::mat(src);
        let target = cell::mat(dst);

        let ti = material::info(target);
        let allowed = match ti.class {
            Class::Empty => true,
            _ if !ti.is_displaceable() => false,
            _ => {
                let dm = material::density_of(mover);
                let dt = material::density_of(target);
                // Rising matter displaces what is heavier than it; falling
                // matter displaces what is lighter. Air is free either way,
                // handled by the Empty arm above, so nothing accelerates
                // differently through vacuum.
                let (hi, lo) = if going_up { (dt, dm) } else { (dm, dt) };
                if hi <= lo {
                    false
                } else {
                    crate::rng::keyed_chance(
                        self.seed,
                        fx,
                        fy,
                        self.tick,
                        crate::rng::stream::DENSITY_SWAP,
                        (hi - lo).min(material::RHO_SCALE),
                        material::RHO_SCALE,
                    )
                }
            }
        };
        if !allowed {
            return false;
        }

        let i = self.idx(fx, fy);
        let j = self.idx(tx, ty);
        self.swap_cells(i, j);

        let p = (self.tick & 1) as u32;
        self.cells[i] = cell::with_parity(self.cells[i], p);
        self.cells[j] = cell::with_parity(self.cells[j], p);

        self.note_move(fx, fy);
        self.note_move(tx, ty);
        true
    }

    /// True when `(x, y)` could accept the given material — used for the
    /// diagonal pinch rule, which stops grains squeezing through a corner
    /// gap between two solids.
    #[inline]
    pub(crate) fn passable_for(&self, x: i32, y: i32, mover: MatId) -> bool {
        if !self.in_bounds(x, y) {
            return false;
        }
        let target = cell::mat(self.get(x, y));
        let ti = material::info(target);
        match ti.class {
            Class::Empty => true,
            _ if !ti.is_displaceable() => false,
            _ => material::density_of(mover) > material::density_of(target),
        }
    }

    // ---- the tick ----

    pub fn step(&mut self) {
        self.tick += 1;
        let p = (self.tick & 1) as u32;
        self.stats.examined = 0;
        self.stats.moves = 0;
        self.stats.reactions = 0;
        for c in self.chunks.iter_mut() {
            c.active = 0;
        }

        self.in_sweep = true;

        let ltr = self.tick % 2 == 0;

        // Bottom-up over chunk rows, then bottom-up over the rows inside each
        // band: a falling column collapses in one tick rather than unzipping.
        let mut cols = std::mem::take(&mut self.scratch_cols);
        for cy in (0..self.chh).rev() {
            cols.clear();
            for cx in 0..self.cw {
                if self.chunks[(cy * self.cw + cx) as usize].awake {
                    cols.push(cx);
                }
            }
            if cols.is_empty() {
                continue;
            }
            if !ltr {
                cols.reverse();
            }

            let y_hi = ((cy + 1) * CHUNK - 1).min(self.h - 1);
            let y_lo = cy * CHUNK;
            for y in (y_lo..=y_hi).rev() {
                for &cx in cols.iter() {
                    let x_lo = cx * CHUNK;
                    let x_hi = ((cx + 1) * CHUNK - 1).min(self.w - 1);
                    if ltr {
                        for x in x_lo..=x_hi {
                            self.visit(x, y, p);
                        }
                    } else {
                        for x in (x_lo..=x_hi).rev() {
                            self.visit(x, y, p);
                        }
                    }
                }
            }
        }
        self.scratch_cols = cols;
        self.in_sweep = false;

        // Coarse temperature transport, on its own slower cadence. Runs after
        // the sweep so the wakes it raises land on the next tick, and over the
        // whole field including sleeping regions — heat has to be able to
        // propagate into an area that is not otherwise being visited.
        if self.tick % heat::HEAT_SUBSTEP == 0 {
            heat::coarse_step(self);
        }

        // Sleep decision, after all activity for the tick is known.
        for c in self.chunks.iter_mut() {
            if c.active > 0 {
                c.quiet = 0;
                c.awake = true;
            } else if c.awake {
                c.quiet = c.quiet.saturating_add(1);
                if c.quiet >= SLEEP_TICKS {
                    c.awake = false;
                }
            }
        }

        // Apply the wakes raised during the sweep, last, so the tick ends with
        // this queue empty.
        //
        // It has to be drained *here* rather than at the start of the next
        // tick: a snapshot is taken between ticks, and a queue that is still
        // full at that moment is authoritative state the format does not
        // carry — a loaded world would keep those chunks asleep and diverge
        // from one that never stopped. Draining now leaves nothing to save.
        // The eligibility stamp is the parity of the tick just finished, which
        // is exactly what a normally-visited cell carries, so those cells are
        // eligible on the next tick and the timing is unchanged.
        let eligible = (self.tick & 1) as u32;
        for i in 0..self.pending_wake.len() {
            if self.pending_wake[i] {
                self.pending_wake[i] = false;
                self.wake_now(i, eligible);
            }
        }

        self.stats.awake_chunks = self.chunks.iter().filter(|c| c.awake).count() as u32;
        debug_assert!(
            !self.pending_wake.iter().any(|&p| p),
            "pending wakes must not survive a tick boundary"
        );
    }

    #[inline]
    fn visit(&mut self, x: i32, y: i32, p: u32) {
        let c = self.get(x, y);
        let m = cell::mat(c);
        if m == material::AIR {
            return;
        }
        // Already acted this tick (moved here, or displaced into this spot).
        if cell::parity(c) == p {
            return;
        }
        self.stats.examined += 1;

        // Temperature first: it is fused into this visit rather than given a
        // pass of its own. A phase change consumes the turn, as a reaction does.
        let changed_phase = heat::cell_step(self, x, y, m);
        if !changed_phase && !crate::reaction::try_react(self, x, y, m) {
            match material::class_of(m) {
                Class::Powder => crate::movement::step_powder(self, x, y, m),
                Class::Liquid => crate::movement::step_liquid(self, x, y, m),
                Class::Gas => crate::movement::step_gas(self, x, y, m),
                _ => {}
            }
        }

        // Stamp even when nothing happened: a static or stuck cell has spent
        // its turn, which is what makes "displaced occupants don't also move"
        // true without a second bookkeeping structure.
        let i = self.idx(x, y);
        self.cells[i] = cell::with_parity(self.cells[i], p);
    }

    pub fn run(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.step();
        }
    }

    // ---- verification ----

    /// Rebuild the incremental counters from the cell plane. Only for load,
    /// where the cells arrive wholesale rather than through the primitives.
    pub fn resync_counts(&mut self) {
        self.counts = self.recount();
    }

    /// Full rescan, independent of the incremental counters.
    pub fn recount(&self) -> [i64; 256] {
        let mut c = [0i64; 256];
        for &w in self.cells.iter() {
            c[cell::mat(w) as usize] += 1;
        }
        c
    }

    /// The conservation identity from `ledger`. Returns the offending
    /// materials rather than a bool so failures are diagnosable.
    pub fn conservation_errors(&self) -> Vec<(MatId, i64, i64)> {
        let actual = self.recount();
        let mut bad = Vec::new();
        for (m, &got) in actual.iter().enumerate() {
            let expect = self.initial[m] + self.ledger.net(m as MatId);
            if got != expect {
                bad.push((m as MatId, got, expect));
            }
        }
        bad
    }

    /// Incremental counters must agree with a full rescan, or the mutation
    /// primitives have been bypassed somewhere.
    pub fn counter_drift(&self) -> Vec<(MatId, i64, i64)> {
        let actual = self.recount();
        let mut bad = Vec::new();
        for (m, &got) in actual.iter().enumerate() {
            if got != self.counts[m] {
                bad.push((m as MatId, got, self.counts[m]));
            }
        }
        bad
    }

    /// Wake requests raised during the last sweep and not yet applied. This
    /// must be zero at every tick boundary — see `step`.
    pub fn pending_wake_count(&self) -> usize {
        self.pending_wake.iter().filter(|&&p| p).count()
    }

    pub fn awake_chunks(&self) -> usize {
        self.chunks.iter().filter(|c| c.awake).count()
    }

    pub fn is_asleep(&self) -> bool {
        self.chunks.iter().all(|c| !c.awake)
    }
}
