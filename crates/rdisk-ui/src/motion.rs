//! Named motion tokens and helpers translated from the `transitions-dev` skill
//! (`.agents/skills/transitions-dev/_root.css`) for `gpui-pre` animation
//! primitives. Every animated view reads these tokens; views never carry
//! literal durations or ad-hoc easings.
//!
//! GPUI elements cannot blur, scale, or rotate: recipes that use blur map to
//! opacity alone, and scale maps to a 4–8 px offset plus opacity. `with_animation`
//! renders oneshot end states and repeating start states under reduce motion, so
//! these helpers need no per-site reduce-motion branches unless they schedule
//! work or paint in canvas code.
//!
//! Motion only runs where it explains a change of state or place: overlays,
//! accordions, and navigation slides. Click-triggered motion starts in the same
//! frame and finishes within ~200 ms; nothing decorative animates.

use rake::gpui::{
    Animation, AnimationElement, AnimationExt, ElementId, IntoElement, SpringConfig, Styled, px,
};
use std::time::Duration;

/// `--duration-micro` (80 ms): tooltip show.
pub(crate) const MICRO: Duration = Duration::from_millis(80);
/// 100 ms: checkbox fill, dropdown close — near-instant acknowledgments.
pub(crate) const SNAP: Duration = Duration::from_millis(100);
/// 120 ms: modal/scrim close, text and icon swaps, list-group fade.
pub(crate) const QUICK: Duration = Duration::from_millis(120);
/// 150 ms: dropdown open, scrim fade-in, spinner→check swap.
pub(crate) const FAST: Duration = Duration::from_millis(150);
/// 160 ms: accordion height changes (item details, plan groups, host sections).
pub(crate) const GROW: Duration = Duration::from_millis(160);
/// 180 ms: modal open, page change, map drill.
pub(crate) const OPEN: Duration = Duration::from_millis(180);
/// One leg of the error shake; the shake runs ~200 ms in total.
const SHAKE: Duration = Duration::from_millis(66);
/// Dot-matrix band chase step; six steps settle ~200 ms after the last update.
pub(crate) const BAND: Duration = Duration::from_millis(32);
/// One spinner revolution.
pub(crate) const SPIN: Duration = Duration::from_millis(900);

/// `--distance-micro` (4 px): text swap, tooltip.
pub(crate) const PX_4: f32 = 4.;
/// `--distance-small` (6 px): modal rise, dropdown, tab pill travel, shake reach.
pub(crate) const PX_6: f32 = 6.;
/// `--distance-base` (8 px): page and drill slide.
pub(crate) const PX_8: f32 = 8.;

/// CSS `cubic-bezier(x1, y1, x2, y2)`: solve `x(t) = x` by Newton–Raphson with a
/// bisection fallback, then evaluate `y(t)`. Input is clamped to `0..1`.
pub(crate) fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 {
    fn sample(a1: f32, a2: f32, t: f32) -> f32 {
        // Cubic Bézier with endpoints P0 = 0 and P3 = 1 factored out.
        let u = 1. - t;
        3. * u * u * t * a1 + 3. * u * t * t * a2 + t * t * t
    }
    fn slope(a1: f32, a2: f32, t: f32) -> f32 {
        let u = 1. - t;
        3. * u * u * a1 + 6. * u * t * (a2 - a1) + 3. * t * t * (1. - a2)
    }
    move |x: f32| {
        let x = x.clamp(0., 1.);
        if x == 0. || x == 1. {
            return x;
        }
        let mut t = x;
        for _ in 0..8 {
            let error = sample(x1, x2, t) - x;
            if error.abs() < 1e-6 {
                return sample(y1, y2, t);
            }
            let d = slope(x1, x2, t);
            if d.abs() < 1e-6 {
                break;
            }
            t = (t - error / d).clamp(0., 1.);
        }
        let (mut lo, mut hi) = (0f32, 1f32);
        while hi - lo > 1e-6 {
            let mid = (lo + hi) / 2.;
            if sample(x1, x2, mid) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        sample(y1, y2, (lo + hi) / 2.)
    }
}

/// `--ease-smooth-out` → `cubic-bezier(0.22, 1, 0.36, 1)`: opens, slides, resizes.
pub(crate) fn smooth_out() -> impl Fn(f32) -> f32 {
    cubic_bezier(0.22, 1., 0.36, 1.)
}

/// `--ease-in-out` → CSS `ease-in-out`: text and icon swaps.
pub(crate) fn in_out() -> impl Fn(f32) -> f32 {
    cubic_bezier(0.42, 0., 0.58, 1.)
}

/// Shared spring for state-driven highlights that travel between positions
/// (tab pill): critically damped, so no overshoot, settling under 200 ms.
pub(crate) fn spring() -> SpringConfig {
    SpringConfig::new(900., 60., 1.)
}

/// Fade in while drifting `from_y` px vertically to rest over `duration`
/// (negative enters from above). Use on flow elements without a set `top`.
pub(crate) fn enter<E>(
    el: E,
    id: impl Into<ElementId>,
    duration: Duration,
    from_y: f32,
) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(duration).with_easing(smooth_out()),
        move |el, t| el.opacity(t.clamp(0., 1.)).top(px(from_y * (1. - t))),
    )
}

/// Fade in while sliding horizontally from `from_x` px over `duration`.
/// Positive enters from the right (forward navigation), negative from the left.
pub(crate) fn enter_x<E>(
    el: E,
    id: impl Into<ElementId>,
    duration: Duration,
    from_x: f32,
) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(duration).with_easing(smooth_out()),
        move |el, t| el.opacity(t.clamp(0., 1.)).left(px(from_x * (1. - t))),
    )
}

