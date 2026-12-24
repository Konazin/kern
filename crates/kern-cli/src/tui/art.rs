//! The black hole, drawn by code: each scene pixel is half a terminal cell.

use std::f32::consts::TAU;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

pub type Rgb = [f32; 3];

/// What the agent is doing, as the hole shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    /// Still: nothing moves while the person reads.
    Waiting,
    Thinking,
    /// The disk goes out and only a ring is left.
    Error,
}

#[derive(Clone, Copy)]
pub struct Hole {
    /// Position in the animation, from 0 to 1.
    pub time: f32,
    pub mood: Mood,
}

/// Size of the scene at zoom 1, in cells.
pub const WIDTH: f32 = 116.0;
pub const HEIGHT: f32 = 22.0;
/// Middle of the disk, in scene pixels.
pub const CENTER: (f32, f32) = (58.0, 21.0);
/// How far above that the middle of the shadow is.
const SHADOW: f32 = 5.0;

const COLORS: [Rgb; 5] = [hex(0x050304), hex(0x4d0a2a), hex(0xff1f7d), hex(0xffb3d2), hex(0xffffff)];
const ERROR_COLORS: [Rgb; 5] = [hex(0x050304), hex(0x4a1d10), hex(0xff7a52), hex(0xffc2a8), hex(0xffffff)];

pub const fn hex(v: u32) -> Rgb {
    [((v >> 16) & 255) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32]
}

pub fn color(c: Rgb) -> Color {
    Color::Rgb(c[0] as u8, c[1] as u8, c[2] as u8)
}

/// Draws the hole with the disk's middle at (`x`, `y`), in cells inside `area`.
/// Returns the row where the shadow is widest, for text inside it.
pub fn paint(buffer: &mut Buffer, area: Rect, x: f32, y: f32, zoom: f32, hole: Hole) -> u16 {
    const CODE: &[u8] = b"fn{}=>let;if()match&self.0x1f[]<T>::mut|return";
    let step = 1.0 / zoom;
    let origin = (CENTER.0 - x * step, CENTER.1 - y * 2.0 * step);
    for row in 0..area.height {
        for column in 0..area.width {
            let at = (origin.0 + column as f32 * step, origin.1 + row as f32 * 2.0 * step);
            let (top, bottom) = (sample(at.0, at.1, step, hole), sample(at.0, at.1 + step, step, hole));
            let Some(cell) = buffer.cell_mut((area.x + column, area.y + row)) else { continue };
            let light = glow(at.0 + step * 0.5, at.1 + step, hole);
            if light > 0.03 && light < 0.52 {
                // The disk is made of code; near the middle it melts into light.
                let turn = if hole.mood == Mood::Thinking { (hole.time * 10.0) as i32 } else { 2 };
                let pick = noise(column as i32 * 7 + turn, row as i32 * 13);
                let middle = mix(top, bottom, 0.5);
                cell.set_char(CODE[(pick * (CODE.len() - 1) as f32) as usize] as char);
                cell.set_style(
                    Style::new().fg(color(heat(light * 1.25 + 0.12, hole.mood))).bg(color(middle.map(|c| c * 0.3))),
                );
            } else {
                cell.set_char('▀');
                cell.set_style(Style::new().fg(color(top)).bg(color(bottom)));
            }
        }
    }
    area.y + (y - SHADOW * zoom / 2.0).max(0.0) as u16
}

/// Average of a few points, so the edges are smooth.
fn sample(x: f32, y: f32, step: f32, hole: Hole) -> Rgb {
    const SIDE: usize = 4;
    let mut sum = [0.0; 3];
    for i in 0..SIDE * SIDE {
        let offset = |n: usize| (n as f32 + 0.5) / SIDE as f32 * step;
        let light = heat(glow(x + offset(i % SIDE), y + offset(i / SIDE), hole), hole.mood);
        (0..3).for_each(|k| sum[k] += light[k] / (SIDE * SIDE) as f32);
    }
    sum
}

/// Brightness of the disk and of the light bent around the shadow.
fn glow(x: f32, y: f32, hole: Hole) -> f32 {
    let time = if hole.mood == Mood::Thinking { hole.time } else { 0.25 };
    let (dx, dy) = (x - CENTER.0, y - CENTER.1);
    let r = dx.hypot(dy);
    if hole.mood == Mood::Error {
        return (-((r - 14.0) / 1.3).powi(2)).exp() * 0.6;
    }
    let (sin, cos) = 0.16_f32.sin_cos();
    let (px, py) = (dx * cos - dy * sin, dx * sin + dy * cos);
    if r < 13.0 && py < 0.0 {
        return 0.0; // the shadow
    }
    let side = 1.0 - 0.6 * px / r.max(1.0);
    let flat = px.hypot(py / 0.19);
    let disk = if flat > 15.5 && flat < 58.0 {
        let angle = (py / 0.19).atan2(px);
        let swirl = 0.66
            + 0.2 * (3.0 * angle - TAU * 2.0 * time + flat * 0.42).sin()
            + 0.14 * (7.0 * angle - TAU * 3.0 * time - flat * 0.9).sin();
        (15.5 / flat).powf(1.15) * swirl * side * ((58.0 - flat) / 14.0).min(1.0) * 1.15
    } else {
        0.0
    };
    let halo = if r > 13.0 {
        let streak = 0.8 + 0.2 * (5.0 * dy.atan2(dx) + TAU * 2.0 * time + r).sin();
        ((13.4 - r) / 2.9).exp().min(1.0) * side * streak * if dy < 0.0 { 1.0 } else { 0.6 }
    } else {
        0.0
    };
    disk.max(halo)
}

fn heat(light: f32, mood: Mood) -> Rgb {
    let ramp = if mood == Mood::Error { &ERROR_COLORS } else { &COLORS };
    let v = light.clamp(0.0, 1.0) * 4.0;
    let i = (v as usize).min(3);
    mix(ramp[i], ramp[i + 1], v - i as f32)
}

pub fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    let k = k.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * k)
}

pub fn noise(x: i32, y: i32) -> f32 {
    let n = (x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263)) as u32;
    let n = (n ^ (n >> 13)).wrapping_mul(1274126177);
    ((n ^ (n >> 16)) & 0xffff) as f32 / 65535.0
}
