//! The black hole that turns. What never changes is worked out once per pixel, so a frame is only table lookups.

use std::f32::consts::TAU;

pub type Rgb = [f32; 3];

/// From the darkest to the brightest part.
pub type Ramp = [Rgb; 5];

pub const fn hex(v: u32) -> Rgb {
    [(v >> 16) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32]
}

pub fn mix(ramp: &[Rgb], light: f32) -> [u8; 3] {
    let v = light.clamp(0.0, 1.0) * (ramp.len() - 1) as f32;
    let i = (v as usize).min(ramp.len() - 2);
    std::array::from_fn(|k| (ramp[i][k] + (ramp[i + 1][k] - ramp[i][k]) * (v - i as f32)) as u8)
}

pub const LEVELS: usize = 512;
/// Steps of a turn. With few of them the hole would jump, now that it is drawn 60 times per second.
const TURN: usize = 4096;
/// Size of the scene; the hole has a radius of 13.
pub const WIDTH: f32 = 124.0;
pub const HEIGHT: f32 = 56.0;

struct Point {
    at: u32,
    disk: f32,
    halo: f32,
    phases: [u16; 3],
    /// In front of the hole, where there is nothing to see through.
    solid: bool,
}

pub struct Disc {
    pub width: u32,
    pub height: u32,
    points: Vec<Point>,
    /// Pixels of the hole itself.
    dark: Vec<u32>,
    ink: Vec<[u8; 4]>,
    sine: Vec<f32>,
}

impl Disc {
    pub fn new(width: u32, ramp: &Ramp) -> Self {
        let unit = width as f32 / WIDTH;
        let height = (HEIGHT * unit) as u32;
        let (sin, cos) = 0.16f32.sin_cos();
        let phase = |angle: f32| ((angle / TAU * TURN as f32) as i32).rem_euclid(TURN as i32) as u16;
        let (mut points, mut dark) = (Vec::new(), Vec::new());
        for at in 0..width * height {
            let dx = ((at % width) as f32 + 0.5) / unit - WIDTH / 2.0;
            let dy = ((at / width) as f32 + 0.5) / unit - HEIGHT / 2.0;
            let r = dx.hypot(dy);
            let (px, py) = (dx * cos - dy * sin, (dx * sin + dy * cos) / 0.19);
            let solid = r < 13.2;
            if solid {
                dark.push(at);
            }
            if r < 13.0 && py < 0.0 {
                continue;
            }
            let side = 1.0 - 0.6 * px / r.max(1.0);
            let (flat, angle) = (px.hypot(py), py.atan2(px));
            let disk = if flat > 15.5 && flat < 58.0 {
                (15.5 / flat).powf(1.15) * side * ((58.0 - flat) / 14.0).min(1.0) * 1.15
            } else {
                0.0
            };
            let under = if dy < 0.0 { 1.0 } else { 0.6 };
            let halo = if r > 13.0 { ((13.4 - r) / 2.9).exp().min(1.0) * side * under } else { 0.0 };
            if disk > 0.03 || halo > 0.03 {
                let phases =
                    [phase(3.0 * angle + flat * 0.42), phase(7.0 * angle - flat * 0.9), phase(5.0 * dy.atan2(dx) + r)];
                points.push(Point { at, disk, halo, phases, solid });
            }
        }
        let sine = (0..TURN).map(|i| (i as f32 / TURN as f32 * TAU).sin()).collect();
        let mut disc = Self { width, height, points, dark, ink: Vec::new(), sine };
        disc.tint(ramp);
        disc
    }

    pub fn tint(&mut self, ramp: &Ramp) {
        let level = |i: usize| {
            let light = i as f32 / 400.0;
            let [r, g, b] = mix(ramp, light);
            [r, g, b, ((light - 0.03) * 700.0).clamp(0.0, 255.0) as u8]
        };
        self.ink = (0..LEVELS).map(level).collect();
    }

    /// `time` goes from 0 to 1 in one turn. The pixels must start clear.
    pub fn paint(&self, pixels: &mut [[u8; 4]], time: f32) {
        self.fill(pixels, time, &self.ink, [5, 3, 4, 255], |[r, g, b, _]| [r, g, b, 255]);
    }

    /// The same with any kind of color. `ink` goes from the darkest to the brightest.
    pub fn fill<T: Copy>(&self, pixels: &mut [T], time: f32, ink: &[T], dark: T, solid: impl Fn(T) -> T) {
        for at in &self.dark {
            pixels[*at as usize] = dark;
        }
        let t = (time.fract() * TURN as f32) as usize;
        let wave = |phase: u16, turns: usize| self.sine[(usize::from(phase) + turns * t) % TURN];
        for point in &self.points {
            let [a, b, c] = point.phases;
            // Going back two or three turns is the same as going ahead the rest of the way.
            let disk = point.disk * (0.66 + 0.2 * wave(a, TURN - 2) + 0.14 * wave(b, TURN - 3));
            let halo = point.halo * (0.8 + 0.2 * wave(c, 2));
            let ink = ink[((disk.max(halo) * 400.0) as usize).min(LEVELS - 1)];
            pixels[point.at as usize] = if point.solid { solid(ink) } else { ink };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::THEMES;

    #[test]
    fn the_hole_is_dark_and_the_disc_turns() {
        let disc = Disc::new(248, &THEMES[0].ramp);
        let draw = |time| {
            let mut pixels = vec![[0; 4]; (disc.width * disc.height) as usize];
            disc.paint(&mut pixels, time);
            pixels
        };
        let first = draw(0.0);
        let middle = ((disc.height / 2 - 12) * disc.width + disc.width / 2) as usize;
        assert_eq!(first[middle], [5, 3, 4, 255]);
        assert_eq!(first[0][3], 0, "the corners must be see-through");
        assert_ne!(first, draw(0.3));
        assert_eq!(first, draw(1.0), "a full turn must end where it started");
    }
}
