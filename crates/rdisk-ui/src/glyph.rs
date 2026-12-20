//! Small stroke icons painted as vectors in the current theme color.

use crate::motion;
use rake::gpui::{
    self, Animation, AnimationExt, IntoElement, ParentElement, PathBuilder, Rgba, Styled, point, px,
};

#[derive(Clone, Copy)]
pub(crate) enum Glyph {
    Check,
    Dash,
    Chevron(bool),
    Back,
    Sparkle,
    Grid,
    Finder,
    Exclude,
    Warning,
    Plus,
    Arrow,
}

/// A rotating arc over a faint ring, limited to 30 updates per second.
pub(crate) fn spinner(
    id: &'static str,
    size: f32,
    stroke: f32,
    color: Rgba,
    track: Rgba,
    visible: bool,
) -> gpui::AnyElement {
    let arc = move |phase| spinner_arc(size, stroke, color, track, phase);
    if visible {
        gpui::div()
            .w(px(size))
            .h(px(size))
            .flex_shrink_0()
            .with_animation(
                id,
                Animation::new(motion::SPIN)
                    .repeat_synced()
                    .with_max_fps(30.),
                move |el, phase| el.child(arc(phase)),
            )
            .into_any_element()
    } else {
        arc(0.).into_any_element()
    }
}

fn spinner_arc(size: f32, stroke: f32, color: Rgba, track: Rgba, phase: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let turn = std::f32::consts::TAU;
            let radius = size / 2. - stroke / 2.;
            let center = (size / 2., size / 2.);
            let mut arc = |from: f32, sweep: f32, color: Rgba| {
                let mut path = PathBuilder::stroke(px(stroke));
                let steps = 32;
                for step in 0..=steps {
                    let angle = from + sweep * step as f32 / steps as f32;
                    let p = bounds.origin
                        + point(
                            px(center.0 + radius * angle.cos()),
                            px(center.1 + radius * angle.sin()),
                        );
                    if step == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            arc(0., turn, track);
            arc(phase * turn, turn * 0.28, color);
        },
    )
    .w(px(size))
    .h(px(size))
    .flex_shrink_0()
}

pub(crate) fn glyph(kind: Glyph, size: f32, color: Rgba) -> gpui::AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let segments: &[&[(f32, f32)]] = match kind {
                Glyph::Check => &[&[(5., 12.), (10., 17.), (19., 7.)]],
                Glyph::Dash => &[&[(6., 12.), (18., 12.)]],
                Glyph::Chevron(false) => &[&[(9., 6.), (15., 12.), (9., 18.)]],
                Glyph::Chevron(true) => &[&[(6., 9.), (12., 15.), (18., 9.)]],
                Glyph::Back => &[&[(15., 6.), (9., 12.), (15., 18.)]],
                Glyph::Sparkle => &[&[
                    (12., 3.),
                    (14., 10.),
                    (21., 12.),
                    (14., 14.),
                    (12., 21.),
                    (10., 14.),
                    (3., 12.),
                    (10., 10.),
                    (12., 3.),
                ]],
                Glyph::Grid => &[
                    &[(4., 4.), (20., 4.), (20., 20.), (4., 20.), (4., 4.)],
                    &[(11., 4.), (11., 20.)],
                    &[(11., 13.), (20., 13.)],
                ],
                Glyph::Finder => &[
                    &[(4., 5.), (20., 5.), (20., 19.), (4., 19.), (4., 5.)],
                    &[(12., 5.), (12., 19.)],
                ],
                Glyph::Exclude => &[
                    &[
                        (12., 4.),
                        (15., 4.6),
                        (17.7, 6.3),
                        (19.4, 9.),
                        (20., 12.),
                        (19.4, 15.),
                        (17.7, 17.7),
                        (15., 19.4),
                        (12., 20.),
                        (9., 19.4),
                        (6.3, 17.7),
                        (4.6, 15.),
                        (4., 12.),
                        (4.6, 9.),
                        (6.3, 6.3),
                        (9., 4.6),
                        (12., 4.),
                    ],
                    &[(6.3, 17.7), (17.7, 6.3)],
                ],
                Glyph::Warning => &[
                    &[(12., 3.), (22., 21.), (2., 21.), (12., 3.)],
                    &[(12., 9.), (12., 14.)],
                    &[(12., 17.), (12., 18.)],
                ],
                Glyph::Plus => &[&[(12., 5.), (12., 19.)], &[(5., 12.), (19., 12.)]],
                Glyph::Arrow => &[
                    &[(5., 12.), (19., 12.)],
                    &[(13., 6.), (19., 12.), (13., 18.)],
                ],
            };
            let stroke = match kind {
                Glyph::Check | Glyph::Dash => 4.,
                Glyph::Chevron(_) => 3.,
                Glyph::Back => 2.2,
                Glyph::Sparkle => 1.6,
                Glyph::Grid
                | Glyph::Finder
                | Glyph::Exclude
                | Glyph::Warning
                | Glyph::Plus
                | Glyph::Arrow => 1.8,
            };
            let mut path = PathBuilder::stroke(px(stroke * size / 24.));
            for segment in segments {
                for (index, &(x, y)) in segment.iter().enumerate() {
                    let p = bounds.origin + point(px(x * size / 24.), px(y * size / 24.));
                    if index == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(size))
    .h(px(size))
    .flex_shrink_0()
    .into_any_element()
}
