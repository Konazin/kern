//! The colors of the window. Each theme is a color; the grounds, the lines and the texts turn to its side.

use crate::disc::{Ramp, hex};

pub struct Theme {
    /// How it is kept for the next time.
    pub key: &'static str,
    pub accent: u32,
    pub soft: u32,
    /// Code inside a sentence.
    pub code: u32,
    /// What goes against the accent.
    pub other: u32,
    /// How far its grounds are from the pink ones, in degrees.
    turn: f32,
    pub ramp: Ramp,
}

const NIGHT: u32 = 0x050304;

const fn ramp(deep: u32, strong: u32, pale: u32) -> Ramp {
    [hex(NIGHT), hex(deep), hex(strong), hex(pale), hex(0xffffff)]
}

pub static THEMES: [Theme; 5] = [
    Theme {
        key: "pink",
        accent: 0xff4a95,
        soft: 0xff8fbd,
        code: 0xffd9a0,
        other: 0xffa51f,
        turn: 0.0,
        ramp: ramp(0x4d0a2a, 0xff1f7d, 0xffb3d2),
    },
    Theme {
        key: "eclipse",
        accent: 0xffb02e,
        soft: 0xffd58a,
        code: 0xffd9a0,
        other: 0xff1f7d,
        turn: 78.0,
        ramp: ramp(0x4a2c06, 0xffa51f, 0xffe2a8),
    },
    Theme {
        key: "neptune",
        accent: 0x4aa8ff,
        soft: 0x94cbff,
        code: 0xa8e4f0,
        other: 0x9a5cff,
        turn: -98.0,
        ramp: ramp(0x0a2a52, 0x1f8dff, 0xb3dbff),
    },
    Theme {
        key: "aurora",
        accent: 0x3edb9a,
        soft: 0x8ff0c4,
        code: 0xd6eea0,
        other: 0x2fa8ff,
        turn: 172.0,
        ramp: ramp(0x06402b, 0x1fdc8c, 0xb0ffdc),
    },
    Theme {
        key: "nebula",
        accent: 0xa982ff,
        soft: 0xcbb5ff,
        code: 0xffd0ec,
        other: 0xff3d9a,
        turn: -46.0,
        ramp: ramp(0x2c1160, 0x8a4dff, 0xd8c8ff),
    },
];

impl Theme {
    /// The same color, as light and as strong, on the side of this theme.
    pub fn shift(&self, color: u32) -> u32 {
        if self.turn == 0.0 { color } else { turned(color, self.turn) }
    }
}

/// Goes around the wheel of OKLab, where colors that look equally light have the same number.
fn turned(color: u32, degrees: f32) -> u32 {
    let [r, g, b] = hex(color).map(linear);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let light = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let (a, b) =
        (1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (a, b) = (a * cos - b * sin, a * sin + b * cos);
    let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let parts = [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ];
    parts.into_iter().fold(0, |all, part| {
        let part = part.clamp(0.0, 1.0);
        let part = if part <= 0.003_130_8 { part * 12.92 } else { 1.055 * part.powf(1.0 / 2.4) - 0.055 };
        all << 8 | (part * 255.0).round() as u32
    })
}

/// How much light there is in a part of a color, from 0 to 1.
pub fn linear(part: f32) -> f32 {
    let part = part / 255.0;
    if part <= 0.040_45 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(color: u32) -> f32 {
        let [r, g, b] = hex(color).map(linear);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[test]
    fn every_theme_can_be_read() {
        assert_eq!(turned(0x593343, 0.0), 0x593343, "going nowhere changes nothing");
        for theme in &THEMES {
            let contrast = |ink: u32, ground: u32| (light(ink) + 0.05) / (light(ground) + 0.05);
            let (panel, raised) = (theme.shift(0x1a1015), theme.shift(0x301a24));
            assert!(contrast(theme.shift(0xbda5af), raised) > 4.5, "{}: quiet text", theme.key);
            assert!(contrast(theme.accent, panel) > 4.5, "{}: the accent", theme.key);
            assert!(contrast(theme.accent, theme.shift(0x1a0410)) > 4.5, "{}: text on the accent", theme.key);
            assert!(contrast(theme.code, panel) > 7.0, "{}: code", theme.key);
        }
    }
}
