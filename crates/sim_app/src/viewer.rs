//! Live viewer.
//!
//! Only compiled with `--features window`. Uses a deliberately small slice of
//! the windowing API (open, key-down, mouse position, blit) so it does not
//! break when the backend crate shifts its surface.

use crate::render;
use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use sim_core::material::{self, PALETTE};
use sim_core::scene::{self, Scene};
use sim_core::world_hash;
use std::time::{Duration, Instant};

const KEYS: [Key; 12] = [
    Key::Key1,
    Key::Key2,
    Key::Key3,
    Key::Key4,
    Key::Key5,
    Key::Key6,
    Key::Key7,
    Key::Key8,
    Key::Key9,
    Key::Key0,
    Key::Minus,
    Key::Equal,
];

pub fn run(sc: Scene, width: i32, height: i32, seed: u32) -> i32 {
    let mut w = scene::build(sc, width, height, seed);
    let mut released = false;

    let mut win = match Window::new(
        "dustries — sim",
        width as usize,
        height as usize,
        WindowOptions {
            resize: false,
            ..WindowOptions::default()
        },
    ) {
        Ok(win) => win,
        Err(e) => {
            eprintln!("could not open a window: {e}");
            return 1;
        }
    };

    let mut buf: Vec<u32> = Vec::new();
    let mut brush: i32 = 4;
    let mut sel: usize = 1; // sand
    let mut paused = false;
    let mut prev_keys = [false; 8];
    let frame = Duration::from_micros(1_000_000 / 60);

    println!(
        "keys: 1-9,0,-,= material | space pause | . step | r reset | \
         x release shelf | [ ] brush | esc quit\nmaterials: {}",
        PALETTE
            .iter()
            .enumerate()
            .map(|(i, m)| format!("{}={}", i + 1, material::info(*m).name))
            .collect::<Vec<_>>()
            .join(" ")
    );

    while win.is_open() && !win.is_key_down(Key::Escape) {
        let t0 = Instant::now();

        for (i, k) in KEYS.iter().enumerate() {
            if win.is_key_down(*k) && i < PALETTE.len() {
                sel = i;
            }
        }
        if win.is_key_down(Key::LeftBracket) {
            brush = (brush - 1).max(1);
        }
        if win.is_key_down(Key::RightBracket) {
            brush = (brush + 1).min(64);
        }

        // Edge-triggered actions.
        let now = [
            win.is_key_down(Key::Space),
            win.is_key_down(Key::Period),
            win.is_key_down(Key::R),
            win.is_key_down(Key::X),
            false,
            false,
            false,
            false,
        ];
        if now[0] && !prev_keys[0] {
            paused = !paused;
        }
        let stepped = now[1] && !prev_keys[1];
        if now[2] && !prev_keys[2] {
            w = scene::build(sc, width, height, seed);
            released = false;
        }
        if now[3] && !prev_keys[3] && !released {
            scene::release(sc, &mut w);
            released = true;
        }
        prev_keys = now;

        if let Some((mx, my)) = win.get_mouse_pos(MouseMode::Discard) {
            let paint = if win.get_mouse_down(MouseButton::Left) {
                Some(PALETTE[sel])
            } else if win.get_mouse_down(MouseButton::Right) {
                Some(material::AIR)
            } else {
                None
            };
            if let Some(m) = paint {
                let (cx, cy) = (mx as i32, my as i32);
                for dy in -brush..=brush {
                    for dx in -brush..=brush {
                        if dx * dx + dy * dy <= brush * brush {
                            w.set_cell(cx + dx, cy + dy, m);
                        }
                    }
                }
            }
        }

        if !paused || stepped {
            w.step();
        }

        render::draw(&w, &mut buf);
        if win
            .update_with_buffer(&buf, width as usize, height as usize)
            .is_err()
        {
            return 1;
        }

        if w.tick % 60 == 0 {
            let errs = w.conservation_errors().len();
            win.set_title(&format!(
                "dustries — {} | tick {} | awake {}/{} | brush {} {} | hash {:016x}{}",
                sc.name(),
                w.tick,
                w.awake_chunks(),
                w.chunks.len(),
                brush,
                material::info(PALETTE[sel]).name,
                world_hash(&w),
                if errs == 0 {
                    String::new()
                } else {
                    format!(" | LEAK x{errs}")
                }
            ));
        }

        if let Some(rest) = frame.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    0
}
