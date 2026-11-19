//! Small stroke icons painted as vectors in the current theme color.

use rake::gpui::{self, IntoElement, PathBuilder, Rgba, Styled, point, px};

#[derive(Clone, Copy)]
pub(crate) enum Glyph {
    Check,
    Dash,
    Chevron(bool),
    Plus,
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
                Glyph::Plus => &[&[(12., 5.), (12., 19.)], &[(5., 12.), (19., 12.)]],
                Glyph::Warning => &[
                    &[(12., 3.), (22., 21.), (2., 21.), (12., 3.)],
                    &[(12., 9.), (12., 14.)],
                    &[(12., 17.), (12., 18.)],
                ],
            };
            let stroke = match kind {
                Glyph::Check | Glyph::Dash => 4.,
                Glyph::Chevron(_) => 3.,
                Glyph::Plus => 2.5,
                Glyph::Warning => 1.8,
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
