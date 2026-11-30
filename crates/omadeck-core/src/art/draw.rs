//! The moving parts of a live key: the bottom bar, the history graph and the arc gauge. Plain
//! pixel work on an opaque key image; text is drawn by the caller.

use image::Rgba;

use crate::render::RgbaImage;
use crate::theme::Rgb;

/// A bar across the bottom edge: `fill` for the first `progress` of its width, `track` after.
pub fn bar(img: &mut RgbaImage, progress: f32, track: Rgb, fill: Rgb) {
    let (w, h) = img.dimensions();
    let bar = (h / 18).max(3).min(h);
    let filled = (w as f32 * progress.clamp(0.0, 1.0)).round() as u32;
    for y in h - bar..h {
        for x in 0..w {
            let c = if x < filled { fill } else { track };
            img.put_pixel(x, y, Rgba([c.0, c.1, c.2, 255]));
        }
    }
}

fn blend(img: &mut RgbaImage, x: u32, y: u32, c: Rgb, a: f32) {
    if a <= 0.0 {
        return;
    }
    let p = img.get_pixel_mut(x, y);
    let a = a.min(1.0);
    let m = |d: u8, s: u8| (d as f32 * (1.0 - a) + s as f32 * a).round() as u8;
    p.0 = [m(p.0[0], c.0), m(p.0[1], c.1), m(p.0[2], c.2), 255];
}

/// A history graph across the whole width, between `top` (1.0) and the bottom edge (0.0).
///
/// `columns` are oldest first and right-aligned in `cap` columns, each `width / cap` pixels
/// wide. A `None` column is left as it is, and the line isn't joined across it. `color` gives
/// a column's colour from its value (so a threshold colours only the columns above it); the
/// area under the line is that colour faded into `bg`.
pub fn spark(
    img: &mut RgbaImage,
    columns: impl ExactSizeIterator<Item = Option<f32>>,
    cap: usize,
    top: f32,
    bg: Rgb,
    color: impl Fn(f32) -> Rgb,
) {
    let (w, h) = img.dimensions();
    let cap = cap.max(columns.len()).max(1);
    let first = cap - columns.len();
    let line = (h as f32 / 36.0).max(1.0);
    let span = h as f32 - top;
    let y_of = |v: f32| h as f32 - v * span;
    let mut prev: Option<f32> = None;
    for (n, v) in columns.enumerate() {
        let col = first + n;
        let (x0, x1) = ((col * w as usize / cap) as u32, (((col + 1) * w as usize) / cap) as u32);
        let Some(v) = v else {
            prev = None;
            continue;
        };
        let c = color(v);
        let area = bg.mix(c, 0.32);
        let y = y_of(v);
        // The line runs from the previous column's level to this one's, so steps stay joined.
        let (lo, hi) = match prev {
            Some(p) => (y.min(y_of(p)), y.max(y_of(p))),
            None => (y, y),
        };
        let line_top = lo - line / 2.0;
        let line_bottom = hi + line / 2.0;
        // Rows above the line are untouched.
        let first_row = (line_top.floor().max(0.0) as u32).min(h);
        for x in x0..x1.min(w) {
            for py in first_row..h {
                let (a, b) = (py as f32, py as f32 + 1.0);
                // Coverage of this pixel row by the line band and by the area under it.
                let on_line = (b.min(line_bottom) - a.max(line_top)).clamp(0.0, 1.0);
                let under = (b - a.max(line_bottom)).clamp(0.0, 1.0);
                blend(img, x, py, area, under);
                blend(img, x, py, c, on_line);
            }
        }
        prev = Some(v);
    }
}

/// Where the gauge sits in a key of `size` pixels: centre, outer radius, ring thickness.
pub fn gauge_geometry(size: u32) -> (f32, f32, f32, f32) {
    let s = size as f32;
    (s / 2.0, s * 0.48, s * 0.44, s * 0.105)
}

/// The arc runs clockwise from 135° (bottom left) through the top to 45° (bottom right).
const START_DEG: f32 = 135.0;
const SWEEP_DEG: f32 = 270.0;

/// The pixels of a gauge's ring in a key of one size, worked out once: where each sits along
/// the arc and how much of it the ring covers. Filling a gauge is then plain arithmetic.
#[derive(Debug, Clone)]
pub struct GaugeRing {
    size: u32,
    /// x, y, coverage, position along the arc (0–1 on it, past 1 in the gap), distance from
    /// the centre.
    pixels: Vec<(u32, u32, f32, f32, f32)>,
}

