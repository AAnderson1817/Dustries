//! Canonical, versioned snapshots.
//!
//! The format is byte-explicit: fixed magic, little-endian integers, chunks
//! and runs in a fixed order. Nothing is serialised from a hash map, so the
//! bytes for a given state are the same on every machine and every run.
//!
//! The whole cell word is stored, including velocity, parity, and flow
//! direction. A cheaper tier could drop those and rebuild them, but then a
//! reloaded world would resume on a slightly different trajectory — and
//! "load and keep ticking matches an uninterrupted run" is exactly the
//! property this kernel exists to guarantee.

use crate::cell::Cell;
use crate::ledger::Ledger;
use crate::world::{ChunkMeta, World, SLEEP_TICKS};

const MAGIC: &[u8; 8] = b"DUSTSNP1";
pub const FORMAT_VERSION: u32 = 2;

#[derive(Debug, PartialEq, Eq)]
pub enum SnapshotError {
    BadMagic,
    UnsupportedVersion(u32),
    Truncated,
    Corrupt(&'static str),
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotError::BadMagic => write!(f, "not a snapshot file"),
            SnapshotError::UnsupportedVersion(v) => {
                write!(f, "snapshot version {v} is newer than this build supports")
            }
            SnapshotError::Truncated => write!(f, "snapshot ends mid-record"),
            SnapshotError::Corrupt(w) => write!(f, "snapshot is corrupt: {w}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SnapshotError> {
        // Checked in one place so no read path can index out of bounds.
        if self.p + n > self.b.len() {
            return Err(SnapshotError::Truncated);
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, SnapshotError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, SnapshotError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, SnapshotError> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, SnapshotError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, SnapshotError> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

pub fn save(w: &World) -> Vec<u8> {
    let mut o = Writer(Vec::with_capacity(w.cells.len()));
    o.0.extend_from_slice(MAGIC);
    o.u32(FORMAT_VERSION);
    o.u32(w.seed);
    o.u64(w.tick);
    o.i32(w.w);
    o.i32(w.h);

    for m in 0..256 {
        o.i64(w.initial[m]);
    }
    for m in 0..256u32 {
        o.i64(w.ledger.created_of(m as u8));
        o.i64(w.ledger.destroyed_of(m as u8));
    }

    o.i32(w.climate_k8);
    o.u32(w.ambient.len() as u32);
    for &a in w.ambient.iter() {
        o.i32(a);
    }

    o.u32(w.chunks.len() as u32);
    for c in w.chunks.iter() {
        o.u8(c.awake as u8);
        o.u8(c.quiet);
    }

    // Run-length encode the cell plane. Settled terrain is enormously
    // repetitive; churned regions degrade to one run per cell, which is the
    // documented worst case rather than a surprise.
    let mut runs: Vec<(Cell, u32)> = Vec::new();
    for &c in w.cells.iter() {
        match runs.last_mut() {
            Some((v, n)) if *v == c && *n < u32::MAX => *n += 1,
            _ => runs.push((c, 1)),
        }
    }
    o.u32(runs.len() as u32);
    for (v, n) in runs {
        o.u32(v);
        o.u32(n);
    }

    let sum = crate::hash::world_hash(w);
    o.u64(sum);
    o.0
}

pub fn load(bytes: &[u8]) -> Result<World, SnapshotError> {
    let mut r = Reader { b: bytes, p: 0 };
    if r.take(8)? != MAGIC {
        return Err(SnapshotError::BadMagic);
    }
    let ver = r.u32()?;
    if ver != FORMAT_VERSION {
        return Err(SnapshotError::UnsupportedVersion(ver));
    }
    let seed = r.u32()?;
    let tick = r.u64()?;
    let width = r.i32()?;
    let height = r.i32()?;
    if width <= 0 || height <= 0 || (width as i64) * (height as i64) > 1 << 30 {
        return Err(SnapshotError::Corrupt("implausible dimensions"));
    }

    let mut world = World::new(width, height, seed);
    world.tick = tick;

    let mut initial = [0i64; 256];
    for slot in initial.iter_mut() {
        *slot = r.i64()?;
    }
    let mut led = Ledger::new();
    for m in 0..256u32 {
        let c = r.i64()?;
        let d = r.i64()?;
        if c < 0 || d < 0 {
            return Err(SnapshotError::Corrupt("negative ledger entry"));
        }
        led.create(m as u8, c);
        led.destroy(m as u8, d);
    }

    let climate = r.i32()?;
    if !(0..=255).contains(&climate) {
        return Err(SnapshotError::Corrupt("climate out of range"));
    }
    let nambient = r.u32()? as usize;
    if nambient != world.ambient.len() {
        return Err(SnapshotError::Corrupt(
            "ambient field size does not match dimensions",
        ));
    }
    let mut ambient = Vec::with_capacity(nambient);
    for _ in 0..nambient {
        ambient.push(r.i32()?);
    }

    let nchunks = r.u32()? as usize;
    if nchunks != world.chunks.len() {
        return Err(SnapshotError::Corrupt(
            "chunk count does not match dimensions",
        ));
    }
    let mut chunks = Vec::with_capacity(nchunks);
    for _ in 0..nchunks {
        let awake = r.u8()? != 0;
        let quiet = r.u8()?;
        if quiet > SLEEP_TICKS {
            return Err(SnapshotError::Corrupt("quiet counter out of range"));
        }
        chunks.push(ChunkMeta {
            awake,
            quiet,
            active: 0,
        });
    }

    let nruns = r.u32()? as usize;
    let total = (width as usize) * (height as usize);
    if nruns > total {
        return Err(SnapshotError::Corrupt("more runs than cells"));
    }
    let mut cells = Vec::with_capacity(total);
    for _ in 0..nruns {
        let v = r.u32()?;
        let n = r.u32()? as usize;
        if n == 0 || cells.len() + n > total {
            return Err(SnapshotError::Corrupt("run overflows the cell plane"));
        }
        cells.resize(cells.len() + n, v);
    }
    if cells.len() != total {
        return Err(SnapshotError::Corrupt("runs do not cover the cell plane"));
    }

    let expect = r.u64()?;

    world.cells = cells;
    world.climate_k8 = climate;
    world.ambient = ambient;
    world.chunks = chunks;
    world.initial = initial;
    world.ledger = led;
    world.resync_counts();

    if crate::hash::world_hash(&world) != expect {
        return Err(SnapshotError::Corrupt("state hash mismatch"));
    }
    Ok(world)
}
