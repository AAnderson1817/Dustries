//! Cell plane to pixels.
//!
//! Deliberately trivial: one palette lookup per cell into a reusable buffer.
//! Rendering must never touch simulation state, so this takes `&World`.

use sim_core::material;
use sim_core::{cell, heat, World};

/// False-colour ramp for a temperature in kelvin: deep blue through grey to
/// orange-white. Anchored on the freezing and boiling points of water so the
/// interesting band is where the eye can read it.
fn thermal_color(k: i32) -> [u8; 3] {
    const COLD: i32 = 200;
    const HOT: i32 = 700;
    let t = ((k - COLD) * 255 / (HOT - COLD)).clamp(0, 255) as u8;
    let f = t as i32;
    [
        (40 + f * 215 / 255) as u8,
        (60 + f * 120 / 255).min(255) as u8,
        (170 - f * 150 / 255).max(0) as u8,
    ]
}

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

/// The same frame as a temperature map: solid cells show their own
/// temperature, empty space shows the ambient field behind it.
pub fn to_ppm_heat(w: &World) -> Vec<u8> {
    let mut out = Vec::with_capacity((w.w * w.h * 3) as usize + 32);
    out.extend_from_slice(format!("P6\n{} {}\n255\n", w.w, w.h).as_bytes());
    for y in 0..w.h {
        for x in 0..w.w {
            let c = w.get(x, y);
            let k = if cell::mat(c) == material::AIR {
                heat::ambient_k(w, x, y)
            } else {
                cell::temp(c) as i32 * 8
            };
            out.extend_from_slice(&thermal_color(k));
        }
    }
    out
}
