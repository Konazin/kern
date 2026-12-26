//! The opening: a command is typed, its code becomes a galaxy, falls into a point and comes back as the name.
//!
//! Each picture depends only on the time, so a slow computer skips pictures and still ends on time.

use std::f32::consts::TAU;
use std::ops::Range;
use std::thread;
use std::time::Duration;

use fontdue::Font;

use crate::disc::{Disc, HEIGHT, LEVELS, Rgb, WIDTH};
use crate::palette::{Theme, linear};
use crate::sky::{CODE, Sky, font};

/// When each letter of the command appears, in seconds.
const TYPED: [(char, f32); 5] = [('>', 0.12), ('k', 0.42), ('e', 0.53), ('r', 0.62), ('n', 0.74)];
const ENTER: f32 = 1.0;
/// Everything is a single point.
const POINT: f32 = 3.42;
const BANG: f32 = 3.78;
/// The window starts to show through, and then is all there is.
const FADE: f32 = 5.6;
const END: f32 = 6.3;
const SKIP: f32 = 0.25;
/// While the picture stays open, for the trail of what moves.
const SHUTTER: f32 = 0.008;
const LETTERS: usize = 11_000;
/// The soft light is worked out for squares of this many pixels.
const SOFT: usize = 4;
/// What a full light is worth in the picture that is being added up.
const FULL: f32 = 2048.0;
const TONES: usize = 4096;
/// Radius of the hole, and of the reach of the galaxy, when the window is 1920 by 1080.
const HOLE: f32 = 185.0;
const REACH: f32 = 1120.0;

type Light = [u16; 3];

struct Bit {
    /// From the middle of the window.
    from: (f32, f32),
    reach: f32,
    angle: f32,
    height: f32,
    letter: usize,
    /// When it starts to fall, and how long that takes.
    fall: (f32, f32),
    size: f32,
    light: f32,
    /// Its place in the name, in pixels, and how late it gets there.
    goal: Option<(f32, f32, f32)>,
    luck: [f32; 3],
    rose: bool,
}

struct Glyph {
    width: usize,
    height: usize,
    left: f32,
    top: f32,
    ink: Vec<u8>,
}

/// A letter that is drawn from one place to the other.
struct Trail {
    from: (f32, f32),
    to: (f32, f32),
    steps: usize,
    size: usize,
    letter: usize,
    color: [f32; 3],
}

struct Glow {
    at: (f32, f32),
    size: (f32, f32),
    color: Rgb,
}

struct Layer {
    width: usize,
    height: usize,
    pixels: Vec<Rgb>,
}

pub struct Opening {
    width: usize,
    height: usize,
    /// Pixels for each point of a window of 1920 by 1080.
    k: f32,
    bits: Vec<Bit>,
    /// Each letter of the code, in many sizes.
    sizes: Vec<f32>,
    glyphs: Vec<Vec<Glyph>>,
    command: Vec<Glyph>,
    advance: f32,
    cell: (f32, f32),
    hole: (f32, f32, f32),
    disc: Disc,
    shine: Vec<[f32; 4]>,
    ink: Vec<[f32; 4]>,
    strong: Rgb,
    pale: Rgb,
    other: Rgb,
    tones: Vec<u16>,
    light: Vec<Light>,
    pub clock: f32,
    skipped: Option<f32>,
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn ease(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0 }
}