impl GaugeRing {
    pub fn new(size: u32) -> Self {
        let (cx, cy, r_out, thick) = gauge_geometry(size);
        let r_in = r_out - thick;
        let sweep = SWEEP_DEG.to_radians();
        let mut pixels = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let d = (dx * dx + dy * dy).sqrt();
                let radial = ((d - r_in).min(r_out - d) + 0.5).clamp(0.0, 1.0);
                if radial <= 0.0 {
                    continue;
                }
                // Position along the arc, 0 at the start, 1 at the end; past the end it's the gap.
                let deg = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                let along = (deg - START_DEG).rem_euclid(360.0) / SWEEP_DEG;
                // Signed distance in pixels from the nearer end of the arc: positive inside.
                let inside =
                    if along <= 1.0 { along.min(1.0 - along) } else { -(along - 1.0).min(360.0 / SWEEP_DEG - along) };
                let cover = radial * (0.5 + inside * sweep * d).clamp(0.0, 1.0);
                if cover > 0.0 {
                    pixels.push((x, y, cover, along, d));
                }
            }
        }
        Self { size, pixels }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// How much of a ring pixel is fill (0 track … 1 fill) at `progress`.
    fn filled(progress: Option<f32>, along: f32, d: f32) -> f32 {
        let sweep = SWEEP_DEG.to_radians();
        match progress.map(|p| p.clamp(0.0, 1.0)) {
            None => 0.0,
            Some(p) if along <= 1.0 => ((p - along) * sweep * d + 0.5).clamp(0.0, 1.0),
            // The soft edge just past either end: past the far end it's filled only when the
            // gauge is full, before the start whenever there's anything to show.
            Some(p) if along < (1.0 + 360.0 / SWEEP_DEG) / 2.0 => f32::from(u8::from(p >= 1.0)),
            Some(p) => f32::from(u8::from(p > 0.0)),
        }
    }

    /// The whole gauge, blended over what's there.
    pub fn draw(&self, img: &mut RgbaImage, progress: Option<f32>, track: Rgb, fill: Rgb) {
        for &(x, y, cover, along, d) in &self.pixels {
            blend(img, x, y, track.mix(fill, Self::filled(progress, along, d)), cover);
        }
    }

    /// Only the filled part, over a key that has the empty gauge on `bg` already (from
    /// [`GaugeRing::draw`] with no progress): the result is exactly the gauge with `progress`.
    pub fn fill(&self, img: &mut RgbaImage, progress: f32, bg: Rgb, track: Rgb, fill: Rgb) {
        for &(x, y, cover, along, d) in &self.pixels {
            let f = Self::filled(Some(progress), along, d);
            if f > 0.0 {
                img.put_pixel(x, y, Rgba([bg.0, bg.1, bg.2, 255]));
                blend(img, x, y, track.mix(fill, f), cover);
            }
        }
    }
}

/// A 270° arc gauge open at the bottom: `track` all the way round, `fill` over the first
/// `progress` of it (none for `None`). Edges are anti-aliased.
pub fn gauge(img: &mut RgbaImage, progress: Option<f32>, track: Rgb, fill: Rgb) {
    GaugeRing::new(img.width().min(img.height())).draw(img, progress, track, fill);
}

/// [`GaugeRing::fill`] without a ring at hand.
pub fn gauge_fill(img: &mut RgbaImage, progress: f32, bg: Rgb, track: Rgb, fill: Rgb) {
    GaugeRing::new(img.width().min(img.height())).fill(img, progress, bg, track, fill);
}

#[cfg(test)]
mod tests {
    use super::*;

    const BG: Rgb = Rgb(10, 10, 10);
    const RED: Rgb = Rgb(255, 0, 0);
    const BLUE: Rgb = Rgb(0, 0, 255);

    fn key() -> RgbaImage {
        RgbaImage::from_pixel(72, 72, Rgba([BG.0, BG.1, BG.2, 255]))
    }

    fn px(img: &RgbaImage, x: u32, y: u32) -> Rgb {
        let p = img.get_pixel(x, y);
        Rgb(p[0], p[1], p[2])
    }

    #[test]
    fn a_progress_bar_fills_the_bottom_edge_in_proportion() {
        let mut img = key();
        bar(&mut img, 0.25, BLUE, RED);
        assert_eq!(px(&img, 0, 71), RED);
        assert_eq!(px(&img, 17, 71), RED);
        assert_eq!(px(&img, 18, 71), BLUE);
        assert_eq!(px(&img, 71, 71), BLUE);
        assert_eq!(px(&img, 0, 68), RED, "the bar is 4 px tall on a 72 px key");
        assert_eq!(px(&img, 0, 67), BG, "nothing above the bar is touched");
        assert_eq!(px(&img, 40, 10), BG);
    }

    /// The topmost pixel row in column `x` that the graph changed, if any.
    fn top_of(img: &RgbaImage, x: u32) -> Option<u32> {
        (0..img.height()).find(|y| px(img, x, *y) != BG)
    }

