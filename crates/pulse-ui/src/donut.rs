//! A ring made of arcs, for CPU and memory tiles. `arcs` is pure geometry; `Donut` draws it on a canvas.
use cosmic::iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, stroke};
use cosmic::iced::{Color, Point, Radians, Rectangle, mouse};
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc { pub start: f32, pub sweep: f32, pub tag: usize }

/// Slices of `(value, tag)` laid clockwise from 12 o'clock on a ring that represents `total`. `gap` is subtracted from each arc in radians.
pub fn arcs(slices: &[(f32, usize)], total: f32, gap: f32) -> Vec<Arc> {
    if total <= 0.0 { return Vec::new(); }
    let mut used = 0.0f32;
    let mut out = Vec::new();
    for &(v, tag) in slices {
        let v = v.max(0.0).min(total - used);
        if v <= 0.0 { continue; }
        let start = -FRAC_PI_2 + used / total * TAU;
        let sweep = (v / total * TAU - gap).max(0.0);
        out.push(Arc { start: start + gap / 2.0, sweep, tag });
        used += v;
    }
    out
}

pub struct Donut {
    pub arcs: Vec<(Arc, Color)>,
    pub track: Color,
    pub width: f32,
}

impl<Message> canvas::Program<Message, cosmic::Theme> for Donut {
    type State = ();

    fn draw(&self, _: &(), renderer: &cosmic::Renderer, _: &cosmic::Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let radius = bounds.width.min(bounds.height) / 2.0 - self.width / 2.0;
        let ring = |start: f32, sweep: f32| Path::new(|b| b.arc(canvas::path::Arc { center, radius, start_angle: Radians(start), end_angle: Radians(start + sweep) }));
        f.stroke(&Path::circle(center, radius), Stroke { style: stroke::Style::Solid(self.track), width: self.width, ..Stroke::default() });
        for (a, color) in &self.arcs {
            if a.sweep > 0.0 {
                f.stroke(&ring(a.start, a.sweep), Stroke { style: stroke::Style::Solid(*color), width: self.width, line_cap: canvas::LineCap::Round, ..Stroke::default() });
            }
        }
        vec![f.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn slices_fill_the_ring_in_proportion_and_leave_the_remainder_empty() {
        let a = arcs(&[(30.0, 0), (10.0, 1)], 100.0, 0.0);
        assert_eq!(a.len(), 2);
        assert!((a[0].sweep - 0.3 * TAU).abs() < 1e-5 && (a[1].sweep - 0.1 * TAU).abs() < 1e-5);
        assert!((a[1].start - (a[0].start + a[0].sweep)).abs() < 1e-5);
        assert_eq!(a[0].tag, 0);
    }

    #[test]
    fn gaps_shrink_each_arc_and_never_make_one_negative() {
        let a = arcs(&[(50.0, 0), (0.5, 1)], 100.0, 0.2);
        assert!(a.iter().all(|x| x.sweep >= 0.0));
        assert!(a[0].sweep < 0.5 * TAU);
    }

    #[test]
    fn nothing_to_draw_for_empty_or_zero_totals() {
        assert!(arcs(&[], 100.0, 0.0).is_empty());
        assert!(arcs(&[(5.0, 0)], 0.0, 0.0).is_empty());
        assert!(arcs(&[(0.0, 0)], 10.0, 0.0).is_empty());
    }

    #[test]
    fn values_over_the_total_are_clamped_to_a_full_ring() {
        let a = arcs(&[(80.0, 0), (80.0, 1)], 100.0, 0.0);
        let sum: f32 = a.iter().map(|x| x.sweep).sum();
        assert!(sum <= TAU + 1e-4);
    }
}
