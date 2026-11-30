//! Key art: what the fork draws beyond upstream's static key face. A live face in one of its
//! display styles (`number`, `bar`, `spark`, `gauge`) with threshold colours, and animated GIF
//! icons.
//!
//! Fork feature; see `docs/design/key-art.md`. Upstream's `Renderer` still does the fonts,
//! glyphs, icons and theme; a key with nothing live or animated on it is drawn by
//! `Renderer::render` unchanged.

pub mod alert;
pub mod draw;
pub mod gif;
pub mod history;

pub use alert::Alerts;
pub use history::History;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use image::imageops;

use crate::config::{KeyConfig, Style};
use crate::live::state::Role;
use crate::live::{Display, LiveFace, LiveSource};
use crate::paths::{self, FileStamp};
use crate::render::{Renderer, RgbaImage, solid};
use crate::theme::{Rgb, Theme};

use gif::Frames;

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

/// When a drawn key's picture changes by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Not until something else changes.
    Still,
    /// Its GIF moves on to the next frame after this long.
    Frame(Duration),
    /// Its GIF is being decoded; [`KeyArt::poll`] says when that's done.
    Decoding,
}

/// Where a spark graph's 100 % line is, as a fraction of the key's height.
const SPARK_TOP: f32 = 0.30;

/// A GIF's decoded frames, by file and size.
#[derive(Debug, Clone)]
enum Gif {
    Decoding,
    Animated(Arc<Frames>),
    /// One frame, or it couldn't be decoded (logged once): upstream draws its first frame.
    Still,
}

type Decoded = ((PathBuf, u32), Result<Frames, String>);

/// Draws keys with their live faces and animated pictures.
#[derive(Debug)]
pub struct KeyArt {
    /// The theme's warning and error colours.
    alerts: Alerts,
    /// GIFs, with the stamp their file had when they were read.
    gifs: HashMap<(PathBuf, u32), (Option<FileStamp>, Gif)>,
    /// Decode GIFs on this thread (snapshots, tests) instead of a background one.
    decode_here: bool,
    decoded_tx: mpsc::Sender<Decoded>,
    decoded_rx: mpsc::Receiver<Decoded>,
    /// The parts of keys that don't move, by everything that goes into them.
    bases: HashMap<BaseId, (RgbaImage, bool)>,
    /// Gauge geometry, by key size.
    rings: HashMap<u32, Arc<draw::GaugeRing>>,
    caching: bool,
}

impl Default for KeyArt {
    fn default() -> Self {
        let (decoded_tx, decoded_rx) = mpsc::channel();
        Self {
            alerts: Alerts::default(),
            gifs: HashMap::new(),
            decode_here: false,
            decoded_tx,
            decoded_rx,
            bases: HashMap::new(),
            rings: HashMap::new(),
            caching: true,
        }
    }
}

/// Base layers kept at most; past this the cache starts again (a config with very many looks).
const MAX_BASES: usize = 256;

/// Everything a key's base layer is drawn from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BaseId {
    layout: Layout,
    size: u32,
    colors: [[u8; 3]; 4],
    /// The icon path or glyph; `None` when a GIF frame goes on top instead.
    picture: Option<String>,
    /// The GIF frame's size, when there is one.
    frame: Option<(u32, u32)>,
    label: bool,
    blank: bool,
    caption: Option<String>,
}

/// How a key is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Layout {
    /// Upstream's key face (a live value as its label: `number`/`bar` without a caption).
    Plain,
    /// Picture, value, caption (`number`/`bar` with a caption).
    Captioned,
    Spark,
    Gauge,
}

