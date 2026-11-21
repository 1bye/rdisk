//! Small stroke icons painted as vectors in the current theme color.

use rake::gpui::{self, IntoElement, PathBuilder, Rgba, Styled, point, px};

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
            };
            let stroke = match kind {
                Glyph::Check | Glyph::Dash => 4.,
                Glyph::Chevron(_) => 3.,
                Glyph::Back => 2.2,
                Glyph::Sparkle => 1.6,
                Glyph::Grid | Glyph::Finder | Glyph::Exclude | Glyph::Warning => 1.8,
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
