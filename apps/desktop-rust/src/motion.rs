// Motion: one curve family and three speeds for the whole shell. Every hover,
// reveal, sweep and glyph cross-fade goes through here, so nothing in the app
// animates on a schedule of its own and the interface reads as one object.

use eframe::egui::{Context, Id};

/// Hover and press feedback — fast enough to feel instant.
pub const FAST: f32 = 0.12;
/// Content entering, popovers opening, glyph cross-fades.
pub const BASE: f32 = 0.20;
/// Page changes, sheets and the loading sweep.
pub const SLOW: f32 = 0.34;

/// Decelerating: leaves quickly, settles softly.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A stronger deceleration for things that travel (cards, lines, sheets).
pub fn ease_out_quint(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(5)
}

pub fn ease_in_out_sine(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

/// A 0→1 ramp that starts the first frame this id is drawn, eased. egui keeps
/// the clock per id and drops ids that stop being drawn, so scrolling a long
/// shelf never grows the animation table.
pub fn ramp(ctx: &Context, id: Id, duration: f32) -> f32 {
    ease_out_quint(ctx.animate_bool_with_time(id, true, duration.max(0.001)))
}

/// A 0→1 ramp that follows a boolean, eased.
pub fn follow(ctx: &Context, id: Id, on: bool, duration: f32) -> f32 {
    ease_out(ctx.animate_bool_with_time(id, on, duration.max(0.001)))
}

/// A looping 0..1 phase for the loading sweep, eased so the highlight lingers
/// at the ends of its travel instead of snapping back.
pub fn sweep(time: f64, period: f32) -> f32 {
    let p = period.max(0.05);
    let phase = (time as f32 / p).rem_euclid(1.0);
    ease_in_out_sine(phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_are_pinned_at_both_ends() {
        for f in [ease_out, ease_out_quint, ease_in_out_sine] {
            assert!((f(0.0) - 0.0).abs() < 1e-6, "{f:?}(0)");
            assert!((f(1.0) - 1.0).abs() < 1e-6, "{f:?}(1)");
        }
    }

    #[test]
    fn easings_never_overshoot_or_reverse() {
        for f in [ease_out, ease_out_quint, ease_in_out_sine] {
            let mut last = -1.0;
            for i in 0..=200 {
                let v = f(i as f32 / 200.0);
                assert!((-1e-4..=1.0 + 1e-4).contains(&v), "{f:?}({i}) = {v}");
                assert!(v >= last - 1e-4, "{f:?} went backwards at {i}");
                last = v;
            }
        }
    }

    #[test]
    fn easing_clamps_out_of_range_input() {
        assert_eq!(ease_out(-3.0), 0.0);
        assert_eq!(ease_out(9.0), 1.0);
        assert_eq!(ease_out_quint(-0.5), 0.0);
        assert_eq!(ease_in_out_sine(2.0), 1.0);
    }

    #[test]
    fn sweep_stays_inside_the_unit_interval_and_wraps() {
        let mut last = -1.0_f32;
        let mut wraps = 0;
        for i in 0..1000 {
            let t = i as f64 * 0.017;
            let v = sweep(t, 1.8);
            assert!((0.0..=1.0).contains(&v), "sweep({t}) = {v}");
            if v + 0.05 < last {
                wraps += 1;
            }
            last = v;
        }
        assert!(wraps >= 8, "expected the sweep to loop, saw {wraps} wraps");
    }

    #[test]
    fn sweep_handles_a_degenerate_period() {
        assert!((0.0..=1.0).contains(&sweep(0.4, 0.0)));
        assert!((0.0..=1.0).contains(&sweep(-3.0, 1.5)));
    }
}
