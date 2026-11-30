//! Live previews: the deck grid shows live keys as the deck does (`docs/design/live-editor.md`).
//!
//! The app asks the daemon for the faces of the page it shows (`watch_faces`) and draws each
//! with the same `KeyArt` the daemon uses, but with the app's own config, so a change to how a
//! key looks shows at once. A face is only used while it fits the key: its source still runs
//! the same thing as the key's source in the app.

use std::collections::HashMap;
use std::rc::Rc;

use omadeck_core::art::{History, KeyArt};
use omadeck_core::ipc::Command;
use omadeck_core::live::feed::{self, KeyFace};
use omadeck_core::live::{LiveFace, LiveSource};
use omadeck_core::render::RgbaImage;
use omadeck_core::{KeyConfig, Renderer, Style};

use crate::app::App;

/// The faces the daemon sent for the page the app shows.
pub struct Previews {
    art: KeyArt,
    /// The page the faces are for.
    page: Option<String>,
    faces: HashMap<u8, (KeyFace, Option<History>)>,
    /// The theme the threshold colours were read from.
    theme: Option<String>,
}

impl Default for Previews {
    fn default() -> Self {
        // GIFs on a live key are decoded as they're first drawn: the app shows a still frame.
        Self { art: KeyArt::decoding_here(), page: None, faces: HashMap::new(), theme: None }
    }
}

impl Previews {
    /// Keep a face the daemon sent, if it's for `shown` (the page the app shows). True if it is.
    pub fn take(&mut self, f: KeyFace, shown: Option<&str>) -> bool {
        if f.page.as_deref() != shown {
            return false;
        }
        if self.page.as_deref() != shown {
            self.faces.clear();
            self.page = shown.map(str::to_string);
        }
        let history = f.history.as_ref().map(feed::Columns::history);
        self.faces.insert(f.index, (f, history));
        true
    }

    /// Forget every face: the daemon or the deck went away, or the app shows another page.
    pub fn clear(&mut self) {
        self.faces.clear();
    }

    /// The face to draw key `i` of `page` with, and the key's own source: only if the face
    /// fits the key as configured now.
    fn face_for(&self, page: Option<&str>, key: &KeyConfig) -> Option<(&LiveFace, LiveSource, Option<&History>)> {
        if self.page.as_deref() != page {
            return None;
        }
        let (f, h) = self.faces.get(&key.index)?;
        let source = f.fits(key)?;
        Some((&f.face, source, h.as_ref()))
    }

    /// `key` as it looks in `state` (and nothing else from its source): the state groups'
    /// thumbnails. `None` if the key's live settings don't parse.
    pub fn render_state(
        &mut self,
        r: &mut Renderer,
        key: &KeyConfig,
        style: &Style,
        size: u32,
        state: &str,
    ) -> Option<RgbaImage> {
        let source = LiveSource::of(key)?.ok()?;
        let face = LiveFace { state: Some(state.to_string()), ..Default::default() };
        self.follow_theme(r);
        Some(self.art.render(r, Some(key), Some(feed::view(&face, &source, None)), style, size, false))
    }

    fn follow_theme(&mut self, r: &Renderer) {
        if self.theme.as_deref() != Some(r.theme.name.as_str()) {
            self.theme = Some(r.theme.name.clone());
            self.art.load_theme();
            self.art.refresh();
        }
    }

    /// Draw key `i` of `page`: with its live face when it has one that fits, else exactly as
    /// upstream draws it.
    pub fn render(
        &mut self,
        r: &mut Renderer,
        page: Option<&str>,
        key: Option<&KeyConfig>,
        style: &Style,
        size: u32,
    ) -> RgbaImage {
        let found = key.and_then(|k| self.face_for(page, k)).map(|(f, s, h)| (f.clone(), s, h.cloned()));
        let Some((face, source, history)) = found else {
            return r.render(key, style, size, false);
        };
        self.follow_theme(r);
        let view = feed::view(&face, &source, history.as_ref());
        self.art.render(r, key, Some(view), style, size, false)
    }
}

