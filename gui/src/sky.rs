//! The opening screen: the name written with code, which a black hole bends as a real one bends light.

use std::time::Duration;

use fontdue::{Font, FontSettings};
use kern_cli::tui::art::noise;

use crate::disc::{Disc, Ramp, WIDTH, mix};

pub const CODE: &[u8] = b"fn{}=>let;if()match&self.0x1f[]<T>::mut|return";
/// One letter of the code, in points of the screen.
const CELL: (f32, f32) = (6.0, 10.0);
/// How long the code takes to move by one letter towards the hole.
const FLOW: Duration = Duration::from_millis(260);
pub const SPIN: Duration = Duration::from_secs(7);
const FALLING: usize = 16;

/// A letter that came loose and falls in.
struct Bit {
    distance: f32,
    angle: f32,
    age: f32,
    letter: u8,
}

/// What the window shows of a loose letter.
pub struct Loose {
    pub x: f32,
    pub y: f32,
    pub letter: char,
    pub color: [u8; 3],
    pub opacity: f32,
}

pub struct Sky {
    pub width: f32,
    pub height: f32,
    scale: f32,
    ramp: Ramp,
    /// Radius of the hole.
    pub radius: f32,
    pub disc: Disc,
    /// Where the hole rests, where it is and where it is going.
    rest: (f32, f32),
    pub at: (f32, f32),
    to: (f32, f32),
    /// How much of the name has arrived, from 0 to 1.
    pub grown: f32,
    leaving: bool,
    /// The name, one byte for each pixel.
    word: Vec<u8>,
    /// Each letter of the code, drawn once.
    letters: Vec<Vec<u8>>,
    cell: (usize, usize),
    bits: Vec<Bit>,
    clock: Duration,
    /// How far the code had moved when it was last drawn, in pixels.
    drawn: Option<usize>,
    seed: u32,
}

