//! Spring motion in the spirit of Material 3 Expressive: layout and shape changes spring to their target instead of easing.

/// A damped spring with unit mass. `damping_ratio` 1.0 is critically damped (no overshoot), below 1.0 it bounces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub stiffness: f32,
    pub damping_ratio: f32,
}

impl Spring {
    /// Moves and resizes: quick, with the barest settle.
    pub const SPATIAL: Spring = Spring { stiffness: 700.0, damping_ratio: 0.9 };
    /// Colour and opacity changes: never overshoot.
    pub const EFFECTS: Spring = Spring { stiffness: 1600.0, damping_ratio: 1.0 };
    /// Playful: shape morphs and press responses.
    pub const EXPRESSIVE: Spring = Spring { stiffness: 380.0, damping_ratio: 0.6 };

    fn damping(self) -> f32 { 2.0 * self.damping_ratio * self.stiffness.sqrt() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringState {
    pub value: f32,
    pub velocity: f32,
    pub spring: Spring,
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

impl SpringState {
    pub fn at(value: f32, spring: Spring) -> Self { Self { value, velocity: 0.0, spring } }

    /// Advances by `dt` seconds toward `target`. Large gaps (a hidden window, a long frame) are split so the integration stays stable.
    pub fn step(&mut self, target: f32, dt: f32) {
        let mut left = dt.clamp(0.0, 1.0);
        const H: f32 = 1.0 / 240.0;
        while left > 0.0 {
            let h = left.min(H);
            let a = -self.spring.stiffness * (self.value - target) - self.spring.damping() * self.velocity;
            self.velocity += a * h;
            self.value += self.velocity * h;
            left -= h;
        }
    }

    pub fn settled(&self, target: f32) -> bool { (self.value - target).abs() < 1e-3 && self.velocity.abs() < 1e-2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mut s: SpringState, target: f32, secs: f32) -> (SpringState, f32) {
        let mut peak = s.value;
        for _ in 0..(secs * 240.0) as usize {
            s.step(target, 1.0 / 240.0);
            if s.value.abs() > peak.abs() { peak = s.value; }
        }
        (s, peak)
    }

    #[test]
    fn a_spring_settles_on_its_target() {
        let (s, _) = run(SpringState::at(0.0, Spring::SPATIAL), 1.0, 2.0);
        assert!((s.value - 1.0).abs() < 1e-3 && s.velocity.abs() < 1e-2);
        assert!(s.settled(1.0));
    }

    #[test]
    fn a_critically_damped_spring_never_overshoots() {
        let (_, peak) = run(SpringState::at(0.0, Spring::EFFECTS), 1.0, 2.0);
        assert!(peak <= 1.0 + 1e-3, "peak {peak}");
    }

    #[test]
    fn a_bouncy_spring_overshoots_a_little() {
        let (_, peak) = run(SpringState::at(0.0, Spring::EXPRESSIVE), 1.0, 2.0);
        assert!(peak > 1.01 && peak < 1.5, "peak {peak}");
    }

    #[test]
    fn a_big_frame_gap_does_not_blow_up() {
        let mut s = SpringState::at(0.0, Spring::SPATIAL);
        s.step(1.0, 5.0);
        assert!(s.value.is_finite() && s.value.abs() < 2.0);
    }

    #[test]
    fn interpolating_a_colour_and_radius_helpers() {
        assert_eq!(lerp(2.0, 4.0, 0.5), 3.0);
        assert_eq!(lerp(2.0, 4.0, 2.0), 6.0, "no clamping: springs may overshoot");
    }
}
