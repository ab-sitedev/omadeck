//! Key art: what the fork draws beyond upstream's static key face. A live face in one of its
//! display styles (`number`, `bar`, `spark`, `gauge`).
//!
//! Fork feature; see `docs/design/key-art.md`. Upstream's `Renderer` still does the fonts,
//! glyphs, icons and theme; a key with nothing live on it is drawn by `Renderer::render`
//! unchanged.

pub mod alert;
pub mod draw;
pub mod history;

pub use alert::Alerts;
pub use history::History;

use image::imageops;

use crate::config::{KeyConfig, Style};
use crate::live::{Display, LiveFace, LiveSource};
use crate::paths;
use crate::render::{Renderer, RgbaImage, solid};
use crate::theme::Rgb;

/// What a live key shows right now: its latest face, its source, and its history.
#[derive(Debug, Clone, Copy)]
pub struct LiveView<'a> {
    pub face: &'a LiveFace,
    pub source: &'a LiveSource,
    /// Recent `progress` values; `None` when there's no history (a one-off snapshot).
    pub history: Option<&'a History>,
}

impl<'a> LiveView<'a> {
    pub fn new(face: &'a LiveFace, source: &'a LiveSource) -> Self {
        Self { face, source, history: None }
    }
}

/// Where a spark graph's 100 % line is, as a fraction of the key's height.
const SPARK_TOP: f32 = 0.30;

/// Draws keys with their live faces.
#[derive(Debug, Default)]
pub struct KeyArt {
    /// The theme's warning and error colours.
    alerts: Alerts,
}

/// How a live key is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Layout {
    /// Upstream's key face with the value as its label (`number`/`bar` without a caption).
    Plain,
    /// Picture, value, caption (`number`/`bar` with a caption).
    Captioned,
    Spark,
    Gauge,
}

/// The colours a live key is drawn with.
#[derive(Debug, Clone, Copy)]
struct Paint {
    bg: Rgb,
    fg: Rgb,
    /// The empty part of a bar or gauge.
    track: Rgb,
    /// A bar, graph or gauge below the thresholds.
    normal: Rgb,
    /// The value text.
    value: Rgb,
    /// Picture tint (a glyph's colour).
    picture: Rgb,
}

impl KeyArt {
    /// Uses the fallback threshold colours until [`KeyArt::load_theme`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the threshold colours from the current Omarchy theme.
    pub fn load_theme(&mut self) {
        self.alerts = Alerts::load_omarchy();
    }

    pub fn set_alerts(&mut self, alerts: Alerts) {
        self.alerts = alerts;
    }

    /// `key` at `size`×`size`, with `live`'s face on it when there is one.
    pub fn render(
        &mut self,
        r: &mut Renderer,
        key: Option<&KeyConfig>,
        live: Option<LiveView<'_>>,
        style: &Style,
        size: u32,
        pressed: bool,
    ) -> RgbaImage {
        let (Some(key), Some(v)) = (key, live) else { return r.render(key, style, size, pressed) };
        let key = v.face.apply(key, v.source.default_glyph());
        let look = &v.source.look;
        let caption = v.face.caption(v.source);
        let layout = match (look.display, caption) {
            (Display::Spark, _) => Layout::Spark,
            (Display::Gauge, _) => Layout::Gauge,
            (_, Some(_)) => Layout::Captioned,
            (_, None) => Layout::Plain,
        };
        let paint = self.paint(r, &key, v, style);
        let level_color = |p: f32| self.level_color(p, v.source, paint.normal, style);
        let (mut img, has_picture) = base(r, &key, layout, caption, &paint, size);
        let s = size as f32;
        match layout {
            Layout::Plain | Layout::Captioned => {
                let value = if key.show_label { key.label.trim() } else { "" };
                match (layout, has_picture) {
                    _ if value.is_empty() => {}
                    // As upstream draws a label: one line under the picture, or a block.
                    (Layout::Plain, true) => r.draw_line(&mut img, value, s * 0.17, s * 0.86, paint.value, true),
                    (Layout::Plain, false) => r.draw_block(&mut img, value, paint.value),
                    (_, true) => r.draw_line(&mut img, value, s * 0.19, s * 0.65, paint.value, true),
                    (_, false) => r.draw_line(&mut img, value, s * 0.30, s * 0.42, paint.value, false),
                }
                if look.display == Display::Bar
                    && let Some(p) = v.face.progress
                {
                    draw::bar(&mut img, p, paint.track, level_color(p));
                }
            }
            Layout::Spark => {
                let top = s * SPARK_TOP;
                match v.history {
                    Some(h) => draw::spark(&mut img, h.columns(), h.cap(), top, paint.bg, level_color),
                    None => {
                        let one = v.face.progress.map(Some).into_iter();
                        draw::spark(&mut img, one, size as usize, top, paint.bg, level_color)
                    }
                }
                r.draw_line(&mut img, spark_value(v), s * 0.28, s * 0.52, paint.value, true);
            }
            Layout::Gauge => {
                if let Some(p) = v.face.progress {
                    draw::gauge_fill(&mut img, p, paint.bg, paint.track, level_color(p));
                }
                let (_, cy, _, _) = draw::gauge_geometry(size);
                r.draw_line(&mut img, spark_value(v), s * 0.22, cy, paint.value, false);
            }
        }
        if pressed { r.pressed(img, paint.bg, size) } else { img }
    }

