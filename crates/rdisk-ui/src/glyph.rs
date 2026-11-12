//! Small stroke icons painted as vectors in the current theme color.

use rake::gpui::{self, IntoElement, PathBuilder, Rgba, Styled, point, px};

#[derive(Clone, Copy)]
pub(crate) enum Glyph {
    Check,
    Dash,
    Chevron(bool),
    Sidebar,
    Plus,
}

pub(crate) fn glyph(kind: Glyph, size: f32, color: Rgba) -> gpui::AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let segments: &[&[(f32, f32)]] = match kind {
                Glyph::Check => &[&[(3., 8.), (6.5, 11.5), (13., 4.5)]],
                Glyph::Dash => &[&[(3., 8.), (13., 8.)]],
                Glyph::Chevron(false) => &[&[(6., 3.), (11., 8.), (6., 13.)]],
                Glyph::Chevron(true) => &[&[(3., 6.), (8., 11.), (13., 6.)]],
                Glyph::Sidebar => &[
                    &[(2., 3.), (14., 3.), (14., 13.), (2., 13.), (2., 3.)],
                    &[(6., 3.), (6., 13.)],
                ],
                Glyph::Plus => &[&[(8., 3.), (8., 13.)], &[(3., 8.), (13., 8.)]],
            };
            let mut path = PathBuilder::stroke(px(1.5));
            for segment in segments {
                for (index, &(x, y)) in segment.iter().enumerate() {
                    let p = bounds.origin + point(px(x * size / 16.), px(y * size / 16.));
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