impl Sky {
    pub fn new(width: f32, height: f32, scale: f32, ramp: Ramp) -> Self {
        let radius = (width * 0.046).min(height * 0.12).clamp(24.0, 60.0);
        let pixels = |points: f32| (points * scale).round().max(1.0) as usize;
        let (w, h) = (pixels(width), pixels(height));

        let name = font(include_bytes!("../ui/fonts/KernDisplay.ttf"));
        let advance = |size: f32| "KERN".chars().map(|c| name.metrics(c, size).advance_width).sum::<f32>();
        let size = (width * 0.68 / advance(1.0)).min(height * 0.5 / 0.7) * scale;
        let middle = height * 0.54;
        let start = w as f32 / 2.0 - radius * 1.7 * scale - advance(size) / 2.0;
        let mut word = vec![0; w * h];
        let mut x = start;
        for letter in "KERN".chars() {
            let (shape, bytes) = name.rasterize(letter, size);
            let left = (x + shape.xmin as f32) as i32;
            let top = (middle * scale + size * 0.35) as i32 - shape.height as i32 - shape.ymin;
            for (i, byte) in bytes.iter().enumerate() {
                let (px, py) = (left + (i % shape.width) as i32, top + (i / shape.width) as i32);
                if (0..w as i32).contains(&px) && (0..h as i32).contains(&py) {
                    word[py as usize * w + px as usize] = *byte;
                }
            }
            x += shape.advance_width;
        }

        let cell = (pixels(CELL.0), pixels(CELL.1));
        let mono = font(include_bytes!("../ui/fonts/JetBrainsMono.ttf"));
        let rest = (x / scale + radius * 2.1, middle);
        Self {
            width,
            height,
            scale,
            ramp,
            radius,
            disc: Disc::new(((WIDTH / 13.0 * radius * scale) as u32).min(620), &ramp),
            rest,
            at: rest,
            to: rest,
            grown: 0.0,
            leaving: false,
            word,
            letters: CODE.iter().map(|letter| glyph(&mono, *letter, cell)).collect(),
            cell,
            bits: Vec::new(),
            clock: Duration::ZERO,
            drawn: None,
            seed: 7,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        let pixels = |points: f32| (points * self.scale).round().max(1.0) as u32;
        (pixels(self.width), pixels(self.height))
    }

    pub fn tint(&mut self, ramp: Ramp) {
        self.ramp = ramp;
        self.disc.tint(&ramp);
        self.drawn = None;
    }

    /// The hole follows the pointer.
    pub fn pull(&mut self, x: f32, y: f32) {
        self.to = (x, y);
    }

    pub fn release(&mut self) {
        self.to = self.rest;
    }

    pub fn replay(&mut self) {
        (self.grown, self.leaving) = (0.0, false);
    }

    /// The hole takes the name away.
    pub fn swallow(&mut self) {
        self.leaving = true;
    }

    pub fn swallowed(&self) -> bool {
        self.leaving && self.grown == 0.0
    }

    pub fn time(&self) -> f32 {
        (self.clock.as_secs_f32() / SPIN.as_secs_f32()).fract()
    }

    /// Size of the hole, which arrives before the name.
    pub fn body(&self) -> f32 {
        if self.leaving { (0.25 + self.grown).min(1.0) } else { (self.grown * 4.5).min(1.0) }
    }

    /// Goes ahead in time. Returns whether the name has to be drawn again.
    pub fn step(&mut self, passed: Duration) -> bool {
        self.clock += passed;
        let seconds = passed.as_secs_f32();
        let goal = if self.leaving { 0.0 } else { 1.0 };
        let changing = self.grown != goal;
        self.grown = (self.grown + if self.leaving { -seconds / 0.62 } else { seconds / 1.9 }).clamp(0.0, 1.0);
        let pull = 1.0 - (-seconds / 0.13).exp();
        let left = (self.to.0 - self.at.0, self.to.1 - self.at.1);
        self.at = (self.at.0 + left.0 * pull, self.at.1 + left.1 * pull);
        self.fall(seconds);
        let moving = changing || left.0.hypot(left.1) > 0.4;
        let flowed = self.flowed();
        let due = self.drawn != Some(flowed);
        self.drawn = Some(flowed);
        moving || due
    }

    /// Whether the name is still arriving or leaving.
    pub fn changing(&self) -> bool {
        self.leaving || self.grown < 1.0
    }

    fn flowed(&self) -> usize {
        (self.clock.as_secs_f64() / FLOW.as_secs_f64() * self.cell.0 as f64) as usize
    }

    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed & 0xffff) as f32 / 65535.0
    }

    fn fall(&mut self, seconds: f32) {
        if self.grown < 1.0 {
            self.bits.clear();
            return;
        }
        if self.bits.len() < FALLING && self.random() < seconds / 0.26 {
            for _ in 0..40 {
                let (x, y) = (self.random() * self.width, self.random() * self.height);
                if self.inside(x, y) {
                    let (dx, dy) = (x - self.at.0, y - self.at.1);
                    let letter = CODE[(self.random() * (CODE.len() - 1) as f32) as usize];
                    self.bits.push(Bit { distance: dx.hypot(dy), angle: dy.atan2(dx), age: 0.0, letter });
                    break;
                }
            }
        }
        let radius = self.radius;
        for bit in &mut self.bits {
            bit.age += seconds;
            bit.distance -= seconds * (14.0 + radius * radius * 1.6 / bit.distance);
            bit.angle += seconds * 5.0 * (radius / bit.distance).powf(1.2);
        }
        self.bits.retain(|bit| bit.distance > radius);
    }

    pub fn loose(&self) -> impl Iterator<Item = Loose> {
        self.bits.iter().map(|bit| Loose {
            x: self.at.0 + bit.distance * bit.angle.cos(),
            y: self.at.1 + bit.distance * bit.angle.sin(),
            letter: bit.letter.into(),
            color: mix(&self.ramp, 0.6 + 0.4 * (self.radius / bit.distance).min(1.0)),
            opacity: (bit.age / 0.7).min(1.0),
        })
    }

    fn inside(&self, x: f32, y: f32) -> bool {
        let (w, h) = self.size();
        let (px, py) = (x * self.scale, y * self.scale);
        (0.0..w as f32).contains(&px)
            && (0.0..h as f32).contains(&py)
            && self.word[py as usize * w as usize + px as usize] > 100
    }

    /// Every letter of the name at rest: its middle in pixels, and which one it is.
    pub fn cells(&self) -> Vec<(f32, f32, usize)> {
        let (w, h) = self.size();
        let (cw, ch) = self.cell;
        let turned = CODE.len() - (self.flowed() / cw) % CODE.len();
        let mut cells = Vec::new();
        for row in 0..(h as usize).div_ceil(ch) {
            for column in 0..(w as usize).div_ceil(cw) {
                let (x, y) = ((column as f32 + 0.5) * cw as f32, (row as f32 + 0.5) * ch as f32);
                let (dx, dy) = (x / self.scale - self.rest.0, y / self.scale - self.rest.1);
                let r = dx.hypot(dy);
                let bend = 1.0 - (self.radius * 1.55 / r).powi(2);
                if r >= self.radius * 0.9 && self.inside(self.rest.0 + dx * bend, self.rest.1 + dy * bend) {
                    cells.push((x, y, (column + row * 17 + turned) % CODE.len()));
                }
            }
        }
        cells
    }

    /// Where the hole rests and its radius, in pixels.
    pub fn hole(&self) -> (f32, f32, f32) {
        (self.rest.0 * self.scale, self.rest.1 * self.scale, self.radius * self.scale)
    }

    /// Width and height of a letter, in pixels.
    pub fn cell(&self) -> (usize, usize) {
        self.cell
    }

    pub fn draw(&self, pixels: &mut [[u8; 3]]) {
        let night = [5, 3, 4];
        pixels.fill(night);
        let (w, h) = self.size();
        let (body, reach) = (self.body(), self.radius * 1.55);
        let k = self.grown;
        let grow = if self.leaving { k * k } else { 1.0 - (1.0 - ((k - 0.22) / 0.78).max(0.0)).powi(3) };
        let shade = mix(&self.ramp, 0.19);
        let (cw, ch) = self.cell;
        // Whole letters, and the pixels that are left.
        let (flow, slide) = (self.flowed() / cw, self.flowed() % cw);
        for row in 0..(h as usize).div_ceil(ch) {
            for column in 0..(w as usize).div_ceil(cw) {
                let x = (column as f32 + 0.5) * cw as f32 / self.scale;
                let y = (row as f32 + 0.5) * ch as f32 / self.scale;
                let (dx, dy) = (x - self.at.0, y - self.at.1);
                let r = dx.hypot(dy);
                if r < self.radius * 0.9 {
                    continue;
                }
                // Light that passes near the hole comes from somewhere else.
                let bend = 1.0 - (reach * body).powi(2) / (r * r);
                let (sin, cos) = ((1.0 - grow) * (3.2 + self.radius * 5.0 / r)).sin_cos();
                let far = bend / grow.max(0.02);
                let from = (self.at.0 + (dx * cos - dy * sin) * far, self.at.1 + (dx * sin + dy * cos) * far);
                if self.inside(from.0, from.1) {
                    let near = (-(r - self.radius) / (self.radius * 2.6)).exp();
                    // The shape stays and the code runs inside it: each cell shows the end of one letter and the
                    // start of the next.
                    let turned = CODE.len() - flow % CODE.len();
                    let letter = |back: usize| {
                        let letter = &self.letters[(column + row * 17 + turned + CODE.len() - back) % CODE.len()];
                        let dust = noise((column + (1 << 20)).wrapping_sub(flow + back) as i32, row as i32);
                        (letter, mix(&self.ramp, (23.0 + near * 12.0 + dust * 5.0) / 40.0 + 0.08))
                    };
                    self.put(pixels, (column * cw, row * ch), shade, slide, [letter(1), letter(0)]);
                } else if noise(column as i32, row as i32) > 0.988 - (1.0 - grow) * 0.05 {
                    let at = (row * ch + ch - 2) * w as usize + column * cw + cw / 2;
                    if let Some(pixel) = pixels.get_mut(at) {
                        *pixel = mix(&self.ramp, 0.3);
                    }
                }
            }
        }
    }

    /// Fills a cell with the letter that leaves it and the one that arrives, `slide` pixels ahead.
    fn put(
        &self,
        pixels: &mut [[u8; 3]],
        at: (usize, usize),
        back: [u8; 3],
        slide: usize,
        letters: [(&Vec<u8>, [u8; 3]); 2],
    ) {
        let (w, h) = self.size();
        for y in 0..self.cell.1.min((h as usize).saturating_sub(at.1)) {
            for x in 0..self.cell.0.min((w as usize).saturating_sub(at.0)) {
                let from = x + self.cell.0 - slide;
                let (letter, ink) = letters[from / self.cell.0];
                let k = u32::from(letter[y * self.cell.0 + from % self.cell.0]);
                pixels[(at.1 + y) * w as usize + at.0 + x] =
                    std::array::from_fn(|i| ((u32::from(back[i]) * (255 - k) + u32::from(ink[i]) * k) / 255) as u8);
            }
        }
    }
}

