//! Live faces for the configurator: what the daemon sends so the app's previews show what the
//! deck shows, drawn by the same [`KeyArt`](crate::art::KeyArt).
//!
//! Fork feature; see `docs/design/live-editor.md`. A window asks with
//! [`Command::WatchFaces`](crate::ipc::Command::WatchFaces) and gets
//! [`Event::KeyFace`](crate::ipc::Event::KeyFace)s for the page it watches, if the deck shows it.

use serde::{Deserialize, Serialize};

use super::{LiveFace, LiveSource};
use crate::art::{History, LiveView};
use crate::config::KeyConfig;

/// One live key's face on the page the deck shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyFace {
    /// The page (`None` is home).
    pub page: Option<String>,
    pub index: u8,
    pub face: LiveFace,
    /// The key's recent `progress` values, when it has any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<Columns>,
    /// The `[key.source]` table the face came from, so the app can tell whether it still fits
    /// the key as the app has it.
    #[serde(default)]
    pub source: toml::Table,
}

/// A history graph as sent: `values` oldest first, right-aligned in `cap` columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Columns {
    pub cap: usize,
    pub values: Vec<Option<f32>>,
}

impl Columns {
    pub fn of(h: &History) -> Self {
        Self { cap: h.cap(), values: h.columns().collect() }
    }

    pub fn history(&self) -> History {
        History::from_columns(self.cap, self.values.iter().copied())
    }
}

impl KeyFace {
    /// `key`'s live source if this face fits it: the key's source runs the same thing as the
    /// one the face came from. A face from an older (or since changed) source doesn't.
    pub fn fits(&self, key: &KeyConfig) -> Option<LiveSource> {
        let own = LiveSource::of(key)?.ok()?;
        let from = LiveSource::parse(&toml::Value::Table(self.source.clone())).ok()?;
        own.same_feed(&from).then_some(own)
    }
}

/// What a preview draws for a key: its face, the key's own source, and the history.
pub fn view<'a>(face: &'a LiveFace, source: &'a LiveSource, history: Option<&'a History>) -> LiveView<'a> {
    LiveView { face, source, history }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::KeyArt;
    use crate::config::Config;
    use crate::ipc::Event;
    use crate::render::Renderer;
    use std::time::{Duration, Instant};

    fn key(src: &str) -> KeyConfig {
        Config::parse(&format!("[[key]]\nindex = 1\nlabel = \"CPU\"\n[key.source]\n{src}"))
            .unwrap()
            .keys
            .get(1)
            .unwrap()
            .clone()
    }

    fn table(src: &str) -> toml::Table {
        toml::from_str(src).unwrap()
    }

    fn history(values: &[f32]) -> History {
        let mut h = History::new(72, Some(Duration::from_secs(1)));
        let t0 = Instant::now();
        for (n, v) in values.iter().enumerate() {
            h.push(t0 + Duration::from_secs(n as u64), *v);
        }
        h
    }

    fn through_the_socket(f: &KeyFace) -> KeyFace {
        let line = Event::KeyFace(Box::new(f.clone())).to_line();
        match serde_json::from_str::<Event>(&line).unwrap() {
            Event::KeyFace(back) => *back,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_face_and_its_history_cross_the_socket_exactly() {
        let mut values: Vec<f32> = (0..=100).map(|n| n as f32 / 100.0).collect();
        values.extend([0.123_456_79, 1e-7, 0.999_999_9, 0.333_333_34]);
        let mut h = History::new(200, None);
        let t0 = Instant::now();
        for (n, v) in values.iter().enumerate() {
            h.push(t0 + Duration::from_millis(n as u64), *v);
        }
        let sent = KeyFace {
            page: Some("Stats".into()),
            index: 4,
            face: LiveFace {
                text: Some("47°C".into()),
                progress: Some(0.47),
                state: Some("on".into()),
                ..Default::default()
            },
            history: Some(Columns::of(&h)),
            source: table("type = \"gpu\"\nshow = \"temp\"\nwarn = 0.8\ninterval_ms = 1000\n"),
        };
        let got = through_the_socket(&sent);
        assert_eq!(got, sent);
        let back = got.history.unwrap().history();
        assert_eq!(back.columns().collect::<Vec<_>>(), h.columns().collect::<Vec<_>>());
        assert_eq!(back.cap(), h.cap());
    }

    #[test]
    fn a_gap_in_the_history_stays_a_gap() {
        let mut h = history(&[0.5]);
        h.push(Instant::now() + Duration::from_secs(3), 0.7);
        let cols = Columns::of(&h);
        assert_eq!(cols.values, [Some(0.5), None, None, Some(0.7)]);
        assert_eq!(Columns::of(&cols.history()), cols);
    }

    #[test]
    fn a_preview_is_drawn_exactly_as_the_daemon_draws_the_key() {
        for display in ["spark", "gauge", "bar", "number"] {
            let k = key(&format!("type = \"cpu\"\ndisplay = \"{display}\"\nwarn = 0.5\ncrit = 0.8\n"));
            let source = LiveSource::of(&k).unwrap().unwrap();
            let h = history(&[0.1, 0.3, 0.6, 0.9, 0.42]);
            let face = LiveFace { text: Some("42%".into()), progress: Some(0.42), ..Default::default() };
            let style = crate::config::Style::default();
            let deck = KeyArt::new().render(
                &mut Renderer::bare(),
                Some(&k),
                Some(view(&face, &source, Some(&h))),
                &style,
                144,
                false,
            );

            let sent = through_the_socket(&KeyFace {
                page: None,
                index: 1,
                face: face.clone(),
                history: Some(Columns::of(&h)),
                source: table(&format!("type = \"cpu\"\ndisplay = \"{display}\"\n")),
            });
            let own = sent.fits(&k).expect("the same feed");
            let h2 = sent.history.as_ref().map(Columns::history);
            let preview = KeyArt::new().render(
                &mut Renderer::bare(),
                Some(&k),
                Some(view(&sent.face, &own, h2.as_ref())),
                &style,
                144,
                false,
            );
            assert!(deck == preview, "{display}: the preview differs from the deck");
        }
    }

    #[test]
    fn a_face_only_fits_a_key_whose_source_runs_the_same_thing() {
        let f = KeyFace {
            page: None,
            index: 1,
            face: LiveFace::default(),
            history: None,
            source: table("type = \"cpu\"\ncaption = \"old\"\n"),
        };
        assert!(
            f.fits(&key("type = \"cpu\"\ndisplay = \"gauge\"\ncaption = \"new\"")).is_some(),
            "a new look still fits"
        );
        assert!(f.fits(&key("type = \"cpu\"\ninterval_ms = 500")).is_none(), "another interval is another feed");
        assert!(f.fits(&key("type = \"ram\"")).is_none());
        assert!(f.fits(&KeyConfig::new(1)).is_none(), "a key that isn't live");
        assert!(f.fits(&key("type = \"cpu\"\nwarn = 7")).is_none(), "a key whose settings don't parse");
    }

    #[test]
    fn an_older_app_skips_a_face_it_does_not_know() {
        // What an app without this feature does with the line: it isn't an event it knows.
        let line = Event::KeyFace(Box::new(KeyFace {
            page: None,
            index: 0,
            face: LiveFace::default(),
            history: None,
            source: toml::Table::new(),
        }))
        .to_line();
        assert!(line.starts_with("{\"event\":\"key_face\""), "{line}");
    }
}