/// A thumbnail of key `i` in `state`, as a texture.
pub fn state_thumbnail(app: &App, i: u8, state: &str) -> Option<gtk::gdk::Texture> {
    let key = app.key(i)?;
    let style = app.config.borrow().style.clone();
    let img = app.previews.borrow_mut().render_state(&mut app.renderer.borrow_mut(), &key, &style, 96, state)?;
    Some(crate::media::texture(img))
}

/// Ask the daemon for the faces of the page the app shows.
pub fn watch(app: &App) {
    app.send(Command::WatchFaces { page: app.current_page() });
}

/// A face from the daemon: keep it and redraw its key.
pub fn received(app: &Rc<App>, f: KeyFace) {
    let i = f.index;
    let shown = app.current_page();
    if app.previews.borrow_mut().take(f, shown.as_deref()) {
        app.refresh_key(i);
    }
}

/// The daemon or the deck went away: draw every key as configured.
pub fn forget(app: &App) {
    app.previews.borrow_mut().clear();
    app.refresh_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use omadeck_core::Config;

    fn cfg() -> Config {
        Config::parse(
            "[[page]]\nname = \"Stats\"\n[[page.key]]\nindex = 1\nlabel = \"CPU\"\n[page.key.source]\n\
             type = \"cpu\"\ndisplay = \"spark\"\n",
        )
        .unwrap()
    }

    /// `type = "cpu"`-style lines as a table.
    fn table(src: &str) -> omadeck_core::live::form::Table {
        let mut t = omadeck_core::live::form::Table::new();
        for line in src.lines() {
            let (k, v) = line.split_once(" = ").unwrap();
            t.insert(k.into(), omadeck_core::live::form::Value::String(v.trim_matches('"').into()));
        }
        t
    }

    fn face(page: Option<&str>, text: &str, source: &str) -> KeyFace {
        KeyFace {
            page: page.map(str::to_string),
            index: 1,
            face: LiveFace { text: Some(text.into()), progress: Some(0.4), ..Default::default() },
            history: Some(feed::Columns { cap: 72, values: vec![Some(0.2), None, Some(0.4)] }),
            source: table(source),
        }
    }

    #[test]
    fn a_face_is_drawn_with_the_apps_own_look_and_the_daemons_history() {
        let cfg = cfg();
        let mut p = Previews::default();
        assert!(p.take(face(Some("Stats"), "40%", "type = \"cpu\"\ndisplay = \"bar\""), Some("Stats")));
        let key = cfg.key(Some("Stats"), 1).unwrap();
        let (f, source, h) = p.face_for(Some("Stats"), key).unwrap();
        assert_eq!(f.text.as_deref(), Some("40%"));
        assert_eq!(source.look.display, omadeck_core::live::Display::Spark, "the app's look, not the daemon's");
        assert_eq!(h.unwrap().columns().collect::<Vec<_>>(), [Some(0.2), None, Some(0.4)]);
    }

    #[test]
    fn a_face_for_another_page_is_not_kept() {
        let mut p = Previews::default();
        assert!(!p.take(face(None, "40%", "type = \"cpu\""), Some("Stats")));
        assert!(p.faces.is_empty());
    }

    #[test]
    fn a_face_from_another_source_is_not_drawn() {
        let cfg = cfg();
        let mut p = Previews::default();
        p.take(face(Some("Stats"), "40%", "type = \"ram\""), Some("Stats"));
        assert!(p.face_for(Some("Stats"), cfg.key(Some("Stats"), 1).unwrap()).is_none());
        let mut edited = cfg.key(Some("Stats"), 1).unwrap().clone();
        edited.extra.remove("source");
        p.take(face(Some("Stats"), "40%", "type = \"cpu\""), Some("Stats"));
        assert!(p.face_for(Some("Stats"), &edited).is_none(), "a key no longer live draws as configured");
    }

    #[test]
    fn showing_another_page_drops_the_old_pages_faces() {
        let cfg = cfg();
        let key = cfg.key(Some("Stats"), 1).unwrap();
        let mut p = Previews::default();
        p.take(face(Some("Stats"), "40%", "type = \"cpu\""), Some("Stats"));
        assert!(p.face_for(None, key).is_none(), "home has no faces yet");
        p.take(face(None, "1%", "type = \"cpu\""), None);
        assert!(p.face_for(Some("Stats"), key).is_none());
        p.clear();
        assert!(p.face_for(None, key).is_none());
    }
}
