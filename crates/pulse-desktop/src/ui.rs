//! Shared look: spacing, text sizes and per-machine colours.
use cosmic::iced::Color;
use pulse_ui::tonal::Tonal;

pub const GAP: u16 = 16;
pub const PAD: u16 = 24;

/// A distinct colour for the n-th machine: the theme accent with its hue rotated, so charts follow the user's accent colour.
pub fn series_color(tn: &Tonal, n: usize) -> Color {
    let (h, s, l) = to_hsl(tn.accent);
    from_hsl((h + 47.0 * n as f32) % 360.0, s.max(0.45), l.clamp(0.45, 0.65), tn.accent.a)
}

fn to_hsl(c: Color) -> (f32, f32, f32) {
    let (mx, mn) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    let l = (mx + mn) / 2.0;
    if (mx - mn).abs() < 1e-6 { return (0.0, 0.0, l); }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == c.r { (c.g - c.b) / d + if c.g < c.b { 6.0 } else { 0.0 } } else if mx == c.g { (c.b - c.r) / d + 2.0 } else { (c.r - c.g) / d + 4.0 };
    (h * 60.0, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32, a: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    Color { r: r + m, g: g + m, b: b + m, a }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_colours_differ_and_stay_opaque_enough_to_see() {
        let tn = Tonal::from_theme(&cosmic::Theme::dark());
        let c: Vec<Color> = (0..5).map(|i| series_color(&tn, i)).collect();
        for i in 0..5 { for j in i + 1..5 { assert!((c[i].r - c[j].r).abs() + (c[i].g - c[j].g).abs() + (c[i].b - c[j].b).abs() > 0.1, "{i} vs {j}"); } }
        assert!(c.iter().all(|x| (0.0..=1.0).contains(&x.r) && (0.0..=1.0).contains(&x.g) && (0.0..=1.0).contains(&x.b)));
    }

    #[test]
    fn hsl_round_trips() {
        let c = Color { r: 0.8, g: 0.3, b: 0.1, a: 1.0 };
        let (h, s, l) = to_hsl(c);
        let d = from_hsl(h, s, l, 1.0);
        assert!((c.r - d.r).abs() < 1e-4 && (c.g - d.g).abs() < 1e-4 && (c.b - d.b).abs() < 1e-4);
    }
}