    fn paint(&self, r: &Renderer, key: &KeyConfig, v: LiveView<'_>, style: &Style) -> Paint {
        let bg = r.background(Some(key), style);
        let fg = r.label_color(Some(key), style, bg);
        let themed = |own: Option<&str>| {
            own.and_then(Rgb::parse).unwrap_or(if style.follow_theme { r.theme.accent } else { fg })
        };
        let normal = themed(v.face.progress_color.as_deref());
        let value = match v.face.progress {
            Some(p) if v.source.look.tint_value => self.level_color(p, v.source, fg, style),
            _ => fg,
        };
        Paint { bg, fg, track: bg.mix(fg, 0.18), normal, value, picture: themed(key.label_color.as_deref()) }
    }

    /// `normal`, or the warning or error colour if `p` is past a threshold. A theme's colours
    /// only when the style follows the theme.
    fn level_color(&self, p: f32, source: &LiveSource, normal: Rgb, style: &Style) -> Rgb {
        let level = alert::level(p, source.look.warn, source.look.crit);
        if style.follow_theme { self.alerts.color(level, normal) } else { Alerts::default().color(level, normal) }
    }
}

/// Spark and gauge show the live value only; a face without text has none.
fn spark_value<'a>(v: LiveView<'a>) -> &'a str {
    v.face.text.as_deref().map(str::trim).unwrap_or("")
}

