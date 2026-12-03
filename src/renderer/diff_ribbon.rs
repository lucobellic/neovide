//! Draws the curved bands a diff plugin asks for between two windows shown side by side.
//! Each band links a changed block on the left to the matching block on the right, so the
//! eye can follow a change across both windows.
//!
//! Each end of a band is tied to the text rows of its own window. When one window scrolls,
//! its end of the band slides with its text during the scroll animation.

use std::collections::HashMap;

use itertools::Itertools;
use skia_safe::BlendMode;
use skia_safe::Canvas;
use skia_safe::Color;
use skia_safe::Paint;
use skia_safe::Path;
use skia_safe::PathBuilder;
use skia_safe::Rect;

use super::RenderedWindow;
use crate::bridge::DiffRibbon;
use crate::bridge::DiffRibbonPair;
use crate::units::GridScale;

/// Where the curve control points sit across the band width, as in the JetBrains diff
/// divider. The edges leave and join each window flat.
const CONTROL: f32 = 0.3;

/// Top and thickness of the underline, measured from the top of its line.
#[derive(Clone, Copy)]
pub struct UnderlineBand {
    pub top: f32,
    pub thickness: f32,
}

/// Everything needed to draw the bands of one pair of windows, in pixels.
pub struct PairShape {
    zindex: u64,
    /// Columns around the separator, limited to the rows where both windows show text.
    clip: Rect,
    /// Cells cleared to the editor background, so diff colors do not show behind the bands.
    masks: Vec<Rect>,
    bands: Vec<(Path, Color)>,
}

/// One window seen from the band: its text rows in pixels and its side of the separator.
struct Side<'a> {
    window: &'a RenderedWindow,
    /// Left and right pixel edges of the cells this side clears.
    columns: (f32, f32),
}

impl Side<'_> {
    /// Whole pixels, so band edges meet the line colors without a faint seam.
    fn row_y(&self, row: f32, grid_scale: GridScale) -> f32 {
        self.window.text_row_y(row, grid_scale).round()
    }

    /// Top and bottom of one band end. An empty end sits on the underline of the row
    /// above, so the band continues the line the plugin draws in the buffer.
    fn extent(
        &self,
        top: f32,
        bottom: f32,
        grid_scale: GridScale,
        underline: UnderlineBand,
    ) -> (f32, f32) {
        if bottom > top {
            return (self.row_y(top, grid_scale), self.row_y(bottom, grid_scale));
        }

        let line_top = self.row_y(top - 1.0, grid_scale) + underline.top;
        (line_top, line_top + underline.thickness)
    }

    /// Rows showing diff colors under one band end: its lines, or the underlined row above.
    fn marked_rows(&self, top: f32, bottom: f32, grid_scale: GridScale) -> Option<(f32, f32)> {
        let (first, last) =
            if bottom > top { (top.floor(), bottom.ceil()) } else { (top - 1.0, top) };

        // Rows far outside the window never reach the screen.
        let rows = (self.window.grid_size.height * 2) as f32;
        let (first, last) = (first.max(-rows), last.min(rows));
        (first < last).then(|| (self.row_y(first, grid_scale), self.row_y(last, grid_scale)))
    }
}

/// Shapes of every pair whose windows are on screen, from the lowest zindex up.
pub fn shapes(
    pairs: &[DiffRibbonPair],
    windows: &HashMap<u64, RenderedWindow>,
    grid_scale: GridScale,
    underline: UnderlineBand,
) -> Vec<PairShape> {
    pairs
        .iter()
        .filter_map(|pair| {
            let left = windows.get(&pair.left).filter(|window| !window.hidden)?;
            let right = windows.get(&pair.right).filter(|window| !window.hidden)?;
            Some(pair_shape(pair, left, right, grid_scale, underline))
        })
        .sorted_by_key(|shape| shape.zindex)
        .collect()
}

/// Split off the shapes that go below a floating layer at `zindex`, like a float stacked
/// under it. The rest stay for higher layers.
pub fn take_below<'a>(shapes: &mut &'a [PairShape], zindex: u64) -> &'a [PairShape] {
    let split = shapes.partition_point(|shape| shape.zindex <= zindex);
    let (below, above) = shapes.split_at(split);
    *shapes = above;
    below
}

