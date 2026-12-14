//! Material 3 style roles (surface, containers, accent, states) taken from the active COSMIC theme, so accent, light or dark,
//! contrast and window transparency all follow the desktop. Nothing here hard-codes a colour.
use cosmic::iced::Color;

#[derive(Clone, Copy, Debug)]
pub struct Radii { pub s: f32, pub m: f32, pub l: f32, pub xl: f32, pub pill: f32 }

#[derive(Clone, Copy, Debug)]
pub struct Tonal {
    pub dark: bool,
    pub surface: Color,
    pub on_surface: Color,
    pub container: Color,
    pub on_container: Color,
    pub container_high: Color,
    pub on_container_high: Color,
    pub divider: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub accent_container: Color,
    pub on_accent_container: Color,
    pub ok: Color,
    pub on_ok: Color,
    pub warn: Color,
    pub bad: Color,
    pub on_bad: Color,
    pub radius: Radii,
}

fn c(s: cosmic::cosmic_theme::palette::Srgba) -> Color { Color::from(s) }
fn with_alpha(c: Color, a: f32) -> Color { Color { a, ..c } }

impl Tonal {
    /// Reads the live COSMIC theme. Surfaces keep their alpha when the user has window transparency on.
    pub fn from_theme(t: &cosmic::Theme) -> Tonal {
        let th = t.cosmic();
        let tr = t.transparent;
        let (bg, pr, se) = (th.background(tr), th.primary(tr), th.secondary(tr));
        let accent = c(th.accent_color());
        let r = |a: [f32; 4]| a[0];
        let m = r(th.corner_radii.radius_m);
        Tonal {
            dark: th.is_dark,
            surface: c(bg.base),
            on_surface: c(bg.on),
            container: c(pr.base),
            on_container: c(pr.on),
            container_high: c(se.base),
            on_container_high: c(se.on),
            divider: c(pr.divider),
            accent,
            on_accent: c(th.accent.on),
            accent_container: with_alpha(accent, 0.22),
            on_accent_container: c(pr.on),
            ok: c(th.success_color()),
            on_ok: c(th.success.on),
            warn: c(th.warning_color()),
            bad: c(th.destructive_color()),
            on_bad: c(th.destructive.on),
            radius: Radii {
                s: r(th.corner_radii.radius_s).max(4.0),
                m: m.max(8.0),
                l: r(th.corner_radii.radius_l).max(m).max(20.0),
                xl: r(th.corner_radii.radius_xl).max(m).max(28.0),
                pill: 999.0,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic::Theme;

    /// WCAG contrast between two opaque colours.
    fn contrast(a: Color, b: Color) -> f32 {
        let l = |c: Color| {
            let f = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
        };
        let (x, y) = (l(a) + 0.05, l(b) + 0.05);
        if x > y { x / y } else { y / x }
    }

    fn opaque(c: Color) -> Color { Color { a: 1.0, ..c } }

    #[test]
    fn text_roles_are_readable_on_their_surfaces_in_every_cosmic_theme() {
        for (name, t) in [("dark", Theme::dark()), ("light", Theme::light()), ("dark-hc", Theme::dark_hc()), ("light-hc", Theme::light_hc())] {
            let tn = Tonal::from_theme(&t);
            assert!(contrast(tn.on_surface, opaque(tn.surface)) >= 4.5, "{name} surface");
            assert!(contrast(tn.on_container, opaque(tn.container)) >= 4.5, "{name} container");
            assert!(contrast(tn.on_container_high, opaque(tn.container_high)) >= 4.5, "{name} container_high");
            assert!(contrast(tn.on_accent, opaque(tn.accent)) >= 3.0, "{name} accent");
            assert!(contrast(tn.on_bad, opaque(tn.bad)) >= 3.0, "{name} bad");
        }
    }

    #[test]
    fn the_accent_follows_the_theme_and_dark_flag_is_copied() {
        let t = Theme::dark();
        let tn = Tonal::from_theme(&t);
        let want: Color = t.cosmic().accent_color().into();
        assert_eq!((tn.accent.r, tn.accent.g, tn.accent.b), (want.r, want.g, want.b));
        assert!(tn.dark && !Tonal::from_theme(&Theme::light()).dark);
    }

    #[test]
    fn the_accent_container_is_the_accent_made_translucent() {
        let tn = Tonal::from_theme(&Theme::dark());
        assert!(tn.accent_container.a < 0.5 && tn.accent_container.a > 0.05);
        assert_eq!(tn.accent_container.r, tn.accent.r);
    }

    #[test]
    fn expressive_radii_grow_from_the_theme_radius_and_never_shrink_below_it() {
        let tn = Tonal::from_theme(&Theme::dark());
        assert!(tn.radius.s <= tn.radius.m && tn.radius.m <= tn.radius.l && tn.radius.l <= tn.radius.xl);
        assert!(tn.radius.xl >= 24.0, "large expressive containers");
        assert_eq!(tn.radius.pill, 999.0);
    }

    #[test]
    fn a_translucent_theme_keeps_the_surface_alpha_so_the_compositor_shows_through() {
        let mut t = Theme::dark();
        t.transparent = true;
        let a = Tonal::from_theme(&t).surface.a;
        t.transparent = false;
        let b = Tonal::from_theme(&t).surface.a;
        assert!(a <= b);
    }
}
