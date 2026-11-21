use crate::Theme;
use rake::gpui::{self, IntoElement, Pixels, Rgba, Styled, point, px, size};
use std::ops::Range;

pub(crate) struct Band<'a> {
    pub bytes: u64,
    pub colors: &'a [Rgba],
    pub radius: f32,
}

impl<'a> Band<'a> {
    pub fn new(bytes: u64, color: &'a Rgba, radius: f32) -> Self {
        Self {
            bytes,
            colors: std::slice::from_ref(color),
            radius,
        }
    }
}

pub(crate) fn dots(
    theme: Theme,
    rows: usize,
    bands: &[Band<'_>],
    scan_head: Option<f32>,
) -> impl IntoElement {
    let mini = rows == 3;
    let pitch = if mini { 6. } else { 7. };
    let total = bands
        .iter()
        .fold(0u64, |sum, band| sum.saturating_add(band.bytes));
    let mut end = 0u64;
    let bands: Vec<_> = bands
        .iter()
        .map(|band| {
            end = end.saturating_add(band.bytes);
            (end, band.colors.to_vec(), band.radius)
        })
        .collect();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let columns = (f32::from(bounds.size.width) / pitch).floor() as usize;
            let count = columns * rows;
            let head = scan_head.map(|progress| {
                ((progress * columns as f32) as usize).min(columns.saturating_sub(1))
            });
            let mut paint = |index: usize, color, radius| {
                let origin = bounds.origin
                    + point(
                        px((index / rows) as f32 * pitch + pitch / 2. - radius),
                        px((index % rows) as f32 * pitch + pitch / 2. - radius),
                    );
                let diameter = px(radius * 2.);
                window.paint_quad(
                    gpui::fill(gpui::Bounds::new(origin, size(diameter, diameter)), color)
                        .corner_radii(px(radius)),
                );
            };
            let mut paint_band = |indices: Range<usize>, colors: &[Rgba], radius| {
                for index in indices {
                    let pattern = ((index as u64).wrapping_mul(0x9E37_79B9) >> 22) as usize;
                    if head == Some(index / rows) {
                        paint(index, theme.ink, 1.9);
                    } else {
                        paint(index, colors[pattern % colors.len()], radius);
                    }
                }
            };
            let mut start = 0;
            for (bytes, colors, radius) in &bands {
                let end = if total == 0 {
                    0
                } else {
                    (*bytes as f64 / total as f64 * count as f64).round() as usize
                };
                paint_band(start..end, colors, *radius);
                start = end;
            }
            paint_band(start..count, &[theme.unmeasured], 1.1);
        },
    )
    .w_full()
    .h(Pixels::from(rows as f32 * pitch))
    .flex_shrink_0()
}
