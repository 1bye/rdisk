use crate::Theme;
use rake::gpui::{self, IntoElement, Pixels, Rgba, Styled, point, px, size};
use std::ops::Range;

#[derive(Clone, Copy)]
pub(crate) struct Band {
    pub bytes: u64,
    pub colors: [Rgba; 4],
    pub radius: f32,
    /// Paints a ring instead of a filled dot, used for free space.
    pub hollow: bool,
}

impl Band {
    pub fn new(bytes: u64, color: Rgba, radius: f32) -> Self {
        Self {
            bytes,
            colors: [color; 4],
            radius,
            hollow: false,
        }
    }
}

fn pitch(rows: usize) -> f32 {
    if rows < 8 { 6. } else { 7. }
}

pub(crate) fn columns(width: Pixels, rows: usize) -> usize {
    (f32::from(width) / pitch(rows)).floor() as usize
}

pub(crate) fn band_end(bytes: u64, total: u64, count: usize) -> usize {
    if total == 0 {
        0
    } else {
        (bytes as f64 / total as f64 * count as f64).round() as usize
    }
}

pub(crate) fn head_column(progress: f32, columns: usize) -> usize {
    ((progress * columns as f32) as usize).min(columns.saturating_sub(1))
}

pub(crate) fn dots<const N: usize>(
    theme: Theme,
    rows: usize,
    bands: [Band; N],
    scan_head: Option<f32>,
) -> impl IntoElement {
    let pitch = pitch(rows);
    let total = bands
        .iter()
        .fold(0u64, |sum, band| sum.saturating_add(band.bytes));
    let mut end = 0u64;
    let bands = bands.map(|band| {
        end = end.saturating_add(band.bytes);
        (end, band.colors, band.radius, band.hollow)
    });
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let clip = bounds.intersect(&window.content_mask().bounds);
            if clip.is_empty() {
                return;
            }

            let columns = columns(bounds.size.width, rows);
            let count = columns * rows;
            let first = (f32::from(clip.left() - bounds.left()) / pitch).floor() as usize;
            let last =
                ((f32::from(clip.right() - bounds.left()) / pitch).ceil() as usize).min(columns);
            let top = (f32::from(clip.top() - bounds.top()) / pitch).floor() as usize;
            let bottom =
                ((f32::from(clip.bottom() - bounds.top()) / pitch).ceil() as usize).min(rows);
            let head = scan_head.map(|progress| head_column(progress, columns));

            window.paint_layer(clip, |window| {
                let mut paint = |index: usize, color: Rgba, radius: f32, hollow: bool| {
                    let origin = bounds.origin
                        + point(
                            px((index / rows) as f32 * pitch + pitch / 2. - radius),
                            px((index % rows) as f32 * pitch + pitch / 2. - radius),
                        );
                    let diameter = px(radius * 2.);
                    let dot = gpui::Bounds::new(origin, size(diameter, diameter));
                    window.paint_quad(if hollow {
                        gpui::fill(dot, gpui::transparent_black())
                            .corner_radii(px(radius))
                            .border_widths(px(0.8))
                            .border_color(color)
                    } else {
                        gpui::fill(dot, color).corner_radii(px(radius))
                    });
                };
                let mut paint_band = |indices: Range<usize>, colors: &[Rgba], radius, hollow| {
                    let start = indices.start.max(first * rows);
                    let end = indices.end.min(last * rows);
                    for index in start..end {
                        if !(top..bottom).contains(&(index % rows)) {
                            continue;
                        }
                        let pattern = ((index as u64).wrapping_mul(0x9E37_79B9) >> 22) as usize;
                        if head == Some(index / rows) {
                            paint(index, theme.ink, 1.9, false);
                        } else {
                            paint(index, colors[pattern % colors.len()], radius, hollow);
                        }
                    }
                };
                let mut start = 0;
                for (bytes, colors, radius, hollow) in &bands {
                    let end = band_end(*bytes, total, count);
                    paint_band(start..end, colors, *radius, *hollow);
                    start = end;
                }
                paint_band(start..count, &[theme.unmeasured], 1.1, false);
            });
        },
    )
    .w_full()
    .h(Pixels::from(rows as f32 * pitch))
    .flex_shrink_0()
}
