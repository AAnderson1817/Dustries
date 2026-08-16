//! A deterministic cellular-material kernel.
//!
//! Design commitments, in the order they matter:
//!
//! 1. **Determinism is structural, not aspirational.** Randomness is keyed on
//!    `(seed, x, y, tick, stream)` rather than drawn from a stream, so the
//!    result never depends on traversal order — which is what makes adding
//!    threads later a scheduling change rather than a behavioural one.
//! 2. **Mass is audited every tick.** Three mutation primitives, one identity
//!    (`count == initial + created - destroyed`), checked in tests.
//! 3. **Integer arithmetic only.** No float enters authoritative state.
//! 4. **No dependencies.** The kernel does not know what a window is.
//!
//! ```
//! use sim_core::{material, World};
//! let mut w = World::new(128, 128, 0xC0FFEE);
//! w.fill_rect(0, 127, 128, 1, material::BEDROCK);
//! w.fill_rect(60, 10, 8, 8, material::SAND);
//! w.seal_baseline();
//! w.run(400);
//! assert_eq!(w.count_of(material::SAND), 64);
//! assert!(w.conservation_errors().is_empty());
//! ```

pub mod cell;
pub mod hash;
pub mod heat;
pub mod ledger;
pub mod material;
pub mod movement;
pub mod reaction;
pub mod rng;
pub mod scene;
pub mod snapshot;
pub mod world;

pub use hash::world_hash;
pub use ledger::Ledger;
pub use material::{Class, MatId, Material};
pub use world::{World, CHUNK, SLEEP_TICKS};

/// Simulation rate the tuning constants assume. The kernel itself is
/// frame-rate agnostic; this is the number the timing constants were chosen
/// against.
pub const TICK_HZ: u32 = 60;