fn arrive(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn blend(a: Rgb, b: Rgb, k: f32) -> Rgb {
    std::array::from_fn(|i| mix(a[i], b[i], k))
}

fn times(color: Rgb, k: f32) -> Rgb {
    color.map(|part| part * k)
}

impl Layer {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![[0.0; 3]; width * height] }
    }

    fn half(&self) -> Self {
        let mut half = Self::new(self.width.div_ceil(2), self.height.div_ceil(2));
        for y in 0..half.height {
            let rows = [y * 2, (y * 2 + 1).min(self.height - 1)].map(|y| &self.pixels[y * self.width..][..self.width]);
            for x in 0..half.width {
                let (a, b) = (x * 2, (x * 2 + 1).min(self.width - 1));
                half.pixels[y * half.width + x] =
                    std::array::from_fn(|i| (rows[0][a][i] + rows[0][b][i] + rows[1][a][i] + rows[1][b][i]) / 4.0);
            }
        }
        half
    }

    fn blur(&mut self) {
        const WEIGHTS: [f32; 4] = [0.257, 0.211, 0.117, 0.0435];
        let (w, h) = (self.width, self.height);
        for (count, length, step, next) in [(h, w, 1, w), (w, h, w, 1)] {
            let mut line = vec![[0.0; 3]; length];
            for start in (0..count).map(|at| at * next) {
                for (at, pixel) in line.iter_mut().enumerate() {
                    *pixel = self.pixels[start + at * step];
                }
                for at in 0..length {
                    let mut sum = times(line[at], WEIGHTS[0]);
                    for (far, weight) in WEIGHTS.iter().enumerate().skip(1) {
                        let (a, b) = (line[at.saturating_sub(far)], line[(at + far).min(length - 1)]);
                        for i in 0..3 {
                            sum[i] += (a[i] + b[i]) * weight;
                        }
                    }
                    self.pixels[start + at * step] = sum;
                }
            }
        }
    }

    /// Lets the light spill over, near and far.
    fn bloom(mut self) -> Self {
        let small = self.width.min(self.height) < 8;
        let below = (!small && self.width > 24).then(|| self.half().bloom());
        self.blur();
        if let Some(below) = below {
            let columns = steps(self.width, below.width, 2);
            let mut line = vec![[0.0; 3]; below.width];
            for y in 0..self.height {
                below.row(y, 2, &mut line);
                for (pixel, (at, k)) in self.pixels[y * self.width..][..self.width].iter_mut().zip(&columns) {
                    let far = blend(line[*at], line[(at + 1).min(below.width - 1)], *k);
                    *pixel = std::array::from_fn(|i| pixel[i] * 0.5 + far[i] * 0.62);
                }
            }
        }
        self
    }

    fn glow(&mut self, glow: &Glow, unit: f32) {
        let bell = |at: usize, middle: f32, size: f32| {
            let far = ((at as f32 + 0.5) * unit - middle) / size.max(unit * 0.6);
            (-far * far / 2.0).exp()
        };
        let across: Vec<f32> = (0..self.width).map(|x| bell(x, glow.at.0, glow.size.0)).collect();
        for (y, line) in self.pixels.chunks_exact_mut(self.width).enumerate() {
            let down = bell(y, glow.at.1, glow.size.1);
            if down < 0.001 {
                continue;
            }
            for (pixel, across) in line.iter_mut().zip(&across) {
                for i in 0..3 {
                    pixel[i] += glow.color[i] * across * down;
                }
            }
        }
    }

    /// A line of a picture `times` bigger, still in the columns of this one.
    fn row(&self, y: usize, times: usize, line: &mut [Rgb]) {
        let at = ((y as f32 + 0.5) / times as f32 - 0.5).max(0.0);
        let first = (at as usize).min(self.height - 1);
        let second = (first + 1).min(self.height - 1);
        let k = at.fract();
        let (a, b) = (&self.pixels[first * self.width..][..self.width], &self.pixels[second * self.width..]);
        for ((out, a), b) in line.iter_mut().zip(a).zip(b) {
            *out = blend(*a, *b, k);
        }
    }
}

/// For each pixel of a line `times` bigger: the pixel on its left, and how far it is.
fn steps(width: usize, most: usize, times: usize) -> Vec<(usize, f32)> {
    let step = |x: usize| {
        let at = ((x as f32 + 0.5) / times as f32 - 0.5).max(0.0);
        ((at as usize).min(most - 1), at.fract())
    };
    (0..width).map(step).collect()
}

fn glyph(font: &Font, letter: char, size: f32) -> Glyph {
    let (shape, ink) = font.rasterize(letter, size);
    let (width, height) = (shape.width, shape.height);
    let top = size * 0.3 - height as f32 - shape.ymin as f32;
    Glyph { width, height, left: shape.xmin as f32 - shape.advance_width / 2.0, top, ink }
}

fn add(pixel: &mut Light, color: Rgb) {
    for i in 0..3 {
        pixel[i] = pixel[i].saturating_add((color[i] * FULL) as u16);
    }
}