fn pair_shape(
    pair: &DiffRibbonPair,
    left: &RenderedWindow,
    right: &RenderedWindow,
    grid_scale: GridScale,
    underline: UnderlineBand,
) -> PairShape {
    let left_text = left.text_region(grid_scale);
    let right_text = right.text_region(grid_scale);
    let column_width = grid_scale.width();

    // The separator is the column just right of the left window. Edges sit on whole pixels,
    // so the band and the cleared cells line up exactly.
    let separator = left_text.max.x;
    let start = (separator - (pair.columns / 2) as f32 * column_width).round();
    let end = (start + pair.columns as f32 * column_width).round();
    let (separator, separator_end) = (separator.round(), (separator + column_width).round());

    let clip = Rect::new(
        start,
        left_text.min.y.max(right_text.min.y),
        end,
        left_text.max.y.min(right_text.max.y),
    );

    // Each side also clears the separator, so the gap between windows stays clean.
    let left = Side { window: left, columns: (start, separator_end) };
    let right = Side { window: right, columns: (separator, end) };

    let masks = pair
        .ribbons
        .iter()
        .flat_map(|ribbon| {
            [
                mask(&left, ribbon.left_top, ribbon.left_bottom, grid_scale),
                mask(&right, ribbon.right_top, ribbon.right_bottom, grid_scale),
            ]
        })
        .flatten()
        .collect();

    let bands = pair
        .ribbons
        .iter()
        .map(|ribbon| {
            let left_extent =
                left.extent(ribbon.left_top, ribbon.left_bottom, grid_scale, underline);
            let right_extent =
                right.extent(ribbon.right_top, ribbon.right_bottom, grid_scale, underline);
            (band_path((start, end), left_extent, right_extent), color(ribbon, pair.opacity))
        })
        .collect();

    PairShape { zindex: pair.zindex, clip, masks, bands }
}

fn mask(side: &Side, top: f32, bottom: f32, grid_scale: GridScale) -> Option<Rect> {
    let (top, bottom) = side.marked_rows(top, bottom, grid_scale)?;
    Some(Rect::new(side.columns.0, top, side.columns.1, bottom))
}

/// A band whose top and bottom edges each follow the same S curve from left to right.
fn band_path(columns: (f32, f32), left: (f32, f32), right: (f32, f32)) -> Path {
    let (start, end) = columns;
    let width = end - start;
    let (first_control, second_control) = (start + CONTROL * width, end - CONTROL * width);

    let mut builder = PathBuilder::new();
    builder.move_to((start, left.0));
    builder.cubic_to((first_control, left.0), (second_control, right.0), (end, right.0));
    builder.line_to((end, right.1));
    builder.cubic_to((second_control, right.1), (first_control, left.1), (start, left.1));
    builder.close();
    builder.detach()
}

fn color(ribbon: &DiffRibbon, opacity: f32) -> Color {
    let [_, red, green, blue] = ribbon.color.to_be_bytes();
    Color::from_argb((opacity * 255.0).round() as u8, red, green, blue)
}

/// The color the band takes on screen, matching a line with that color: the band opacity
/// mixes it with the editor `background`, and the alpha comes from the window opacity alone.
fn line_color(band: Color, background: Color) -> Color {
    let share = band.a() as f32 / 255.0;
    let mix =
        |band: u8, editor: u8| (band as f32 * share + editor as f32 * (1.0 - share)).round() as u8;
    Color::from_rgb(
        mix(band.r(), background.r()),
        mix(band.g(), background.g()),
        mix(band.b(), background.b()),
    )
}

/// Clear the cells behind the bands to `background`, then paint the bands smoothly on top.
/// Bands replace the pixels below at the window `opacity`, as Neovide paints line colors. Laying
/// them over the cleared cells instead would add both alphas, and a see through window would
/// show the bands brighter than the lines they continue.
pub fn draw(canvas: &Canvas, shapes: &[PairShape], background: Color, opacity: f32) {
    let mut mask_paint = Paint::default();
    mask_paint.set_anti_alias(false).set_blend_mode(BlendMode::Src).set_color(background);

    let mut band_paint = Paint::default();
    band_paint.set_anti_alias(true).set_blend_mode(BlendMode::Src);

    for shape in shapes {
        canvas.save();
        canvas.clip_rect(shape.clip, None, Some(false));

        for rect in &shape.masks {
            canvas.draw_rect(rect, &mask_paint);
        }
        for (path, color) in &shape.bands {
            band_paint.set_color(line_color(*color, background));
            band_paint.set_alpha_f(opacity);
            canvas.draw_path(path, &band_paint);
        }

        canvas.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_follows_both_sides() {
        let path = band_path((0.0, 40.0), (10.0, 30.0), (50.0, 60.0));
        let bounds = path.bounds();

        assert_eq!((bounds.left, bounds.right), (0.0, 40.0));
        assert_eq!((bounds.top, bounds.bottom), (10.0, 60.0));
    }

    #[test]
    fn color_carries_opacity() {
        let ribbon = DiffRibbon {
            color: 0x123456,
            left_top: 0.0,
            left_bottom: 1.0,
            right_top: 0.0,
            right_bottom: 1.0,
        };

        assert_eq!(color(&ribbon, 0.5), Color::from_argb(128, 0x12, 0x34, 0x56));
    }

    #[test]
    fn line_color_mixes_band_opacity_into_the_background() {
        let background = Color::from_argb(140, 0, 0, 0);

        assert_eq!(
            line_color(Color::from_argb(255, 200, 100, 50), background),
            Color::from_rgb(200, 100, 50)
        );
        assert_eq!(
            line_color(Color::from_argb(128, 200, 100, 50), background),
            Color::from_rgb(100, 50, 25)
        );
    }
}
