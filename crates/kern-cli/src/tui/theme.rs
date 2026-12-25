use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const BG: Color = rgb(0x050304);
pub const PANEL: Color = rgb(0x1a1015);
pub const RAISED: Color = rgb(0x301a24);
/// Behind what the mouse selected.
pub const SELECTED: Color = rgb(0x7a2d52);
pub const LINE: Color = rgb(0x593343);
pub const TEXT: Color = rgb(0xffffff);
pub const MUTED: Color = rgb(0xbda5af);
pub const ACCENT: Color = rgb(0xff4a95);
pub const GREEN: Color = rgb(0x7be0a4);
pub const RED: Color = rgb(0xff9a7a);
pub const YELLOW: Color = rgb(0xffd9a0);
pub const ADDED: Color = rgb(0x10341f);
pub const REMOVED: Color = rgb(0x44200f);

pub fn span(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color))
}

pub fn bold(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color).add_modifier(Modifier::BOLD))
}