/// The colours a key is drawn with.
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
    /// Uses the fallback threshold colours until [`KeyArt::load_theme`]; decodes GIFs in the
    /// background.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes GIFs as they're first drawn, on the caller's thread.
    pub fn decoding_here() -> Self {
        Self { decode_here: true, ..Self::default() }
    }

    /// Read the threshold colours from the current Omarchy theme.
    pub fn load_theme(&mut self) {
        self.alerts = Alerts::load_omarchy();
    }

    pub fn set_alerts(&mut self, alerts: Alerts) {
        self.alerts = alerts;
    }

    /// Keep the still parts of keys between repaints (on unless turned off, to measure).
    pub fn set_caching(&mut self, on: bool) {
        self.caching = on;
        self.bases.clear();
        self.rings.clear();
    }

    /// Forget GIFs whose files changed or went away, and every cached base layer (the theme,
    /// font or an icon may have changed). Call after the config changes.
    pub fn refresh(&mut self) {
        self.bases.clear();
        self.gifs.retain(|(path, _), (stamp, _)| stamp.is_some() && FileStamp::of(path) == *stamp);
    }

    /// Take in GIFs decoded in the background. True if any finished, so keys waiting on one
    /// ([`Next::Decoding`]) should be drawn again.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        for (k, res) in self.decoded_rx.try_iter() {
            // Gone if its file changed meanwhile; it's decoded again when it's next drawn.
            if let Some((_, slot @ Gif::Decoding)) = self.gifs.get_mut(&k) {
                *slot = settle(&k.0, res);
                any = true;
            }
        }
        any
    }

    /// `key` at `size`×`size`, with `live`'s face on it when there is one, a GIF at its first
    /// frame.
    pub fn render(
        &mut self,
        r: &mut Renderer,
        key: Option<&KeyConfig>,
        live: Option<LiveView<'_>>,
        style: &Style,
        size: u32,
        pressed: bool,
    ) -> RgbaImage {
        self.render_at(r, key, live, style, size, pressed, Duration::ZERO).0
    }

    /// [`KeyArt::render`], with an animated GIF at `clock` after it started, and when the
    /// picture next changes by itself.
    #[allow(clippy::too_many_arguments)]
    pub fn render_at(
        &mut self,
        r: &mut Renderer,
        key: Option<&KeyConfig>,
        live: Option<LiveView<'_>>,
        style: &Style,
        size: u32,
        pressed: bool,
        clock: Duration,
    ) -> (RgbaImage, Next) {
        let Some(key) = key else { return (r.render(None, style, size, pressed), Next::Still) };
        if live.is_none() && key.is_blank() {
            return (r.render(Some(key), style, size, pressed), Next::Still);
        }
        let drawn: Cow<KeyConfig> = match live {
            Some(v) => {
                // A state key: the face for its state first, then the rest of the live face.
                let stated = v.source.states.get(v.face.state.as_deref()).map(|s| s.applied(key, self.roles(r, style)));
                Cow::Owned(v.face.apply(stated.as_ref().unwrap_or(key), v.source.default_glyph()))
            }
            None => Cow::Borrowed(key),
        };
        let caption = live.and_then(|v| v.face.caption(v.source));
        let layout = match (live.map(|v| v.source.look.display), caption) {
            (Some(Display::Spark), _) => Layout::Spark,
            (Some(Display::Gauge), _) => Layout::Gauge,
            (_, Some(_)) => Layout::Captioned,
            (_, None) => Layout::Plain,
        };

        // An animated GIF shows the frame for `clock`.
        let gif = match (picture_box(layout, &drawn, size), picture_of(&drawn)) {
            (Some(box_px), Some(Picture::Icon(p))) if gif::is_gif(p) => self.gif(paths::resolve(p), box_px),
            _ => Gif::Still,
        };
        let (frame, next) = match &gif {
            Gif::Animated(f) => {
                let (img, left) = f.at(clock);
                (Some(img), left.map_or(Next::Still, Next::Frame))
            }
            Gif::Decoding => (None, Next::Decoding),
            Gif::Still => (None, Next::Still),
        };
        let Some(v) = live else {
            if frame.is_none() {
                return (r.render(Some(key), style, size, pressed), next);
            }
            let paint = self.paint(r, &drawn, None, style);
            let (mut img, has_picture) = self.base(r, &drawn, layout, None, &paint, size, frame);
            plain_label(r, &mut img, &drawn, has_picture, paint.value);
            return (if pressed { r.pressed(img, paint.bg, size) } else { img }, next);
        };

        let look = &v.source.look;
        let paint = self.paint(r, &drawn, Some(v), style);
        let (mut img, has_picture) = self.base(r, &drawn, layout, caption, &paint, size, frame);
        let ring = (layout == Layout::Gauge).then(|| self.ring(size));
        let level_color = |p: f32| self.level_color(p, v.source, paint.normal, style);
        let s = size as f32;
        match layout {
            Layout::Plain => plain_label(r, &mut img, &drawn, has_picture, paint.value),
            Layout::Captioned => {
                let value = if drawn.show_label { drawn.label.trim() } else { "" };
                if !value.is_empty() {
                    match has_picture {
                        true => r.draw_line(&mut img, value, s * 0.19, s * 0.65, paint.value, true),
                        false => r.draw_line(&mut img, value, s * 0.30, s * 0.42, paint.value, false),
                    }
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
                if let (Some(p), Some(ring)) = (v.face.progress, &ring) {
                    ring.fill(&mut img, p, paint.bg, paint.track, level_color(p));
                }
                let (_, cy, _, _) = draw::gauge_geometry(size);
                r.draw_line(&mut img, spark_value(v), s * 0.22, cy, paint.value, false);
            }
        }
        if matches!(layout, Layout::Plain | Layout::Captioned)
            && look.display == Display::Bar
            && let Some(p) = v.face.progress
        {
            draw::bar(&mut img, p, paint.track, level_color(p));
        }
        (if pressed { r.pressed(img, paint.bg, size) } else { img }, next)
    }

    /// The still parts of a key, with `frame` (a GIF's current one) on top, and whether it has
    /// a picture. Drawn once per look and kept.
    #[allow(clippy::too_many_arguments)]
    fn base(
        &mut self,
        r: &mut Renderer,
        key: &KeyConfig,
        layout: Layout,
        caption: Option<&str>,
        paint: &Paint,
        size: u32,
        frame: Option<&RgbaImage>,
    ) -> (RgbaImage, bool) {
        let frame_dims = frame.map(|f| f.dimensions());
        let id = BaseId {
            layout,
            size,
            colors: [paint.bg, paint.fg, paint.track, paint.picture].map(|c| [c.0, c.1, c.2]),
            picture: match (frame, picture_of(key)) {
                (Some(_), _) | (_, None) => None,
                (None, Some(Picture::Icon(p) | Picture::Glyph(p))) => Some(p.to_string()),
            },
            frame: frame_dims,
            label: key.show_label && !key.label.trim().is_empty(),
            blank: key.is_blank(),
            caption: caption.map(str::to_string),
        };
        let (mut img, has_picture) = match self.bases.get(&id).filter(|_| self.caching) {
            Some(hit) => hit.clone(),
            None => {
                if layout == Layout::Gauge {
                    // The track comes from the ring this size keeps.
                    self.ring(size);
                }
                let ring = self.rings.get(&size).cloned();
                let drawn = base(r, key, layout, caption, paint, size, frame_dims, ring.as_deref());
                if self.caching {
                    if self.bases.len() >= MAX_BASES {
                        self.bases.clear();
                    }
                    self.bases.insert(id, drawn.clone());
                }
                drawn
            }
        };
        if let Some(f) = frame {
            let (x, y) = picture_pos(layout, key, size, f.dimensions());
            imageops::overlay(&mut img, f, x, y);
        }
        (img, has_picture)
    }

    fn ring(&mut self, size: u32) -> Arc<draw::GaugeRing> {
        if !self.caching {
            return Arc::new(draw::GaugeRing::new(size));
        }
        self.rings.entry(size).or_insert_with(|| Arc::new(draw::GaugeRing::new(size))).clone()
    }

    /// The GIF at `path` fitted to `box_px`, decoding it (once) if it hasn't been.
    fn gif(&mut self, path: PathBuf, box_px: u32) -> Gif {
        let k = (path, box_px);
        if let Some((_, g)) = self.gifs.get(&k) {
            return g.clone();
        }
        let stamp = FileStamp::of(&k.0);
        let g = if self.decode_here {
            let res = gif::decode(&k.0, box_px);
            settle(&k.0, res)
        } else {
            let (tx, job) = (self.decoded_tx.clone(), k.clone());
            let spawned = std::thread::Builder::new().name("gif-decode".into()).spawn(move || {
                let res = gif::decode(&job.0, job.1);
                let _ = tx.send((job, res));
            });
            match spawned {
                Ok(_) => Gif::Decoding,
                Err(e) => settle(&k.0, Err(format!("couldn't start decoding: {e}"))),
            }
        };
        self.gifs.insert(k, (stamp, g.clone()));
        g
    }

    fn paint(&self, r: &Renderer, key: &KeyConfig, v: Option<LiveView<'_>>, style: &Style) -> Paint {
        let bg = r.background(Some(key), style);
        let fg = r.label_color(Some(key), style, bg);
        let themed = |own: Option<&str>| {
            own.and_then(Rgb::parse).unwrap_or(if style.follow_theme { r.theme.accent } else { fg })
        };
        let normal = themed(v.and_then(|v| v.face.progress_color.as_deref()));
        let value = match v.and_then(|v| Some((v, v.face.progress?))) {
            Some((v, p)) if v.source.look.tint_value => self.level_color(p, v.source, fg, style),
            _ => fg,
        };
        Paint { bg, fg, track: bg.mix(fg, 0.18), normal, value, picture: themed(key.label_color.as_deref()) }
    }

    /// The colours a state table can name, from the theme (or the default theme's, when the
    /// style doesn't follow it).
    fn roles(&self, r: &Renderer, style: &Style) -> impl Fn(Role) -> Rgb {
        let (theme, alerts) = match style.follow_theme {
            true => (r.theme.clone(), self.alerts.clone()),
            false => (Theme::default(), Alerts::default()),
        };
        move |role| match role {
            Role::Accent => theme.accent,
            Role::Foreground => theme.foreground,
            Role::Background => theme.background,
            Role::Muted => theme.muted,
            Role::Warning => alerts.warn(theme.accent),
            Role::Error => alerts.crit(),
        }
    }

    /// `normal`, or the warning or error colour if `p` is past a threshold. A theme's colours
    /// only when the style follows the theme.
    fn level_color(&self, p: f32, source: &LiveSource, normal: Rgb, style: &Style) -> Rgb {
        let level = alert::level(p, source.look.warn, source.look.crit);
        if style.follow_theme { self.alerts.color(level, normal) } else { Alerts::default().color(level, normal) }
    }
}

