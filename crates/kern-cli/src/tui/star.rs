//! The star of the repository: each stage of its life is a state of git.

use std::f32::consts::TAU;

use kern_tools::RepositoryState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::art::{Rgb, color, hex, mix, noise};
use super::theme::{ACCENT, GREEN, MUTED, RED, TEXT, YELLOW};
use crate::language::t;

/// Size of the drawing, in cells.
pub const WIDTH: u16 = 10;
pub const HEIGHT: u16 = 5;
/// The shapes in `glow` are this much larger than what is drawn.
const SCALE: f32 = 1.0 / 0.75;

/// In the order of `Texts::stars`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// No repository.
    Void,
    /// No commits yet.
    Nebula,
    /// Nothing to do.
    Sun,
    /// Changed files.
    Flares,
    /// Changes ready to commit.
    Giant,
    /// Commits to send.
    Pulsar,
    /// Commits to receive.
    Eclipse,
    /// Conflicts.
    Supernova,
}

impl Stage {
    /// What needs the person most wins.
    pub fn of(state: Option<&RepositoryState>) -> Self {
        match state {
            None => Self::Void,
            Some(state) if state.conflicts > 0 => Self::Supernova,
            Some(state) if !state.has_commits => Self::Nebula,
            Some(state) if state.staged > 0 => Self::Giant,
            Some(state) if state.changed > 0 => Self::Flares,
            Some(state) if state.ahead > 0 => Self::Pulsar,
            Some(state) if state.behind > 0 => Self::Eclipse,
            Some(_) => Self::Sun,
        }
    }

    pub fn name(self) -> &'static str {
        t().stars[self as usize]
    }

    /// The star in one letter, for small windows.
    pub fn symbol(self) -> (&'static str, Color) {
        match self {
            Self::Void => ("·", MUTED),
            Self::Nebula => ("░", ACCENT),
            Self::Sun => ("●", YELLOW),
            Self::Flares => ("✶", YELLOW),
            Self::Giant => ("◉", RED),
            Self::Pulsar => ("✦", TEXT),
            Self::Eclipse => ("○", MUTED),
            Self::Supernova => ("◈", ACCENT),
        }
    }

    /// From the darkest to the brightest part.
    pub fn colors(self) -> [Rgb; 4] {
        const NIGHT: Rgb = hex(0x050304);
        match self {
            Self::Void => [NIGHT, hex(0x2a1a22), hex(0x593343), hex(0xbda5af)],
            Self::Nebula => [NIGHT, hex(0x4d0a2a), hex(0xb0327a), hex(0xffb3d2)],
            Self::Sun => [NIGHT, hex(0x6b3208), hex(0xffc04a), hex(0xfffbe6)],
            Self::Flares => [NIGHT, hex(0x7a2404), hex(0xff9a2e), hex(0xfff3c4)],
            Self::Giant => [NIGHT, hex(0x5a0d08), hex(0xf0412a), hex(0xffc09a)],
            Self::Pulsar => [NIGHT, hex(0x0f2f55), hex(0x6bb8ff), hex(0xffffff)],
            Self::Eclipse => [NIGHT, hex(0x3a2a33), hex(0xe8c9a8), hex(0xffffff)],
            Self::Supernova => [NIGHT, hex(0x7a0d3c), hex(0xff4a95), hex(0xffffff)],
        }
    }
}

/// What git has to say, the most urgent first. Never empty.
pub fn facts(state: Option<&RepositoryState>) -> Vec<(String, Color)> {
    let Some(state) = state else { return vec![(t().no_git.into(), MUTED)] };
    let texts = t();
    let counts = [
        (state.conflicts, texts.conflicts, ACCENT),
        (state.staged, texts.staged, RED),
        (state.changed, texts.changed, YELLOW),
        (state.ahead, texts.ahead, TEXT),
        (state.behind, texts.behind, TEXT),
    ];
    let mut facts: Vec<_> =
        counts.into_iter().filter(|(n, ..)| *n > 0).map(|(n, text, color)| (text(n), color)).collect();
    if !state.has_commits {
        facts.insert(0, (texts.no_commits.into(), MUTED));
    }
    if facts.is_empty() {
        facts.push((texts.all_committed.into(), GREEN));
    }
    facts
}

