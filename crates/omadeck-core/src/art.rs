//! Key art: what the fork draws beyond upstream's static key face. A live face in one of its
//! display styles (`number`, `bar`, `spark`, `gauge`).
//!
//! Fork feature; see `docs/design/key-art.md`. Upstream's `Renderer` still does the fonts,
//! glyphs, icons and theme; a key with nothing live on it is drawn by `Renderer::render`
//! unchanged.

pub mod draw;
pub mod history;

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
pub struct KeyArt {}

impl KeyArt {
    pub fn new() -> Self {
        Self::default()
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
        let s = size as f32;
        let bg = r.background(Some(&key), style);
        let fg = r.label_color(Some(&key), style, bg);
        let fill = v.face.progress_color.as_deref().and_then(Rgb::parse).unwrap_or(if style.follow_theme {
            r.theme.accent
        } else {
            fg
        });
        let track = bg.mix(fg, 0.18);
        let caption = v.face.caption(v.source);
        // Spark and gauge show the live value only; a face without text has none.
        let value = v.face.text.as_deref().map(str::trim).unwrap_or("");
        let img = match v.source.look.display {
            Display::Spark => {
                // Caption on top, the graph over the lower 70 %, the value over the graph.
                let mut img = solid(size, bg);
                let top = s * SPARK_TOP;
                match v.history {
                    Some(h) => draw::spark(&mut img, h.columns(), h.cap(), top, bg, |_| fill),
                    None => {
                        draw::spark(&mut img, v.face.progress.map(Some).into_iter(), size as usize, top, bg, |_| fill)
                    }
                }
                if let Some(c) = caption {
                    r.draw_line(&mut img, c, s * 0.13, s * 0.14, fg.mix(bg, 0.35), false);
                }
                r.draw_line(&mut img, value, s * 0.28, s * 0.52, fg, true);
                img
            }
            Display::Gauge => {
                let mut img = solid(size, bg);
                draw::gauge(&mut img, v.face.progress, track, fill);
                let (_, cy, _, _) = draw::gauge_geometry(size);
                r.draw_line(&mut img, value, s * 0.22, cy, fg, false);
                if let Some(c) = caption {
                    r.draw_line(&mut img, c, s * 0.13, s * 0.88, fg.mix(bg, 0.35), false);
                }
                img
            }
            display @ (Display::Number | Display::Bar) => {
                let mut img = match caption {
                    Some(c) => captioned(r, &key, c, style, size),
                    None => r.render(Some(&key), style, size, false),
                };
                if display == Display::Bar
                    && let Some(p) = v.face.progress
                {
                    draw::bar(&mut img, p, track, fill);
                }
                img
            }
        };
        if pressed { r.pressed(img, bg, size) } else { img }
    }
}

/// Picture, value and a small caption under it. Without a picture the value is drawn large.
fn captioned(r: &mut Renderer, key: &KeyConfig, caption: &str, style: &Style, size: u32) -> RgbaImage {
    let s = size as f32;
    let bg = r.background(Some(key), style);
    let fg = r.label_color(Some(key), style, bg);
    let mut img = solid(size, bg);
    let value = if key.show_label { key.label.trim() } else { "" };
    let box_px = (s * 0.46) as u32;
    let picture = match (key.icon.as_deref(), key.glyph.as_deref().filter(|g| !g.trim().is_empty())) {
        (Some(p), _) => r.icon(&paths::resolve(p), box_px),
        (None, Some(g)) => {
            let color = key.label_color.as_deref().and_then(Rgb::parse).unwrap_or(if style.follow_theme {
                r.theme.accent
            } else {
                fg
            });
            r.glyph(g, (box_px as f32 * 0.86) as u32, color)
        }
        _ => None,
    };
    let caption_cy = match &picture {
        Some(pic) => {
            let x = (size - pic.width()) / 2;
            let y = (s * 0.05 + (box_px as f32 - pic.height() as f32) / 2.0).max(0.0) as u32;
            imageops::overlay(&mut img, pic, x as i64, y as i64);
            if !value.is_empty() {
                r.draw_line(&mut img, value, s * 0.19, s * 0.65, fg, true);
            }
            s * 0.85
        }
        None => {
            if !value.is_empty() {
                r.draw_line(&mut img, value, s * 0.30, s * 0.42, fg, false);
            }
            s * 0.78
        }
    };
    r.draw_line(&mut img, caption, s * 0.13, caption_cy, fg.mix(bg, 0.35), false);
    img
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
}
