use rune::{Color, TextStyle, hex};
use rune_kit::Kit;

pub fn c(h: &str) -> Color {
    hex(h).unwrap_or(Color::WHITE)
}

pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub card: Color,
    pub control: Color,
    pub control_hover: Color,
    pub border: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub text: Color,
    pub text_dim: Color,
    pub text_muted: Color,
    pub danger: Color,
    pub danger_soft: Color,
    pub black: Color,
}

pub fn palette() -> Palette {
    Palette {
        bg: c("#141517"),
        panel: c("#1D1F21"),
        card: c("#24272A"),
        control: c("#2E3236"),
        control_hover: c("#383D42"),
        border: c("#34383D"),
        accent: c("#16C981"),
        accent_soft: c("#133829"),
        text: c("#F3F4F6"),
        text_dim: c("#A7B0B9"),
        text_muted: c("#6D7680"),
        danger: c("#EF5350"),
        danger_soft: c("#3C1E1E"),
        black: c("#0A0B0C"),
    }
}

pub fn kit() -> Kit {
    let mut k = Kit::neutral(true);
    let accent = c("#16C981");
    k.c.bg_accent = accent;
    k.c.layer_03 = c("#35393E");
    k.c.knob = c("#16C981");
    k.c.border_base = c("#20E093");
    k.c.text_base = c("#F3F4F6");
    k.c.text_muted = c("#8E96A0");
    k
}

pub fn ts(size: f32, weight: f32) -> TextStyle {
    TextStyle {
        line_height: (size * 1.3).round(),
        ..TextStyle::new(size, weight)
    }
}

pub fn ts_mono(size: f32) -> TextStyle {
    TextStyle {
        line_height: (size * 1.35).round(),
        ..TextStyle::new(size, 400.0).mono()
    }
}
