//! Cell plane to pixels.
//!
//! Deliberately trivial: one palette lookup per cell into a reusable buffer.
//! Rendering must never touch simulation state, so this takes `&World`.

use sim_core::material;
use sim_core::World;

/// Fill `buf` with 0x00RRGGBB pixels for the whole world.
/// Only the live viewer consumes this; the PPM path below is what the
/// headless build uses.
#[cfg(feature = "window")]
pub fn draw(w: &World, buf: &mut Vec<u32>) {
    buf.clear();
    buf.reserve((w.w * w.h) as usize);
    for &c in w.cells.iter() {
        let [r, g, b] = material::color_of(c);
        buf.push(((r as u32) << 16) | ((g as u32) << 8) | b as u32);
    }
}

/// Binary PPM (P6). Enough to eyeball a run on a machine with no display,
/// and readable by every image tool without pulling in an encoder crate.
pub fn to_ppm(w: &World) -> Vec<u8> {
    let mut out = Vec::with_capacity((w.w * w.h * 3) as usize + 32);
    out.extend_from_slice(format!("P6\n{} {}\n255\n", w.w, w.h).as_bytes());
    for &c in w.cells.iter() {
        out.extend_from_slice(&material::color_of(c));
    }
    out
}