    #[test]
    fn a_spark_is_right_aligned_one_column_per_sample() {
        let mut img = key();
        // 72 columns on a 72 px key: one pixel each, the 3 samples in the last 3 pixels.
        spark(&mut img, [Some(0.5), Some(1.0), Some(0.0)].into_iter(), 72, 0.0, BG, |_| RED);
        assert_eq!(top_of(&img, 68), None, "left of the samples is untouched");
        assert!(top_of(&img, 69).unwrap().abs_diff(36) <= 1, "0.5 is half way up");
        assert!(top_of(&img, 70).unwrap() <= 1, "1.0 reaches the top");
        assert!(top_of(&img, 71).is_some(), "0.0 still draws its line at the bottom");
    }

    #[test]
    fn a_spark_on_a_bigger_key_uses_wider_columns() {
        let mut img = RgbaImage::from_pixel(144, 144, Rgba([BG.0, BG.1, BG.2, 255]));
        spark(&mut img, [Some(0.5)].into_iter(), 72, 0.0, BG, |_| RED);
        assert_eq!((top_of(&img, 141), top_of(&img, 142).is_some(), top_of(&img, 143).is_some()), (None, true, true));
    }

    #[test]
    fn a_gap_in_the_history_is_left_empty_and_not_joined() {
        let mut img = key();
        spark(&mut img, [Some(0.9), None, Some(0.9)].into_iter(), 72, 0.0, BG, |_| RED);
        assert_eq!(top_of(&img, 70), None, "the gap column is untouched");
        assert!(top_of(&img, 69).is_some() && top_of(&img, 71).is_some());
    }

    #[test]
    fn a_step_in_the_history_is_joined_by_the_line() {
        let mut img = key();
        spark(&mut img, [Some(0.0), Some(1.0)].into_iter(), 72, 0.0, BG, |_| RED);
        // The rising column has the line all the way from the bottom level to the top.
        assert_eq!(px(&img, 71, 36), RED);
    }

    #[test]
    fn spark_columns_are_coloured_by_their_own_value() {
        let mut img = key();
        spark(&mut img, [Some(0.2), Some(0.9)].into_iter(), 72, 0.0, BG, |v| if v >= 0.8 { RED } else { BLUE });
        assert_eq!(px(&img, 70, top_of(&img, 70).unwrap() + 1), BLUE);
        assert_eq!(px(&img, 71, 20), RED);
    }

    #[test]
    fn the_area_under_the_line_is_the_line_colour_faded() {
        let mut img = key();
        spark(&mut img, [Some(0.5)].into_iter(), 72, 0.0, BG, |_| RED);
        assert_eq!(px(&img, 71, 60), BG.mix(RED, 0.32));
    }

    /// A point on the arc's centre line at `along` (0 = start, 1 = end).
    fn on_arc(along: f32) -> (u32, u32) {
        let (cx, cy, r, t) = gauge_geometry(72);
        let a = (START_DEG + along * SWEEP_DEG).to_radians();
        let rm = r - t / 2.0;
        ((cx + rm * a.cos()).round() as u32, (cy + rm * a.sin()).round() as u32)
    }

    #[test]
    fn a_gauge_fills_its_arc_in_proportion() {
        let mut img = key();
        gauge(&mut img, Some(0.5), BLUE, RED);
        let (x, y) = on_arc(0.25);
        assert_eq!(px(&img, x, y), RED, "a quarter of the way round is filled");
        let (x, y) = on_arc(0.75);
        assert_eq!(px(&img, x, y), BLUE, "three quarters round is track");
        let (x, y) = on_arc(0.5);
        assert!(x == 36 && y < 20, "half way is the top centre: {x},{y}");
        assert_eq!(px(&img, 36, 36), BG, "the middle is left for the value");
        assert_eq!(px(&img, 36, 70), BG, "the bottom is open");
    }

    #[test]
    fn a_gauge_filled_over_its_empty_track_is_the_same_gauge() {
        for p in [0.0, 0.004, 0.37, 0.5, 0.999, 1.0] {
            let mut whole = key();
            gauge(&mut whole, Some(p), BLUE, RED);
            let mut layered = key();
            gauge(&mut layered, None, BLUE, RED);
            gauge_fill(&mut layered, p, BG, BLUE, RED);
            assert!(whole == layered, "{p}");
        }
    }

    #[test]
    fn an_empty_or_full_gauge_is_all_track_or_all_fill() {
        for (p, want) in [(None, BLUE), (Some(0.0), BLUE), (Some(1.0), RED)] {
            let mut img = key();
            gauge(&mut img, p, BLUE, RED);
            for along in [0.05, 0.5, 0.95] {
                let (x, y) = on_arc(along);
                assert_eq!(px(&img, x, y), want, "{p:?} at {along}");
            }
        }
    }
}