/// `time` goes from 0 to 1 in one turn of the animation.
pub fn paint(buffer: &mut Buffer, area: Rect, stage: Stage, time: f32) {
    let ramp = stage.colors();
    let paint = |light: f32| {
        let v = light.clamp(0.0, 1.0) * 3.0;
        let i = (v as usize).min(2);
        mix(ramp[i], ramp[i + 1], v - i as f32)
    };
    // Average of a few points, so the edges are smooth.
    let sample = |x: f32, y: f32| {
        const SIDE: usize = 3;
        let mut sum = [0.0; 3];
        for i in 0..SIDE * SIDE {
            let offset = |n: usize| (n as f32 + 0.5) / SIDE as f32;
            let light = paint(glow(stage, (x + offset(i % SIDE)) * SCALE, (y + offset(i / SIDE)) * SCALE, time));
            (0..3).for_each(|k| sum[k] += light[k] / (SIDE * SIDE) as f32);
        }
        color(sum)
    };
    let (middle_x, middle_y) = (f32::from(area.width) / 2.0, f32::from(area.height));
    for row in 0..area.height {
        for column in 0..area.width {
            let (x, y) = (f32::from(column) - middle_x, f32::from(row) * 2.0 - middle_y);
            if let Some(cell) = buffer.cell_mut((area.x + column, area.y + row)) {
                cell.set_char('▀').set_style(Style::new().fg(sample(x, y)).bg(sample(x, y + 1.0)));
            }
        }
    }
}

/// Brightness at a point, counted from the middle of the star. The shapes go about 6 to each side.
pub fn glow(stage: Stage, x: f32, y: f32, time: f32) -> f32 {
    let (r, angle) = (x.hypot(y), y.atan2(x));
    let wave = |rays: f32, turns: f32| (rays * angle + TAU * turns * time).sin();
    // A disk with a soft edge and light around it.
    let ball = |radius: f32, halo: f32| {
        if r < radius { 1.0 - 0.3 * (r / radius).powi(3) } else { 0.62 * (-(r - radius) / halo).exp() }
    };
    let fade = ((6.5 - r) / 1.5).clamp(0.0, 1.0);
    match stage {
        Stage::Void => {
            let spot = noise((x + 20.0).floor() as i32, (y + 20.0).floor() as i32);
            if spot > 0.93 { 0.3 + 0.5 * (spot - 0.93) / 0.07 } else { 0.0 }
        }
        Stage::Nebula => {
            let cloud = (x * 0.9 + (y * 0.8 + TAU * time).sin()).sin() * (y * 0.7 - x * 0.35).cos();
            (0.42 + 0.3 * cloud) * fade * (1.0 - r / 9.0)
        }
        Stage::Sun => ball(3.4, 0.9 + 0.1 * wave(0.0, 1.0)) * fade,
        Stage::Flares => {
            let ray = wave(5.0, 1.0).max(0.0).powi(2) + 0.5 * wave(3.0, -1.0).max(0.0);
            ball(2.7 + 0.25 * wave(3.0, 1.0), 0.5 + 1.9 * ray) * fade
        }
        Stage::Giant => ball(4.7 + 0.3 * wave(0.0, 1.0), 0.6) * (0.86 + 0.14 * (x * 1.3 + wave(2.0, 1.0)).sin()) * fade,
        Stage::Pulsar => {
            // Two beams that sweep around a tiny star.
            let (sin, cos) = (TAU * (time * 0.5 - 0.1)).sin_cos();
            let (along, across) = ((x * cos + y * sin).abs(), (y * cos - x * sin).abs());
            let beam = (-(across / (0.35 + along * 0.1)).powi(2)).exp() * (1.0 - along / 7.5).max(0.0);
            ball(1.3, 0.7).max(beam)
        }
        Stage::Eclipse => {
            if r < 3.3 {
                return 0.0;
            }
            let ring = (-(r - 3.3) / (0.9 + 0.5 * wave(4.0, 1.0).max(0.0))).exp();
            // The first light on one side, like a diamond on the ring.
            let diamond = (-((x - 2.6).powi(2) + (y + 2.4).powi(2)) / 1.2).exp();
            ring.max(diamond) * fade
        }
        Stage::Supernova => {
            let shell = 3.2 + 2.0 * time;
            let blast = (-((r - shell) / 0.8).powi(2)).exp() * (0.55 + 0.3 * wave(7.0, 1.0)) * (1.2 - time * 0.6);
            let rays = (wave(4.0, 0.0).abs().powi(8)) * (1.0 - r / 7.0).max(0.0);
            ball(1.6, 0.9).max(blast).max(rays) * fade
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_urgent_state_picks_the_star() {
        let mut state = RepositoryState { has_commits: true, ..Default::default() };
        assert_eq!(Stage::of(Some(&state)), Stage::Sun);
        (state.ahead, state.behind) = (1, 1);
        assert_eq!(Stage::of(Some(&state)), Stage::Pulsar);
        state.changed = 1;
        assert_eq!(Stage::of(Some(&state)), Stage::Flares);
        state.staged = 1;
        assert_eq!(Stage::of(Some(&state)), Stage::Giant);
        state.conflicts = 1;
        assert_eq!(Stage::of(Some(&state)), Stage::Supernova);
        assert_eq!(Stage::of(None), Stage::Void);
    }
}