/// A key's own `max_fps` (at the top of the key, not in `[key.source]`): the cap on its
/// animation frames, if it sets one.
pub fn key_max_fps(key: &KeyConfig) -> Result<Option<f32>, String> {
    let Some(v) = key.extra.get("max_fps") else { return Ok(None) };
    v.as_float()
        .map(|f| f as f32)
        .or_else(|| v.as_integer().map(|i| i as f32))
        .filter(|n| n.is_finite())
        .map(Some)
        .ok_or_else(|| "`max_fps` should be a number of frames per second, like 10".into())
}

/// What a decode came to; a failure is logged here, once per file (it stays cached).
fn settle(path: &std::path::Path, res: Result<Frames, String>) -> Gif {
    match res {
        Ok(f) if f.animated() => Gif::Animated(Arc::new(f)),
        Ok(_) => Gif::Still,
        Err(e) => {
            log::warn!("{}: {e}; showing its first frame", path.display());
            Gif::Still
        }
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

/// The square a layout fits the key's picture in; `None` for layouts without one.
fn picture_box(layout: Layout, key: &KeyConfig, size: u32) -> Option<u32> {
    let s = size as f32;
    match layout {
        Layout::Plain if key.show_label && !key.label.trim().is_empty() => Some((s * 0.62) as u32),
        Layout::Plain => Some((s * 0.80) as u32),
        Layout::Captioned => Some((s * 0.46) as u32),
        Layout::Spark | Layout::Gauge => None,
    }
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

/// The label as upstream draws it: one line under the picture, or a wrapped block without one.
fn plain_label(r: &mut Renderer, img: &mut RgbaImage, key: &KeyConfig, has_picture: bool, color: Rgb) {
    let label = if key.show_label { key.label.trim() } else { "" };
    let s = img.width() as f32;
    match has_picture {
        _ if label.is_empty() => {}
        true => r.draw_line(img, label, s * 0.17, s * 0.86, color, true),
        false => r.draw_block(img, label, color),
    }
}

/// Where a picture of `dims` goes in `layout`: upstream's placement.
fn picture_pos(layout: Layout, key: &KeyConfig, size: u32, (w, h): (u32, u32)) -> (i64, i64) {
    let s = size as f32;
    let x = size.saturating_sub(w) / 2;
    let y = match layout {
        Layout::Plain if key.show_label && !key.label.trim().is_empty() => {
            ((s * 0.70 - h as f32) / 2.0 + s * 0.04).max(0.0) as u32
        }
        Layout::Plain => size.saturating_sub(h) / 2,
        _ => {
            let box_px = picture_box(layout, key, size).unwrap_or(0);
            (s * 0.05 + (box_px as f32 - h as f32) / 2.0).max(0.0) as u32
        }
    };
    (x as i64, y as i64)
}

/// The parts of a key that don't move: background, picture, caption, a gauge's track. With
/// `frame` (the size of a GIF frame that goes on top later) the picture is left out but laid
/// out for. Also whether there's a picture, which decides where the value goes.
#[allow(clippy::too_many_arguments)]
fn base(
    r: &mut Renderer,
    key: &KeyConfig,
    layout: Layout,
    caption: Option<&str>,
    paint: &Paint,
    size: u32,
    frame: Option<(u32, u32)>,
    ring: Option<&draw::GaugeRing>,
) -> (RgbaImage, bool) {
    let s = size as f32;
    // A live key with nothing on it (an empty face) is dimmed like upstream's blank key.
    let fill = if layout == Layout::Plain && key.is_blank() { paint.bg.mix(Rgb(0, 0, 0), 0.55) } else { paint.bg };
    let mut img = solid(size, fill);
    let dim = paint.fg.mix(paint.bg, 0.35);
    let has_picture = match (frame, picture_box(layout, key, size)) {
        (Some(_), Some(_)) => true,
        (None, Some(box_px)) => match r.picture(key, paint.picture, box_px) {
            Some(pic) => {
                let (x, y) = picture_pos(layout, key, size, pic.dimensions());
                imageops::overlay(&mut img, &pic, x, y);
                true
            }
            None => false,
        },
        (_, None) => false,
    };
    match layout {
        Layout::Plain => {}
        Layout::Captioned => {
            let cy = if has_picture { s * 0.85 } else { s * 0.78 };
            r.draw_line(&mut img, caption.unwrap_or(""), s * 0.13, cy, dim, false);
        }
        Layout::Spark => {
            if let Some(c) = caption {
                r.draw_line(&mut img, c, s * 0.13, s * 0.14, dim, false);
            }
        }
        Layout::Gauge => {
            match ring {
                Some(ring) if ring.size() == size => ring.draw(&mut img, None, paint.track, paint.track),
                _ => draw::gauge(&mut img, None, paint.track, paint.track),
            }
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
            art.paint(&r, &f.apply(&k, None), Some(LiveView::new(&f, &s)), &themed()).value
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

    fn gif_key(path: &std::path::Path, label: &str) -> KeyConfig {
        let src = format!("[[key]]\nindex = 0\nlabel = \"{label}\"\nicon = \"{}\"\n", path.display());
        Config::parse(&src).unwrap().keys.get(0).unwrap().clone()
    }

    /// The colour in the middle of the picture area of a labelled plain key.
    fn picture_px(img: &RgbaImage) -> Rgb {
        px(img, 36, 28)
    }

    use image::codecs::gif::Repeat;

    const R: [u8; 3] = [255, 0, 0];
    const G: [u8; 3] = [0, 255, 0];

    #[test]
    fn a_gif_icon_plays_its_frames_by_the_clock() {
        let path = gif::tests::gif("art-play", 32, &[(R, 100), (G, 200)], Repeat::Infinite);
        let k = gif_key(&path, "Cat");
        let mut art = KeyArt::decoding_here();
        let mut r = Renderer::bare();
        let style = Style::default();
        let at = |art: &mut KeyArt, r: &mut Renderer, ms| {
            let (img, next) = art.render_at(r, Some(&k), None, &style, 72, false, Duration::from_millis(ms));
            (picture_px(&img), next)
        };
        assert_eq!(at(&mut art, &mut r, 0), (Rgb(255, 0, 0), Next::Frame(Duration::from_millis(100))));
        assert_eq!(at(&mut art, &mut r, 150), (Rgb(0, 255, 0), Next::Frame(Duration::from_millis(150))));
        assert_eq!(at(&mut art, &mut r, 300).0, Rgb(255, 0, 0), "and round again");
        let first = art.render_at(&mut r, Some(&k), None, &style, 72, false, Duration::ZERO).0;
        assert!(first == r.render(Some(&k), &style, 72, false), "the first frame is exactly upstream's still key");
        let pressed = art.render_at(&mut r, Some(&k), None, &style, 72, true, Duration::from_millis(150)).0;
        assert_eq!(px(&pressed, 0, 0), r.theme.accent, "a held GIF key keeps the ring");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_gif_is_decoded_in_the_background_and_shown_still_meanwhile() {
        let path = gif::tests::gif("art-bg", 32, &[(R, 100), (G, 100)], Repeat::Infinite);
        let k = gif_key(&path, "Cat");
        let mut art = KeyArt::new();
        let mut r = Renderer::bare();
        let style = Style::default();
        let (img, next) = art.render_at(&mut r, Some(&k), None, &style, 72, false, Duration::from_millis(150));
        assert_eq!(next, Next::Decoding);
        assert!(img == r.render(Some(&k), &style, 72, false), "upstream's first frame while it decodes");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !art.poll() {
            assert!(std::time::Instant::now() < deadline, "the decode never finished");
            std::thread::yield_now();
        }
        let (img, next) = art.render_at(&mut r, Some(&k), None, &style, 72, false, Duration::from_millis(150));
        assert_eq!((picture_px(&img), next), (Rgb(0, 255, 0), Next::Frame(Duration::from_millis(50))));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_still_or_broken_gif_is_drawn_by_upstream_and_never_changes() {
        let one = gif::tests::gif("art-one", 16, &[(R, 100)], Repeat::Infinite);
        let broken = std::env::temp_dir().join(format!("omadeck-test-{}-art-broken.gif", std::process::id()));
        std::fs::write(&broken, b"GIF89a not really").unwrap();
        let mut art = KeyArt::decoding_here();
        let mut r = Renderer::bare();
        for path in [&one, &broken] {
            let k = gif_key(path, "x");
            let (img, next) =
                art.render_at(&mut r, Some(&k), None, &Style::default(), 72, false, Duration::from_secs(1));
            assert_eq!(next, Next::Still, "{}", path.display());
            assert!(img == r.render(Some(&k), &Style::default(), 72, false));
        }
        assert_eq!(art.gifs.len(), 2, "each was read once and remembered");
        let _ = (std::fs::remove_file(&one), std::fs::remove_file(&broken));
    }

    #[test]
    fn a_changed_gif_file_is_decoded_again() {
        let path = gif::tests::gif("art-change", 16, &[(R, 100), (G, 100)], Repeat::Infinite);
        let k = gif_key(&path, "x");
        let mut art = KeyArt::decoding_here();
        let mut r = Renderer::bare();
        let style = Style::default();
        art.render_at(&mut r, Some(&k), None, &style, 72, false, Duration::ZERO);
        art.refresh();
        assert_eq!(art.gifs.len(), 1, "an unchanged file stays decoded");
        // Same name, new content, different size: the stamp changes.
        let again = gif::tests::gif("art-change", 20, &[(G, 100), (R, 100)], Repeat::Infinite);
        assert_eq!(again, path);
        art.refresh();
        assert!(art.gifs.is_empty(), "a changed file is dropped");
        let (img, _) = art.render_at(&mut r, Some(&k), None, &style, 72, false, Duration::ZERO);
        assert_eq!(picture_px(&img), Rgb(0, 255, 0), "and the new frames are drawn");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_live_keys_gif_icon_animates_too_but_not_under_a_graph() {
        let path = gif::tests::gif("art-live", 32, &[(R, 100), (G, 100)], Repeat::Infinite);
        let mut art = KeyArt::decoding_here();
        let mut r = Renderer::bare();
        for (display, animates) in [("bar", true), ("number", true), ("spark", false), ("gauge", false)] {
            let src = format!(
                "[[key]]\nindex = 0\nlabel = \"x\"\nicon = \"{}\"\n[key.source]\ntype = \"cpu\"\ncaption = \"CPU\"\ndisplay = \"{display}\"\n",
                path.display()
            );
            let k = Config::parse(&src).unwrap().keys.get(0).unwrap().clone();
            let s = source_of(&k);
            let f = face("5%", Some(0.05));
            let (img, next) = art.render_at(
                &mut r,
                Some(&k),
                Some(LiveView::new(&f, &s)),
                &Style::default(),
                72,
                false,
                Duration::from_millis(150),
            );
            assert_eq!(matches!(next, Next::Frame(_)), animates, "{display}");
            if animates {
                assert_eq!(px(&img, 36, 20), Rgb(0, 255, 0), "{display}: the second frame, above the value");
            }
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_cached_key_looks_exactly_like_one_drawn_from_scratch() {
        let icon = std::env::temp_dir().join(format!("omadeck-test-{}-art-cache.png", std::process::id()));
        RgbaImage::from_pixel(12, 9, image::Rgba([10, 200, 30, 255])).save(&icon).unwrap();
        let anim = gif::tests::gif("art-cache", 24, &[(R, 100), (G, 100)], Repeat::Infinite);
        let t0 = Instant::now();
        let mut h = History::new(72, Some(Duration::from_secs(1)));
        for n in 0..50 {
            h.push(t0 + Duration::from_secs(n), (n as f32 / 7.0).sin().abs());
        }
        let mut cached = themed_art();
        let mut fresh = themed_art();
        fresh.set_caching(false);
        let mut r = Renderer::bare();
        for (pic, source) in [
            (&icon, "type = \"cpu\"\ndisplay = \"number\""),
            (&icon, "type = \"cpu\"\ncaption = \"CPU\"\nwarn = 0.5"),
            (&anim, "type = \"cpu\"\ncaption = \"CPU\""),
            (&anim, "type = \"cpu\""),
            (&icon, "type = \"cpu\"\ncaption = \"CPU\"\ndisplay = \"spark\"\ncrit = 0.8"),
            (&icon, "type = \"cpu\"\ncaption = \"CPU\"\ndisplay = \"gauge\"\nwarn = 0.3\ncrit = 0.6"),
        ] {
            let src =
                format!("[[key]]\nindex = 0\nlabel = \"x\"\nicon = \"{}\"\n[key.source]\n{source}\n", pic.display());
            let k = Config::parse(&src).unwrap().keys.get(0).unwrap().clone();
            let s = source_of(&k);
            for (n, p) in [0.0, 0.25, 0.5, 0.75, 0.999, 1.0].into_iter().enumerate() {
                let f = face(&format!("{p}"), Some(p));
                let view = LiveView { face: &f, source: &s, history: Some(&h) };
                let clock = Duration::from_millis(70 * n as u64);
                for pressed in [false, true] {
                    let a = cached.render_at(&mut r, Some(&k), Some(view), &themed(), 72, pressed, clock);
                    let b = fresh.render_at(&mut r, Some(&k), Some(view), &themed(), 72, pressed, clock);
                    assert!(a == b, "{source} at {p}");
                }
            }
        }
        let _ = (std::fs::remove_file(&icon), std::fs::remove_file(&anim));
    }

    #[test]
    fn the_still_parts_are_drawn_once_per_look() {
        let mut art = themed_art();
        let mut r = Renderer::bare();
        let k = key("type = \"gpu\"\ncaption = \"GPU\"\ndisplay = \"gauge\"");
        let s = source_of(&k);
        for n in 0..50 {
            let f = face(&format!("{n}%"), Some(n as f32 / 50.0));
            art.render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        }
        assert_eq!(art.bases.len(), 1, "fifty values, one base");
        let mut f = face("1%", Some(0.01));
        f.caption = Some("Other".into());
        art.render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        assert_eq!(art.bases.len(), 2, "a new caption is a new look");
    }

    #[test]
    fn a_reload_drops_the_cached_still_parts() {
        let icon = std::env::temp_dir().join(format!("omadeck-test-{}-art-reload.png", std::process::id()));
        RgbaImage::from_pixel(8, 8, image::Rgba([200, 0, 0, 255])).save(&icon).unwrap();
        let src = format!(
            "[[key]]\nindex = 0\nicon = \"{}\"\n[key.source]\ntype = \"cpu\"\ncaption = \"C\"\n",
            icon.display()
        );
        let k = Config::parse(&src).unwrap().keys.get(0).unwrap().clone();
        let s = source_of(&k);
        let f = face("1%", None);
        let mut art = KeyArt::new();
        let mut r = Renderer::bare();
        art.render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 200, 255])).save(&icon).unwrap();
        r.clear_cache();
        art.refresh();
        assert!(art.bases.is_empty());
        let img = art.render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        assert_eq!(px(&img, 36, 20), Rgb(0, 0, 200), "the new icon is drawn");
        let _ = std::fs::remove_file(&icon);
    }

    const STATE_KEY: &str = "[[key]]\nindex = 10\nglyph = \"f075f\"\n[key.source]\ntype = \"command\"\n\
                             command = \"live/mute-watch.sh\"\n[key.states.on]\nglyph = \"f075f\"\n\
                             background = \"error\"\n[key.states.off]\nglyph = \"f057e\"\n";

    fn state_key() -> KeyConfig {
        Config::parse(STATE_KEY).unwrap().keys.get(10).unwrap().clone()
    }

    fn in_state(state: Option<&str>) -> LiveFace {
        LiveFace { state: state.map(str::to_string), ..Default::default() }
    }

    #[test]
    fn a_state_key_is_drawn_as_upstream_draws_the_key_in_that_state() {
        let k = state_key();
        let s = source_of(&k);
        let mut r = Renderer::bare();
        let mut art = themed_art();
        for state in ["on", "off"] {
            let f = in_state(Some(state));
            let ours = art.render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
            let stated = s.states.get(Some(state)).unwrap().applied(&k, art.roles(&r, &themed()));
            assert!(ours == r.render(Some(&stated), &themed(), 72, false), "{state}");
        }
        let f = in_state(Some("on"));
        let on = art.render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        assert_eq!(px(&on, 1, 1), RED, "muted is drawn on the theme's red");
    }

    #[test]
    fn an_unknown_or_missing_state_draws_the_key_as_configured() {
        let k = state_key();
        let s = source_of(&k);
        let mut r = Renderer::bare();
        let configured = r.render(Some(&k), &themed(), 72, false);
        for f in [in_state(Some("unknown")), in_state(None)] {
            let img = themed_art().render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
            assert!(img == configured, "{f:?}");
        }
    }

    #[test]
    fn the_rest_of_a_live_face_is_drawn_over_its_state() {
        let k = state_key();
        let s = source_of(&k);
        let mut r = Renderer::bare();
        let f = LiveFace { state: Some("on".into()), text: Some("42%".into()), ..Default::default() };
        let img = themed_art().render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        let on =
            themed_art().render(&mut r, Some(&k), Some(LiveView::new(&in_state(Some("on")), &s)), &themed(), 72, false);
        assert_eq!(px(&img, 1, 1), RED, "still the on state's background");
        assert!(img != on, "with the text drawn on it");
    }

    #[test]
    fn state_colours_follow_the_theme_or_its_absence() {
        let k = state_key();
        let s = source_of(&k);
        let f = in_state(Some("on"));
        let mut r = Renderer::bare();
        let img = themed_art().render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &themed(), 72, false);
        assert_eq!(px(&img, 1, 1), RED);
        let plain = Style { follow_theme: false, ..Default::default() };
        let img = themed_art().render(&mut r, Some(&k), Some(LiveView::new(&f, &s)), &plain, 72, false);
        assert_eq!(px(&img, 1, 1), alert::FALLBACK_CRIT, "a style that doesn't follow the theme");
    }
}