impl Opening {
    /// `left` is where the opening screen starts in the window. With `shrink`, each pixel stands for more of them.
    pub fn new(size: (usize, usize), left: f32, sky: &Sky, theme: &Theme, shrink: usize) -> Self {
        let small = 1.0 / shrink as f32;
        let (width, height) = ((size.0 / shrink).max(16), (size.1 / shrink).max(16));
        let k = (width as f32 / 1920.0 + height as f32 / 1080.0) / 2.0;
        let mono = font(include_bytes!("../ui/fonts/JetBrainsMono.ttf"));
        let cell = sky.cell();
        let cell = (cell.0 as f32 * small, cell.1 as f32 * small);

        let mut sizes = vec![cell.1];
        sizes.extend((0..14).map(|n| (6.0 * 1.19f32.powi(n) * k.max(0.5)).max(4.0)));
        sizes.sort_by(f32::total_cmp);
        let glyphs = sizes.iter().map(|size| CODE.iter().map(|c| glyph(&mono, *c as char, *size)).collect()).collect();

        let goals: Vec<_> =
            sky.cells().into_iter().map(|(x, y, letter)| ((x + left) * small, y * small, letter)).collect();
        let span = goals.iter().fold((f32::MAX, 0.0f32), |(a, b), goal| (a.min(goal.0), b.max(goal.0)));
        let count = (LETTERS as f32 * (k * k).clamp(0.3, 1.0)) as usize;
        let mut seed = 7u32;
        let mut luck = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed & 0xffff) as f32 / 65536.0
        };
        let bits = (0..count.max(goals.len()))
            .map(|n| {
                let goal = goals.get(n);
                let u = luck();
                let reach = 70.0 + (REACH - 70.0) * u.powf(0.62);
                let far = reach / REACH;
                let arm = (n % 3) as f32 * TAU / 3.0;
                let spread = (luck() + luck() + luck() - 1.5) * 0.62;
                let time = 0.75 + 0.75 * far;
                let size = 9.0 + 13.0 * luck().powi(3);
                Bit {
                    from: (-120.0 + 240.0 * luck(), -30.0 + 60.0 * luck()),
                    reach,
                    angle: arm + 2.6 * (reach / 70.0).ln() + spread,
                    height: (luck() + luck() - 1.0) * 90.0 * (1.0 - 0.5 * u),
                    letter: goal.map_or_else(|| (luck() * CODE.len() as f32) as usize % CODE.len(), |goal| goal.2),
                    fall: (POINT - 0.62 * (1.0 - far) * luck() - time, time),
                    size,
                    light: 0.25 + 0.9 * luck().powi(2),
                    goal: goal.map(|goal| (goal.0, goal.1, (goal.0 - span.0) / (span.1 - span.0).max(1.0))),
                    luck: [luck(), luck(), luck()],
                    rose: goal.is_none() && luck() > 0.8,
                }
            })
            .collect();

        let [_, deep, strong, pale, white] = theme.ramp.map(|color| color.map(linear));
        let bright = [[0.0; 3], deep, strong, times(pale, 1.5), times(white, 3.0)];
        let ink = (0..LEVELS).map(|level| {
            let light = (level as f32 / 400.0).min(1.0);
            let at = (light * 4.0).min(3.999);
            let [r, g, b] = blend(bright[at as usize], bright[at as usize + 1], at.fract());
            [r, g, b, ((light - 0.03) * 2.7).clamp(0.0, 1.0)]
        });
        let [r, g, b] = [16u32, 8, 0].map(|by| (theme.other >> by & 255) as f32);
        let (x, y, radius) = sky.hole();
        let disc = Disc::new(((WIDTH / 13.0 * HOLE * k) as u32).clamp(64, 900), &theme.ramp);
        // As film does: light that keeps growing gets to white little by little.
        let tone = |level: usize| {
            let light = (level as f32 / 1024.0).powi(2);
            ((1.0 - (-light * 1.25).exp()).powf(1.0 / 2.2) * 255.0 * 256.0) as u16
        };
        Self {
            width,
            height,
            k,
            bits,
            sizes,
            glyphs,
            command: TYPED.iter().map(|(letter, _)| glyph(&mono, *letter, 76.0 * k)).collect(),
            advance: mono.metrics('k', 76.0 * k).advance_width,
            cell,
            hole: ((x + left) * small, y * small, radius * small),
            shine: vec![[0.0; 4]; (disc.width * disc.height) as usize],
            disc,
            ink: ink.collect(),
            strong,
            pale,
            other: [r, g, b].map(linear),
            tones: (0..TONES).map(tone).collect(),
            light: vec![[0; 3]; width * height],
            clock: 0.0,
            skipped: None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    pub fn step(&mut self, passed: Duration) {
        self.clock += passed.as_secs_f32();
    }

    pub fn skip(&mut self) {
        if self.clock < FADE {
            self.skipped.get_or_insert(self.clock);
        }
    }

    /// How much of the window is hidden, from 1 to 0.
    pub fn veil(&self) -> f32 {
        match self.skipped {
            Some(at) => 1.0 - smooth(0.0, SKIP, self.clock - at),
            None => 1.0 - smooth(FADE, END, self.clock),
        }
    }

    pub fn over(&self) -> bool {
        self.veil() <= 0.0
    }

    /// Place in pixels, size, light, and how close to white.
    fn place(&self, bit: &Bit, t: f32) -> Option<(f32, f32, f32, f32, f32)> {
        let (cx, cy) = (self.width as f32 / 2.0, self.height as f32 / 2.0);
        let k = self.k;
        if t < POINT + 0.05 {
            let out = arrive(((t - ENTER - 0.02 - 0.1 * bit.luck[0]) / 1.15).max(0.0).powf(1.25));
            let fall = ((t - bit.fall.0) / bit.fall.1).clamp(0.0, 1.0);
            if out <= 0.0 || fall >= 1.0 {
                return None;
            }
            let reach = bit.reach * (1.0 - fall * fall).powf(0.75).max(0.002);
            let turned = (0.35 + 99.0 / (bit.reach + 60.0)) * (t - ENTER);
            let angle = bit.angle + turned + 1.5 * (bit.reach / reach).ln() - 2.2 * (1.0 - out);
            // A galaxy seen from the side, closer at first.
            let (sin, cos) = mix(1.22, 0.98, smooth(1.0, 3.4, t)).sin_cos();
            let (x, y, z) = (reach * angle.cos(), reach * angle.sin(), bit.height * reach / bit.reach);
            let (y, depth) = (y * cos - z * sin * 0.9, y * sin + z * cos);
            let away = mix(1050.0, 1350.0, smooth(1.0, 3.2, t)) - depth * 0.85;
            let near = 1250.0 / away.max(160.0);
            let (sin, cos) = (-0.22f32).sin_cos();
            let hot = (150.0 / (reach + 30.0)).min(3.5);
            return Some((
                cx + k * mix(bit.from.0, (x * cos - y * sin) * near, out),
                cy + k * mix(bit.from.1, (x * sin + y * cos) * near, out),
                k * bit.size * near.min(3.2) * mix(0.7, 1.0, out),
                bit.light * (0.35 + hot) * mix(2.2, 1.0, out) * (away / 500.0).clamp(0.0, 1.0),
                (hot * 0.4 + (1.0 - out) * 0.7).min(1.0),
            ));
        }
        let since = t - BANG;
        if since <= 0.0 {
            return None;
        }
        let (sin, cos) = (bit.luck[0] * TAU).sin_cos();
        let push = k * (90.0 + 2500.0 * bit.luck[1].powi(2)) * (1.0 - (-3.2 * since).exp()) / 1.6;
        let (x, y) = (cx + cos * push, cy + sin * push * 0.62);
        if let Some((gx, gy, late)) = bit.goal {
            let there = ease((since - 0.12 - 0.38 * late - 0.12 * bit.luck[2]) / 0.95);
            let left = 1.0 - there;
            let (sin, cos) = (left * there * 2.2).sin_cos();
            let (dx, dy) = (x - gx, y - gy);
            return Some((
                gx + (dx * cos - dy * sin) * left,
                gy + (dx * sin + dy * cos) * left,
                mix(k * (12.0 + 14.0 * bit.luck[2]), self.cell.1, there),
                mix(1.5, 0.62, there),
                mix(0.7, 0.42, there),
            ));
        }
        let light = (-since * 2.6).exp() * 1.7;
        (bit.luck[2] < 0.22 && light > 0.02).then_some((x, y, k * bit.size, light, 0.4))
    }

    fn trails(&self, bits: &[Bit]) -> Vec<Trail> {
        let t = self.clock;
        let mut trails = Vec::with_capacity(bits.len());
        for bit in bits {
            let Some((x, y, size, light, white)) = self.place(bit, t) else { continue };
            let to = self.place(bit, t + SHUTTER).map_or((x, y), |to| (to.0, to.1));
            let reach = size * 2.0;
            let seen = |x: f32, y: f32| {
                x > -reach && y > -reach && x < self.width as f32 + reach && y < self.height as f32 + reach
            };
            let moved = (to.0 - x).hypot(to.1 - y);
            if !seen(x, y) && !seen(to.0, to.1) || moved > self.width as f32 / 2.0 {
                continue;
            }
            let steps = (moved / (size * 0.2).clamp(1.5, 4.0)).ceil().clamp(1.0, 12.0);
            let rose = if bit.rose && t < POINT { (bit.reach / 700.0 - 0.35).clamp(0.0, 1.0) } else { 0.0 };
            let color = blend(blend(self.strong, self.pale, white), self.other, rose * (1.0 - white));
            let color = times(color, light * (1.0 + rose) / steps.powf(0.72) * FULL / 256.0);
            let near = self.sizes.partition_point(|have| *have < size).min(self.sizes.len() - 1);
            let closer = near > 0 && size - self.sizes[near - 1] < self.sizes[near] - size;
            let size = near - usize::from(closer);
            trails.push(Trail { from: (x, y), to, steps: steps as usize, size, letter: bit.letter, color });
        }
        trails
    }

    /// Adds a letter to the lines `rows` of the picture. The color comes ready to be multiplied by the ink.
    fn stamp(&self, lines: &mut [Light], rows: &Range<usize>, glyph: &Glyph, at: (f32, f32), color: [f32; 3]) {
        let (left, top) = (at.0 + glyph.left, at.1 + glyph.top);
        let (column, row) = (left.floor(), top.floor());
        // Between two pixels, a letter is in both. Without this, what moves slowly would tremble.
        let (fx, fy) = (left - column, top - row);
        let (column, row) = (column as isize, row as isize);
        let first = (rows.start as isize - row).max(0);
        let last = (rows.end as isize - row).min(glyph.height as isize + 1);
        let start = (-column).max(0);
        let end = (self.width as isize - column).min(glyph.width as isize + 1);
        if start >= end {
            return;
        }
        let weights = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let empty = [0u8; 0];
        for y in first..last {
            let line = |y: isize| match y {
                0.. if (y as usize) < glyph.height => &glyph.ink[y as usize * glyph.width..][..glyph.width],
                _ => &empty[..],
            };
            let (here, above) = (line(y), line(y - 1));
            let ink = |line: &[u8], x: isize| {
                if x < 0 { 0.0 } else { line.get(x as usize).copied().map_or(0.0, f32::from) }
            };
            let out = (row + y) as usize - rows.start;
            let out = &mut lines[out * self.width..][(column + start) as usize..(column + end) as usize];
            for (x, pixel) in (start..end).zip(out) {
                let k = ink(here, x) * weights[0]
                    + ink(here, x - 1) * weights[1]
                    + ink(above, x) * weights[2]
                    + ink(above, x - 1) * weights[3];
                if k > 0.0 {
                    for i in 0..3 {
                        pixel[i] = pixel[i].saturating_add((color[i] * k) as u16);
                    }
                }
            }
        }
    }

    fn fill(&self, lines: &mut [Light], rows: &Range<usize>, across: (f32, f32), down: (f32, f32), color: Rgb) {
        let clip = |at: f32, most: usize| (at.round().max(0.0) as usize).min(most);
        let (left, right) = (clip(across.0, self.width), clip(across.1, self.width));
        for y in clip(down.0, rows.end).max(rows.start)..clip(down.1, rows.end) {
            for pixel in &mut lines[(y - rows.start) * self.width..][left..right.max(left)] {
                add(pixel, color);
            }
        }
    }

    /// The command as it is typed, with the cursor after it.
    fn command(&self, lines: &mut [Light], rows: &Range<usize>, shake: (f32, f32)) {
        let (t, k) = (self.clock, self.k);
        let gone = 1.0 - smooth(ENTER, ENTER + 0.22, t);
        let start = self.width as f32 / 2.0 - self.advance * 2.6 + shake.0;
        let middle = self.height as f32 / 2.0 + shake.1;
        let place = |n: usize| start + n as f32 * self.advance + if n > 0 { 18.0 * k } else { 0.0 };
        let mut typed = 0;
        for (n, (_, at)) in TYPED.iter().enumerate() {
            if t < *at {
                break;
            }
            typed = n + 1;
            let struck = if n > 0 { 1.0 + 2.5 * (-(t - at) * 14.0).exp() } else { 1.0 };
            let sent = 1.0 + 4.0 * smooth(ENTER - 0.02, ENTER + 0.05, t);
            let color = times(if n == 0 { self.other } else { self.pale }, gone * 0.75 * struck * sent * FULL / 255.0);
            self.stamp(lines, rows, &self.command[n], (place(n), middle), color);
        }
        let shown = t >= 0.3 || t > 0.06 && (t * 3.4).fract() < 0.6;
        if shown {
            let left = place(typed.max(1)) - self.advance / 2.0 + 4.0 * k;
            let down = (middle - 37.0 * k, middle + 35.0 * k);
            self.fill(lines, rows, (left, left + 34.0 * k), down, times(self.strong, 1.1 * gone));
        }
    }

    /// The hole, stretched from the picture that has it at one size.
    fn hole(&self, lines: &mut [Light], rows: &Range<usize>, at: (f32, f32, f32), boost: f32) {
        let (x, y, radius) = at;
        let (w, h) = (self.disc.width as usize, self.disc.height as usize);
        let unit = radius / 13.0;
        let step = w as f32 / (WIDTH * unit);
        let (left, top) = (x - WIDTH / 2.0 * unit, y - HEIGHT / 2.0 * unit);
        let first = (top.max(0.0) as usize).max(rows.start);
        let last = ((top + HEIGHT * unit).max(0.0) as usize).min(rows.end);
        let start = left.max(0.0) as usize;
        let end = ((left + WIDTH * unit).max(0.0) as usize).min(self.width);
        for row in first..last {
            let v = ((row as f32 + 0.5 - top) * step - 0.5).clamp(0.0, h as f32 - 1.001);
            let (above, fv) = (v as usize, v.fract());
            let (a, b) = (&self.shine[above * w..][..w], &self.shine[(above + 1) * w..][..w]);
            let out = &mut lines[(row - rows.start) * self.width..][..self.width];
            for (column, pixel) in out.iter_mut().enumerate().take(end).skip(start) {
                let u = ((column as f32 + 0.5 - left) * step - 0.5).clamp(0.0, w as f32 - 1.001);
                let (n, fu) = (u as usize, u.fract());
                let part = |i: usize| mix(mix(a[n][i], a[n + 1][i], fu), mix(b[n][i], b[n + 1][i], fu), fv);
                let cover = part(3);
                if cover <= 0.0 {
                    continue;
                }
                for (i, light) in pixel.iter_mut().enumerate() {
                    *light = (f32::from(*light) * (1.0 - cover) + part(i) * boost * FULL).min(65535.0) as u16;
                }
            }
        }
    }

    /// What is lit without a shape: the wide lights, and the thin lines that cross the window.
    fn glows(&self, shake: (f32, f32)) -> (Vec<Glow>, Vec<Glow>) {
        let (t, k) = (self.clock, self.k);
        let middle = (self.width as f32 / 2.0 + shake.0, self.height as f32 / 2.0 + shake.1);
        let glow = |w: f32, h: f32, color: Rgb, light: f32| Glow {
            at: middle,
            size: (w * k, h * k),
            color: times(color, light),
        };
        let (mut wide, mut thin) = (Vec::new(), Vec::new());
        if t > ENTER && t < ENTER + 1.0 {
            wide.push(glow(260.0 * (1.0 + 3.0 * (t - ENTER)), 90.0, self.strong, 1.6 * (-(t - ENTER) * 7.0).exp()));
        }
        // The point that takes everything in.
        if t > 1.7 && t < POINT + 0.2 {
            let grown = smooth(1.7, POINT - 0.05, t);
            let left = 1.0 - smooth(POINT, POINT + 0.13, t);
            let size = mix(20.0, 95.0, grown) * left + 1.5;
            let light = grown * grown;
            let core = glow(size, size * 0.8, self.pale, 7.0 * light * (left + 0.25));
            if size * k > SOFT as f32 * 2.0 {
                wide.push(core)
            } else {
                thin.push(core)
            }
            wide.push(glow(size * 3.2, size * 2.0, self.strong, 0.9 * light * left));
            let reach = mix(200.0, 1500.0, smooth(POINT - 0.5, POINT + 0.05, t)) * (left + 0.02);
            thin.push(glow(reach, 2.2, self.pale, 3.5 * smooth(POINT - 0.7, POINT, t) * left));
        }
        let since = t - BANG;
        if since > 0.0 && since < 1.5 {
            let light = (-since * 7.5).exp();
            let size = 0.2 + since * 2.0;
            wide.push(glow(900.0 * size, 500.0 * size, blend(self.strong, self.pale, 0.1), 1.7 * light));
            thin.push(glow(1900.0, 3.0 + 20.0 * light, self.pale, 5.0 * (-since * 9.0).exp()));
        }
        (wide, thin)
    }

    /// Draws the picture of this moment. `spin` is where the disc is in its turn, from 0 to 1.
    pub fn draw(&mut self, pixels: &mut [[u8; 3]], spin: f32) {
        let (t, k, width) = (self.clock, self.k, self.width);
        let since = t - BANG;
        // The hole is seen from close, and then goes to its place.
        let hole = (since > 0.0).then(|| {
            let gone = ease((since - 0.3) / 1.15);
            let (x, y) = (width as f32 / 2.0, self.height as f32 / 2.0);
            let radius = mix(HOLE * k, self.hole.2, gone) * arrive(since / 0.22);
            (mix(x, self.hole.0, gone), mix(y, self.hole.1, gone), radius)
        });
        if hole.is_some() {
            self.shine.fill([0.0; 4]);
            self.disc.fill(&mut self.shine, spin, &self.ink, [0.0, 0.0, 0.0, 1.0], |[r, g, b, _]| [r, g, b, 1.0]);
        }
        let force = match t {
            _ if since > 0.0 && since < 0.7 => 22.0 * (-since * 6.0).exp(),
            _ if t > POINT - 0.6 && t < POINT => 7.0 * ((t - POINT + 0.6) / 0.6).powi(2),
            _ => 0.0,
        } * k;
        let shake = (((t * 71.0).sin() + (t * 133.0).sin() * 0.5) * force, (t * 83.0).cos() * force * 0.8);
        let hole = hole.map(|(x, y, radius)| (x + shake.0, y + shake.1, radius));

        let mut light = std::mem::take(&mut self.light);
        let this = &*self;
        let workers = thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let share = this.bits.len().div_ceil(workers);
        let moving = t > ENTER;
        let trails: Vec<Trail> = thread::scope(|scope| {
            let parts: Vec<_> =
                this.bits.chunks(share).filter(|_| moving).map(|bits| scope.spawn(move || this.trails(bits))).collect();
            parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
        });
        let (wide, thin) = this.glows(shake);

        // Everyone gets whole squares of the soft light.
        let tall = this.height.div_ceil(workers).next_multiple_of(SOFT);
        let mut soft = Layer::new(width.div_ceil(SOFT), this.height.div_ceil(SOFT));
        thread::scope(|scope| {
            let softs = soft.pixels.chunks_mut(tall / SOFT * soft.width);
            for ((n, lines), soft) in light.chunks_mut(tall * width).enumerate().zip(softs) {
                let (trails, thin) = (&trails, &thin);
                scope.spawn(move || {
                    let rows = n * tall..n * tall + lines.len() / width;
                    lines.fill([0; 3]);
                    this.shapes(lines, &rows, trails, thin, hole, shake);
                    soften(lines, width, soft);
                });
            }
        });
        let mut soft = soft.bloom();
        for pixel in &mut soft.pixels {
            *pixel = times(*pixel, 0.25);
        }
        for glow in &wide {
            soft.glow(glow, SOFT as f32);
        }
        if since > 0.0 && since < 1.4 {
            wave(&mut soft, this, since, shake);
        }

        let flash = if since > 0.0 { 3.0 * (-since * 20.0).exp() } else { 0.0 };
        let flash = times(blend(this.pale, [1.0; 3], 0.3), flash);
        let columns = steps(width, soft.width, SOFT);
        let grain = (t * 60.0) as u32;
        thread::scope(|scope| {
            for (n, (out, lines)) in pixels.chunks_mut(tall * width).zip(light.chunks(tall * width)).enumerate() {
                let (soft, columns) = (&soft, &columns);
                scope.spawn(move || {
                    let mut near = vec![[0.0; 3]; soft.width];
                    for (row, (out, line)) in out.chunks_mut(width).zip(lines.chunks(width)).enumerate() {
                        let y = n * tall + row;
                        soft.row(y, SOFT, &mut near);
                        this.expose(y, out, line, &near, columns, hole, flash, grain);
                    }
                });
            }
        });
        self.light = light;
    }

    fn shapes(
        &self,
        lines: &mut [Light],
        rows: &Range<usize>,
        trails: &[Trail],
        thin: &[Glow],
        hole: Option<(f32, f32, f32)>,
        shake: (f32, f32),
    ) {
        if self.clock < ENTER + 0.25 {
            self.command(lines, rows, shake);
        }
        for trail in trails {
            let glyph = &self.glyphs[trail.size][trail.letter];
            let (a, b) = (trail.from.1.min(trail.to.1) + shake.1, trail.from.1.max(trail.to.1) + shake.1);
            if b + self.sizes[trail.size] < rows.start as f32 || a - self.sizes[trail.size] > rows.end as f32 {
                continue;
            }
            for step in 0..trail.steps {
                let k = step as f32 / (trail.steps - 1).max(1) as f32;
                let at = (mix(trail.from.0, trail.to.0, k) + shake.0, mix(trail.from.1, trail.to.1, k) + shake.1);
                self.stamp(lines, rows, glyph, at, trail.color);
            }
        }
        let since = self.clock - BANG;
        if since > 0.9 {
            // The ground of each letter that is in its place.
            let (w, h) = (self.cell.0 / 2.0, self.cell.1 / 2.0);
            for bit in &self.bits {
                let Some((x, y, late)) = bit.goal else { break };
                let there = smooth(0.95, 1.35, since - 0.38 * late - 0.12 * bit.luck[2]);
                if there > 0.0 {
                    let (x, y) = (x + shake.0, y + shake.1);
                    self.fill(lines, rows, (x - w, x + w), (y - h, y + h), times(self.strong, 0.031 * there));
                }
            }
        }
        for glow in thin {
            let (sx, sy) = (glow.size.0.max(0.6), glow.size.1.max(0.6));
            let first = (glow.at.1 - 4.0 * sy).max(rows.start as f32) as usize;
            for y in first..((glow.at.1 + 4.0 * sy).max(0.0) as usize).min(rows.end) {
                let down = (-((y as f32 + 0.5 - glow.at.1) / sy).powi(2) / 2.0).exp();
                for (x, pixel) in lines[(y - rows.start) * self.width..][..self.width].iter_mut().enumerate() {
                    let far = (x as f32 + 0.5 - glow.at.0) / sx;
                    if far.abs() < 4.0 {
                        add(pixel, times(glow.color, down * (-far * far / 2.0).exp()));
                    }
                }
            }
        }
        if let Some(hole) = hole {
            self.hole(lines, rows, hole, 1.0 + 5.0 * (-since * 4.5).exp());
        }
    }

    /// Turns light into the colors of a line of the window.
    #[allow(clippy::too_many_arguments)]
    fn expose(
        &self,
        y: usize,
        out: &mut [[u8; 3]],
        line: &[Light],
        near: &[Rgb],
        columns: &[(usize, f32)],
        hole: Option<(f32, f32, f32)>,
        flash: Rgb,
        grain: u32,
    ) {
        // Nothing shines over the hole.
        let dark = hole.and_then(|(x, middle, radius)| {
            let half = (radius * radius - (y as f32 + 0.5 - middle).powi(2)).max(0.0).sqrt();
            (half > 0.0).then_some((x - half, x + half))
        });
        let mut dust = (y as u32 + 1).wrapping_mul(0x9e37_79b9) ^ grain.wrapping_mul(0x85eb_ca6b) | 1;
        for (x, ((out, light), (at, k))) in out.iter_mut().zip(line).zip(columns).enumerate() {
            let spilled = blend(near[*at], near[(at + 1).min(near.len() - 1)], *k);
            let over = match dark {
                Some((from, to)) => 1.0 - 0.9 * (x as f32 + 1.0 - from).min(to - x as f32).clamp(0.0, 1.0),
                None => 1.0,
            };
            dust ^= dust << 13;
            dust ^= dust >> 17;
            dust ^= dust << 5;
            for i in 0..3 {
                let all = f32::from(light[i]) / FULL + spilled[i] * over + flash[i];
                let tone = self.tones[((all.sqrt() * 1024.0) as usize).min(TONES - 1)];
                // Loose dust hides the steps between two dark colors.
                let tone = (u32::from(tone) + (dust & 0xff)) >> 8;
                out[i] = (tone.min(255) as u8).max([5, 3, 4][i]);
            }
        }
    }
}