/// Plain fade in over `duration`; for scrims, groups, and marks that must not
/// move.
pub(crate) fn fade_in<E>(el: E, id: impl Into<ElementId>, duration: Duration) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(duration).with_easing(smooth_out()),
        |el, t| el.opacity(t.clamp(0., 1.)),
    )
}

/// Plain fade out over [`QUICK`]; for scrims and surfaces that must not move.
pub(crate) fn fade_out<E>(el: E, id: impl Into<ElementId>) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(QUICK).with_easing(smooth_out()),
        |el, t| el.opacity((1. - t).clamp(0., 1.)),
    )
}

/// Retained-close exit for flow elements: opacity only over [`QUICK`]. Use a
/// different id than the matching `enter` so the exit restarts.
pub(crate) fn leave<E>(el: E, id: impl Into<ElementId>) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    fade_out(el, id)
}

/// Anchored entrance: slide from `base - distance` to `base` on `top` over
/// [`FAST`], fading in. For absolutely positioned overlays (dropdown panels).
pub(crate) fn enter_top<E>(
    el: E,
    id: impl Into<ElementId>,
    base: f32,
    distance: f32,
) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(FAST).with_easing(smooth_out()),
        move |el, t| {
            el.opacity(t.clamp(0., 1.))
                .top(px(base - distance * (1. - t)))
        },
    )
}

/// Anchored exit: opacity only over [`SNAP`] from `base`.
pub(crate) fn leave_top<E>(el: E, id: impl Into<ElementId>, base: f32) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(SNAP).with_easing(smooth_out()),
        move |el, t| el.opacity((1. - t).clamp(0., 1.)).top(px(base)),
    )
}

/// Recipe 04 "text swap" in-phase: fade plus `PX_4` rise over [`QUICK`].
/// The id must embed the new text so each swap replays.
pub(crate) fn swap_in<E>(el: E, id: impl Into<ElementId>) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(id, Animation::new(QUICK).with_easing(in_out()), |el, t| {
        el.opacity(t.clamp(0., 1.)).top(px(PX_4 * (1. - t)))
    })
}

/// Recipe 12 "error state shake", shortened: two `PX_6` sweeps past the origin
/// and back to rest in ~200 ms.
pub(crate) fn shake<E>(el: E, id: impl Into<ElementId>) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    const LEGS: [(f32, f32); 3] = [(0., PX_6), (PX_6, -PX_6), (-PX_6, 0.)];
    el.with_animations(
        id,
        [SHAKE; 3]
            .iter()
            .map(|d| Animation::new(*d).with_easing(smooth_out()))
            .collect(),
        move |el, ix, t| {
            let (from, to) = LEGS[ix];
            el.left(px(from + (to - from) * t))
        },
    )
}

/// Recipe 21 "accordion" open: grow `max_h` to `height` px and fade over
/// [`GROW`]. `height` must be an upper bound on the real content height.
pub(crate) fn grow<E>(el: E, id: impl Into<ElementId>, height: f32) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(GROW).with_easing(smooth_out()),
        move |el, t| {
            el.overflow_hidden()
                .max_h(px(height * t))
                .opacity(t.clamp(0., 1.))
        },
    )
}

/// Recipe 21 "accordion" close: collapse `max_h` from `height` to zero and fade
/// over [`GROW`]. Pair with a retained closing state that keeps the element
/// rendered for the duration.
pub(crate) fn shrink<E>(el: E, id: impl Into<ElementId>, height: f32) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    el.with_animation(
        id,
        Animation::new(GROW).with_easing(smooth_out()),
        move |el, t| {
            el.overflow_hidden()
                .max_h(px(height * (1. - t)))
                .opacity((1. - t).clamp(0., 1.))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_bezier_matches_known_points() {
        let linear = cubic_bezier(0., 0., 1., 1.);
        for x in [0., 0.25, 0.5, 0.75, 1.] {
            assert!((linear(x) - x).abs() < 1e-3, "linear({x})");
        }
        let ease = cubic_bezier(0.25, 0.1, 0.25, 1.);
        assert!((ease(0.5) - 0.8024).abs() < 1e-3, "css ease midpoint");
        let smooth = smooth_out();
        assert!((smooth(0.) - 0.).abs() < f32::EPSILON);
        assert!((smooth(1.) - 1.).abs() < f32::EPSILON);
        // cubic-bezier(0.22, 1, 0.36, 1) is strongly front-loaded.
        assert!(smooth(0.5) > 0.9, "smooth_out midpoint {}", smooth(0.5));
        assert!(smooth(0.25) > 0.7 && smooth(0.25) < 0.9);
        let inout = in_out();
        assert!((inout(0.5) - 0.5).abs() < 1e-3, "in_out midpoint");
        for x in [0.1, 0.33, 0.67, 0.9] {
            assert!(smooth(x) > x, "smooth_out stays ahead ({x})");
        }
    }

    #[test]
    fn cubic_bezier_is_monotonic_for_valid_controls() {
        for (x1, y1, x2, y2) in [(0.22, 1., 0.36, 1.), (0.42, 0., 0.58, 1.)] {
            let f = cubic_bezier(x1, y1, x2, y2);
            let mut last = f32::MIN;
            for i in 0..=100 {
                let y = f(i as f32 / 100.);
                assert!(y.is_finite());
                assert!(y >= last - 1e-3, "decrease at {i}");
                last = y;
            }
        }
    }

    #[test]
    fn spring_is_critically_damped_and_settles_under_200ms() {
        let (natural_frequency, damping_ratio) = spring().canonical();
        assert!((damping_ratio - 1.).abs() < 1e-3, "ζ = {damping_ratio}");
        // Critical settling time to within ~2% of target is ≈ 5.84 / ω₀.
        assert!(5.84 / natural_frequency < 0.2, "ω₀ = {natural_frequency}");
    }
}