/// The key's picture setting: an icon path or a glyph.
fn picture_of(key: &KeyConfig) -> Option<Picture<'_>> {
    match (key.icon.as_deref(), key.glyph.as_deref().filter(|g| !g.trim().is_empty())) {
        (Some(p), _) => Some(Picture::Icon(p)),
        (None, Some(g)) => Some(Picture::Glyph(g)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
enum Picture<'a> {
    Icon(&'a str),
    Glyph(&'a str),
}

impl Renderer {
    /// The key's icon or glyph fitted to `box_px`, if it has one that loads.
    fn picture(&mut self, key: &KeyConfig, color: Rgb, box_px: u32) -> Option<RgbaImage> {
        match picture_of(key)? {
            Picture::Icon(p) => self.icon(&paths::resolve(p), box_px),
            Picture::Glyph(g) => self.glyph(g, (box_px as f32 * 0.86) as u32, color),
        }
    }
}

/// The parts of a live key that don't move: background, picture, caption, a gauge's track.
/// Also whether a picture was drawn, which decides where the value goes.
fn base(
    r: &mut Renderer,
    key: &KeyConfig,
    layout: Layout,
    caption: Option<&str>,
    paint: &Paint,
    size: u32,
) -> (RgbaImage, bool) {
    let s = size as f32;
    let mut img = solid(size, paint.bg);
    let dim = paint.fg.mix(paint.bg, 0.35);
    let mut has_picture = false;
    match layout {
        Layout::Plain => {
            // Upstream's `render_face`, with the label left for later.
            let label = key.label.trim();
            let want_label = key.show_label && !label.is_empty();
            let box_px = if want_label { (s * 0.62) as u32 } else { (s * 0.80) as u32 };
            if let Some(pic) = r.picture(key, paint.picture, box_px) {
                let x = (size - pic.width()) / 2;
                let y = if want_label {
                    ((s * 0.70 - pic.height() as f32) / 2.0 + s * 0.04).max(0.0) as u32
                } else {
                    (size - pic.height()) / 2
                };
                imageops::overlay(&mut img, &pic, x as i64, y as i64);
                has_picture = true;
            }
        }
        Layout::Captioned => {
            let box_px = (s * 0.46) as u32;
            let caption_cy = match r.picture(key, paint.picture, box_px) {
                Some(pic) => {
                    let x = (size - pic.width()) / 2;
                    let y = (s * 0.05 + (box_px as f32 - pic.height() as f32) / 2.0).max(0.0) as u32;
                    imageops::overlay(&mut img, &pic, x as i64, y as i64);
                    has_picture = true;
                    s * 0.85
                }
                None => s * 0.78,
            };
            r.draw_line(&mut img, caption.unwrap_or(""), s * 0.13, caption_cy, dim, false);
        }
        Layout::Spark => {
            if let Some(c) = caption {
                r.draw_line(&mut img, c, s * 0.13, s * 0.14, dim, false);
            }
        }
        Layout::Gauge => {
            draw::gauge(&mut img, None, paint.track, paint.track);
            if let Some(c) = caption {
                r.draw_line(&mut img, c, s * 0.13, s * 0.88, dim, false);
            }
        }
    }
    (img, has_picture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::theme::Theme;
    use std::time::{Duration, Instant};

    fn key(source: &str) -> KeyConfig {
        let src = format!("[[key]]\nindex = 3\nlabel = \"CPU\"\nbackground = \"#101010\"\n\n[key.source]\n{source}\n");
        Config::parse(&src).unwrap().keys.get(3).unwrap().clone()
    }

    fn source_of(k: &KeyConfig) -> LiveSource {
        LiveSource::of(k).unwrap().unwrap()
    }

    fn face(text: &str, progress: Option<f32>) -> LiveFace {
        LiveFace { text: Some(text.into()), progress, ..Default::default() }
    }

    fn draw(src: &str, face: &LiveFace, history: Option<&History>) -> RgbaImage {
        let k = key(src);
        let s = source_of(&k);
        let mut r = Renderer::bare();
        KeyArt::new().render(
            &mut r,
            Some(&k),
            Some(LiveView { face, source: &s, history }),
            &Style::default(),
            72,
            false,
        )
    }

    fn px(img: &RgbaImage, x: u32, y: u32) -> Rgb {
        let p = img.get_pixel(x, y);
        Rgb(p[0], p[1], p[2])
    }

    const BG: Rgb = Rgb(0x10, 0x10, 0x10);

    #[test]
    fn a_key_with_nothing_live_is_drawn_exactly_as_upstream_draws_it() {
        let k = key("type = \"cpu\"");
        let mut r = Renderer::bare();
        let style = Style::default();
        for pressed in [false, true] {
            let ours = KeyArt::new().render(&mut r, Some(&k), None, &style, 72, pressed);
            assert_eq!(ours, r.render(Some(&k), &style, 72, pressed));
        }
        assert_eq!(KeyArt::new().render(&mut r, None, None, &style, 72, false), r.render(None, &style, 72, false));
    }

    #[test]
    fn the_bar_display_is_the_default_and_draws_the_bar() {
        let with_bar = draw("type = \"cpu\"", &face("50%", Some(0.5)), None);
        let explicit = draw("type = \"cpu\"\ndisplay = \"bar\"", &face("50%", Some(0.5)), None);
        assert_eq!(with_bar, explicit);
        assert_eq!(px(&with_bar, 10, 71), Theme::default().accent, "filled half of the bar");
        assert_ne!(px(&with_bar, 60, 71), BG, "the track");
    }

    #[test]
    fn the_number_display_never_draws_a_bar() {
        let number = draw("type = \"cpu\"\ndisplay = \"number\"", &face("50%", Some(0.5)), None);
        let no_progress = draw("type = \"cpu\"", &face("50%", None), None);
        assert_eq!(number, no_progress, "number with progress looks like bar without it");
        assert_eq!(px(&number, 10, 71), BG);
    }

    #[test]
    fn a_spark_fills_the_key_with_its_history() {
        let t0 = Instant::now();
        let mut h = History::new(72, Some(Duration::from_secs(1)));
        for n in 0..72 {
            h.push(t0 + Duration::from_secs(n), if n < 36 { 0.25 } else { 0.75 });
        }
        let img = draw("type = \"cpu\"\ndisplay = \"spark\"", &face("75%", Some(0.75)), Some(&h));
        let accent = Theme::default().accent;
        let top = 72.0 * SPARK_TOP;
        let y_at = |v: f32| (72.0 - v * (72.0 - top)) as u32;
        assert_eq!(px(&img, 5, y_at(0.25)), accent, "left half: the line at 25 %");
        assert_eq!(px(&img, 5, y_at(0.75)), BG, "nothing above it");
        assert_eq!(px(&img, 60, y_at(0.75)), accent, "right half: the line at 75 %");
        assert_ne!(px(&img, 60, 70), BG, "the area under the line is filled");
    }

    #[test]
    fn a_spark_with_no_history_shows_only_the_current_sample() {
        let img = draw("type = \"cpu\"\ndisplay = \"spark\"", &face("75%", Some(0.75)), None);
        assert_ne!(px(&img, 71, 70), BG);
        assert_eq!(px(&img, 70, 70), BG, "a one-off snapshot has one column, not a made-up line");
    }

    #[test]
    fn a_gauge_shows_progress_round_an_arc() {
        let img = draw("type = \"gpu\"\nshow = \"temp\"\ndisplay = \"gauge\"", &face("72°C", Some(0.72)), None);
        let accent = Theme::default().accent;
        // Left of centre on the ring is ~1/6 of the way round, so filled; right is ~5/6, so not.
        let (cx, cy, r, t) = draw::gauge_geometry(72);
        let y = cy as u32;
        let (left, right) = ((cx - r + t / 2.0) as u32, (cx + r - t / 2.0) as u32);
        assert_eq!(px(&img, left, y), accent);
        assert_ne!(px(&img, right, y), accent);
        assert_ne!(px(&img, right, y), BG, "the rest of the ring is track");
    }

    #[test]
    fn spark_and_gauge_keys_still_show_the_pressed_ring() {
        let k = key("type = \"cpu\"\ndisplay = \"gauge\"");
        let s = source_of(&k);
        let f = face("1%", Some(0.01));
        let mut r = Renderer::bare();
        let img = KeyArt::new().render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &Style::default(), 72, true);
        assert_eq!(px(&img, 0, 0), r.theme.accent);
    }

    const YELLOW: Rgb = Rgb(0xff, 0xc2, 0x7a);
    const RED: Rgb = Rgb(0xff, 0x5f, 0x4a);

    fn themed_art() -> KeyArt {
        let mut art = KeyArt::new();
        art.set_alerts(Alerts::from_colors("yellow = \"#ffc27a\"\nred = \"#ff5f4a\"\norange = \"#ff6a3d\""));
        art
    }

    fn draw_with(art: &mut KeyArt, src: &str, face: &LiveFace, style: &Style) -> RgbaImage {
        let k = key(src);
        let s = source_of(&k);
        art.render(&mut Renderer::bare(), Some(&k), Some(LiveView::new(face, &s)), style, 72, false)
    }

    fn themed() -> Style {
        Style { follow_theme: true, ..Default::default() }
    }

    const LIMITS: &str = "warn = 0.75\ncrit = 0.9";

    #[test]
    fn a_bar_past_warn_or_crit_takes_the_alert_colour() {
        let mut art = themed_art();
        let src = format!("type = \"gpu\"\n{LIMITS}");
        for (p, want) in [(0.5, Theme::default().accent), (0.75, YELLOW), (0.8, YELLOW), (0.9, RED), (1.0, RED)] {
            let img = draw_with(&mut art, &src, &face("x", Some(p)), &themed());
            assert_eq!(px(&img, 1, 71), want, "{p}");
        }
    }

    #[test]
    fn a_gauge_past_crit_is_filled_in_the_error_colour() {
        let mut art = themed_art();
        let img = draw_with(
            &mut art,
            &format!("type = \"gpu\"\ndisplay = \"gauge\"\n{LIMITS}"),
            &face("x", Some(0.95)),
            &themed(),
        );
        let (cx, cy, r, t) = draw::gauge_geometry(72);
        assert_eq!(px(&img, (cx - r + t / 2.0) as u32, cy as u32), RED);
    }

    #[test]
    fn spark_columns_past_a_threshold_take_its_colour() {
        let t0 = Instant::now();
        let mut h = History::new(72, Some(Duration::from_secs(1)));
        h.push(t0, 0.5);
        h.push(t0 + Duration::from_secs(1), 0.95);
        let k = key(&format!("type = \"cpu\"\ndisplay = \"spark\"\n{LIMITS}"));
        let s = source_of(&k);
        let f = face("95%", Some(0.95));
        let view = LiveView { face: &f, source: &s, history: Some(&h) };
        let img = themed_art().render(&mut Renderer::bare(), Some(&k), Some(view), &themed(), 72, false);
        let y_line = |v: f32| (72.0 - v * 72.0 * (1.0 - SPARK_TOP)) as u32;
        assert_eq!(px(&img, 70, y_line(0.5)), Theme::default().accent, "the older column was normal");
        assert_eq!(px(&img, 71, y_line(0.95)), RED);
    }

    #[test]
    fn threshold_colours_win_over_a_commands_progress_color() {
        let mut art = themed_art();
        let src = format!("type = \"command\"\ncommand = \"x\"\n{LIMITS}");
        let mut f = face("x", Some(0.5));
        f.progress_color = Some("#00ff00".into());
        assert_eq!(px(&draw_with(&mut art, &src, &f, &themed()), 1, 71), Rgb(0, 255, 0), "below: the line's colour");
        f.progress = Some(0.95);
        assert_eq!(px(&draw_with(&mut art, &src, &f, &themed()), 1, 71), RED, "past crit: the error colour");
    }

    #[test]
    fn tint_value_colours_the_value_as_well() {
        let art = themed_art();
        let r = Renderer::bare();
        let paint_of = |src: &str, p: f32| {
            let k = key(src);
            let s = source_of(&k);
            let f = face("x", Some(p));
            art.paint(&r, &f.apply(&k, None), LiveView::new(&f, &s), &themed()).value
        };
        let fg = r.label_color(Some(&key("type = \"cpu\"")), &themed(), BG);
        assert_eq!(paint_of(&format!("type = \"cpu\"\n{LIMITS}"), 0.95), fg, "only the graph by default");
        assert_eq!(paint_of(&format!("type = \"cpu\"\n{LIMITS}\ntint_value = true"), 0.95), RED);
        assert_eq!(paint_of(&format!("type = \"cpu\"\n{LIMITS}\ntint_value = true"), 0.8), YELLOW);
        assert_eq!(paint_of(&format!("type = \"cpu\"\n{LIMITS}\ntint_value = true"), 0.1), fg);
    }

    #[test]
    fn without_follow_theme_the_fallback_colours_are_used() {
        let mut art = themed_art();
        let plain = Style { follow_theme: false, ..Default::default() };
        let img = draw_with(&mut art, &format!("type = \"gpu\"\n{LIMITS}"), &face("x", Some(0.95)), &plain);
        assert_eq!(px(&img, 1, 71), alert::FALLBACK_CRIT);
    }

    #[test]
    fn a_live_key_without_a_caption_is_laid_out_as_upstream_lays_out_a_label() {
        let icon = std::env::temp_dir().join(format!("omadeck-test-{}-art-plain.png", std::process::id()));
        RgbaImage::from_pixel(10, 20, image::Rgba([200, 30, 30, 255])).save(&icon).unwrap();
        let mut r = Renderer::bare();
        for (extra, text) in [("", "42%"), ("show_label = false\n", ""), ("", "a much longer value")] {
            let src = format!(
                "[[key]]\nindex = 3\nlabel = \"CPU\"\nicon = \"{}\"\n{extra}[key.source]\ntype = \"cpu\"\ndisplay = \"number\"\n",
                icon.display()
            );
            let k = Config::parse(&src).unwrap().keys.get(3).unwrap().clone();
            let s = source_of(&k);
            let f = LiveFace { text: (!text.is_empty()).then(|| text.to_string()), ..Default::default() };
            let ours = KeyArt::new().render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
            let upstream = r.render(Some(&f.apply(&k, None)), &themed(), 72, false);
            assert!(ours == upstream, "{extra:?} {text:?}");
        }
        let _ = std::fs::remove_file(&icon);
    }
}