/// The average of each square of the picture.
fn soften(lines: &[Light], width: usize, soft: &mut [Rgb]) {
    let across = width.div_ceil(SOFT);
    for (rows, out) in lines.chunks(SOFT * width).zip(soft.chunks_mut(across)) {
        let mut sums = vec![[0u32; 3]; across];
        for line in rows.chunks(width) {
            for (square, sum) in line.chunks(SOFT).zip(&mut sums) {
                for pixel in square {
                    for i in 0..3 {
                        sum[i] += u32::from(pixel[i]);
                    }
                }
            }
        }
        let part = 1.0 / (FULL * (SOFT * SOFT) as f32);
        for (out, sum) in out.iter_mut().zip(sums) {
            *out = sum.map(|sum| sum as f32 * part);
        }
    }
}

/// The ring of light that runs from the explosion.
fn wave(soft: &mut Layer, opening: &Opening, since: f32, shake: (f32, f32)) {
    let force = (-since * 3.4).exp();
    let radius = 2500.0 * (1.0 - (-since * 1.7).exp());
    let (unit, k) = (SOFT as f32, opening.k);
    let width = (18.0 + radius * 0.05) * k;
    let (x, y) = (opening.width as f32 / 2.0 + shake.0, opening.height as f32 / 2.0 + shake.1);
    for (row, line) in soft.pixels.chunks_exact_mut(soft.width).enumerate() {
        let down = ((row as f32 + 0.5) * unit - y) * 1.12;
        for (column, pixel) in line.iter_mut().enumerate() {
            let far = (((column as f32 + 0.5) * unit - x).hypot(down) - radius * k) / width;
            if far.abs() < 3.0 {
                let (edge, haze) = ((-far * far * 4.5).exp(), (-far * far / 2.0).exp());
                for i in 0..3 {
                    pixel[i] += force * (opening.pale[i] * 1.5 * edge + opening.strong[i] * 0.35 * haze);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::THEMES;

    fn picture(opening: &mut Opening, time: f32) -> Vec<[u8; 3]> {
        opening.clock = time;
        let (width, height) = opening.size();
        let mut pixels = vec![[0; 3]; (width * height) as usize];
        opening.draw(&mut pixels, 0.2);
        pixels
    }

    #[test]
    fn goes_from_the_command_to_the_name_in_its_place() {
        let mut sky = Sky::new(700.0, 340.0, 1.0, THEMES[1].ramp);
        sky.grown = 1.0;
        let mut opening = Opening::new((900, 600), 200.0, &sky, &THEMES[1], 1);
        let light = |pixels: &[[u8; 3]]| pixels.iter().filter(|pixel| pixel[0] > 90).count();
        assert_eq!(light(&picture(&mut opening, 0.0)), 0, "it starts dark");
        assert!(light(&picture(&mut opening, 0.9)) > 200, "the command");
        assert!(light(&picture(&mut opening, 1.8)) > 5000, "the galaxy");
        assert!(light(&picture(&mut opening, BANG - 0.05)) < 50, "nothing before the explosion");
        let name = picture(&mut opening, FADE);
        let cells = sky.cells();
        let lit = cells.iter().filter(|(x, y, _)| {
            let near =
                |dy: i32| (-3..=3).any(|dx| name[((*y as i32 + dy) * 900 + 200 + *x as i32 + dx) as usize][0] > 90);
            (-3..=3).any(near)
        });
        assert!(lit.count() * 10 > cells.len() * 9, "each letter must be where the real one is");
        assert!(!opening.over());
        opening.clock = END;
        assert!(opening.over());
    }

    #[test]
    fn can_be_skipped_and_survives_any_size() {
        for (size, shrink) in [((420, 480), 1), ((3840, 2160), 2), ((20, 3000), 1)] {
            let sky = Sky::new(size.0 as f32, size.1 as f32 * 0.6, 1.0, THEMES[2].ramp);
            let mut opening = Opening::new(size, 0.0, &sky, &THEMES[2], shrink);
            for time in [0.5, 1.5, 3.4, 3.9, 5.0] {
                picture(&mut opening, time);
            }
            opening.skip();
            assert_eq!(opening.veil(), 1.0);
            opening.step(Duration::from_millis(300));
            assert!(opening.over());
        }
    }
}
