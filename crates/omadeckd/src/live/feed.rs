//! Live faces for configurator windows (`docs/design/live-editor.md`): every face a source
//! sends is also offered to a second scheduler with a fixed gap, so a window gets at most
//! [`GAP`] per key (the latest face wins), and only while it watches the page on the deck.

use std::time::{Duration, Instant};

use omadeck_core::Config;
use omadeck_core::ipc::Event;
use omadeck_core::live::feed::{Columns, KeyFace};

use super::Live;
use crate::hub::Hub;

/// The shortest time between two faces of one key sent to the windows: at most 4 a second.
pub const GAP: Duration = Duration::from_millis(250);

impl Live {
    /// A window just asked for faces: send it every key's current one.
    pub fn resend_faces(&mut self) {
        self.feed.unpaint();
    }

    /// The faces windows should get now, with their history and the source they came from.
    pub fn faces_due(&mut self, cfg: &Config, now: Instant) -> Vec<KeyFace> {
        let page = self.page.clone();
        let mut out = Vec::new();
        for i in self.feed.due(now) {
            let Some(face) = self.feed.face(i).cloned() else { continue };
            self.feed.painted(i, now);
            let history = self
                .memory
                .get(&(page.clone(), i))
                .map(|m| &m.history)
                .filter(|h| h.columns().len() > 0)
                .map(Columns::of);
            let source = cfg
                .key(page.as_deref(), i)
                .and_then(|k| k.extra.get("source"))
                .and_then(|v| v.as_table())
                .cloned()
                .unwrap_or_default();
            out.push(KeyFace { page: page.clone(), index: i, face, history, source });
        }
        out
    }

    /// The page whose sources are running.
    pub fn page(&self) -> Option<&str> {
        self.page.as_deref()
    }
}

/// Send the faces that are due to the windows watching the deck's page. Costs nothing while no
/// window watches it.
pub fn publish(hub: &Hub, live: &mut Live, cfg: &Config) {
    let page = live.page().map(str::to_string);
    if !hub.wants_faces(page.as_deref()) {
        return;
    }
    for f in live.faces_due(cfg, Instant::now()) {
        hub.publish_faces(page.as_deref(), &Event::KeyFace(Box::new(f)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{CPU_ON_3, config, fake, progress, send_at, text};
    use super::*;
    use omadeck_core::live::LiveFace;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn texts(faces: &[KeyFace]) -> Vec<(u8, Option<&str>)> {
        faces.iter().map(|f| (f.index, f.face.text.as_deref())).collect()
    }

    #[test]
    fn a_window_gets_at_most_four_faces_a_key_a_second_and_the_latest_wins() {
        let (mut live, started) = fake();
        let cfg = config(&format!("{CPU_ON_3}max_fps = 15\n"));
        live.reconcile(&cfg, None);
        let t0 = Instant::now();
        send_at(&started, 0, text("1%"), t0);
        live.pump_at(t0);
        assert_eq!(texts(&live.faces_due(&cfg, t0)), [(3, Some("1%"))]);
        for (n, t) in ["2%", "3%", "4%"].iter().enumerate() {
            send_at(&started, 0, text(t), t0 + ms(50 * (n as u64 + 1)));
            live.pump_at(t0 + ms(50 * (n as u64 + 1)));
            assert!(live.faces_due(&cfg, t0 + ms(50 * (n as u64 + 1))).is_empty(), "{t} came too soon");
        }
        assert_eq!(texts(&live.faces_due(&cfg, t0 + GAP)), [(3, Some("4%"))], "only the latest, after the gap");
        assert!(live.faces_due(&cfg, t0 + GAP * 4).is_empty(), "an unchanged face isn't sent again");
    }

    #[test]
    fn a_window_that_asks_gets_every_current_face_at_once() {
        let src = format!("{CPU_ON_3}[[key]]\nindex = 4\n[key.source]\ntype = \"ram\"\n");
        let (mut live, started) = fake();
        let cfg = config(&src);
        live.reconcile(&cfg, None);
        let t0 = Instant::now();
        send_at(&started, 0, text("12%"), t0);
        send_at(&started, 1, text("40%"), t0);
        live.pump_at(t0);
        assert_eq!(live.faces_due(&cfg, t0).len(), 2);
        live.resend_faces();
        assert_eq!(texts(&live.faces_due(&cfg, t0 + ms(1))), [(3, Some("12%")), (4, Some("40%"))]);
    }

    #[test]
    fn a_face_carries_the_keys_history_and_its_source_table() {
        let (mut live, started) = fake();
        let cfg = config(&format!("{CPU_ON_3}display = \"gauge\"\n"));
        live.reconcile(&cfg, None);
        let t0 = Instant::now();
        send_at(&started, 0, progress(0.25), t0);
        send_at(&started, 0, progress(0.5), t0 + Duration::from_secs(1));
        live.pump_at(t0 + Duration::from_secs(1));
        let sent = live.faces_due(&cfg, t0 + Duration::from_secs(1));
        assert_eq!(sent.len(), 1);
        let f = &sent[0];
        assert_eq!(f.history.as_ref().unwrap().values, [Some(0.25), Some(0.5)], "even for a gauge");
        assert_eq!(f.source.get("type").and_then(|v| v.as_str()), Some("cpu"));
        assert_eq!(f.source.get("display").and_then(|v| v.as_str()), Some("gauge"));
        assert_eq!(f.page, None);
        assert!(f.fits(cfg.key(None, 3).unwrap()).is_some());
    }

    #[test]
    fn a_key_without_progress_sends_no_history() {
        let (mut live, started) = fake();
        let cfg = config(CPU_ON_3);
        live.reconcile(&cfg, None);
        send_at(&started, 0, LiveFace { text: Some("hi".into()), ..Default::default() }, Instant::now());
        live.pump();
        assert_eq!(live.faces_due(&cfg, Instant::now())[0].history, None);
    }

    #[test]
    fn faces_of_a_page_that_is_left_are_not_sent() {
        let src = format!("{CPU_ON_3}[[page]]\nname = \"B\"\n");
        let (mut live, started) = fake();
        let cfg = config(&src);
        live.reconcile(&cfg, None);
        send_at(&started, 0, text("12%"), Instant::now());
        live.pump();
        live.reconcile(&cfg, Some("B"));
        assert!(live.faces_due(&cfg, Instant::now()).is_empty());
        assert_eq!(live.page(), Some("B"));
    }
}