pub fn font(bytes: &'static [u8]) -> Font {
    Font::from_bytes(bytes, FontSettings::default()).expect("a font that comes with Kern")
}

/// A letter in the middle of its cell.
fn glyph(font: &Font, letter: u8, cell: (usize, usize)) -> Vec<u8> {
    let size = cell.1 as f32;
    let (shape, bytes) = font.rasterize(letter.into(), size);
    let mut out = vec![0; cell.0 * cell.1];
    let left = (cell.0 as i32 - shape.width as i32) / 2;
    let top = (size * 0.8) as i32 - shape.height as i32 - shape.ymin;
    for (i, byte) in bytes.iter().enumerate() {
        let (x, y) = (left + (i % shape.width) as i32, top + (i / shape.width) as i32);
        if (0..cell.0 as i32).contains(&x) && (0..cell.1 as i32).contains(&y) {
            out[y as usize * cell.0 + x as usize] = *byte;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::THEMES;

    #[test]
    fn the_name_arrives_bends_and_leaves() {
        let mut sky = Sky::new(900.0, 420.0, 1.0, THEMES[0].ramp);
        let step = Duration::from_millis(40);
        let light = |sky: &Sky| {
            let (w, h) = sky.size();
            let mut pixels = vec![[0; 3]; (w * h) as usize];
            sky.draw(&mut pixels);
            pixels.iter().filter(|pixel| pixel[0] > 60).count()
        };
        for _ in 0..60 {
            sky.step(step);
        }
        assert_eq!(sky.grown, 1.0);
        assert!(light(&sky) > 5000);
        sky.swallow();
        for _ in 0..20 {
            sky.step(step);
        }
        assert!(sky.swallowed());
    }

    #[test]
    fn survives_any_size() {
        for (width, height, scale) in [(1.0, 1.0, 1.0), (300.0, 60.0, 1.5), (2600.0, 1200.0, 2.0)] {
            let mut sky = Sky::new(width, height, scale, THEMES[0].ramp);
            sky.step(Duration::from_secs(3));
            let (w, h) = sky.size();
            sky.draw(&mut vec![[0; 3]; (w * h) as usize]);
        }
    }
}
