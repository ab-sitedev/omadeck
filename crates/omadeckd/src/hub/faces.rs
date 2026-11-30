//! Live faces for configurator windows that ask for them (`docs/design/live-editor.md`).
//!
//! A window sends `watch_faces { page }`; from then on it gets the `key_face` events of that
//! page while the deck shows it. A window that never asks (the Waybar `status --follow`
//! client, `snapshot`) gets none. Faces share the window's event queue, so a window that falls
//! behind is disconnected like any other.

use std::sync::{Arc, Mutex};

use omadeck_core::ipc::{Command, Event};

use super::{Client, Hub};

/// The page whose faces a window watches: `None` until it asks, `Some(None)` for home.
pub type Watch = Arc<Mutex<Option<Option<String>>>>;

/// Called by a window's reader thread for every command it sends.
pub fn note(cmd: &Command, watch: &Watch) {
    if let Command::WatchFaces { page } = cmd {
        *watch.lock().unwrap() = Some(page.clone());
    }
}

impl Client {
    fn watches(&self, page: Option<&str>) -> bool {
        self.faces.lock().unwrap().as_ref().is_some_and(|p| p.as_deref() == page)
    }
}

impl Hub {
    /// Whether any window wants the faces of `page`.
    pub fn wants_faces(&self, page: Option<&str>) -> bool {
        self.inner.lock().unwrap().clients.iter().any(|c| c.watches(page))
    }

    /// Send a face of `page` to the windows watching it.
    pub fn publish_faces(&self, page: Option<&str>, ev: &Event) {
        let line = ev.to_line();
        self.inner.lock().unwrap().clients.retain(|c| !c.watches(page) || c.send(&line));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{socket, wait_for_clients};
    use super::*;
    use omadeck_core::live::LiveFace;
    use omadeck_core::live::feed::KeyFace;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    fn face(page: Option<&str>, text: &str) -> Event {
        Event::KeyFace(Box::new(KeyFace {
            page: page.map(str::to_string),
            index: 1,
            face: LiveFace { text: Some(text.into()), ..Default::default() },
            history: None,
            source: Default::default(),
        }))
    }

    fn watch(window: &mut UnixStream, page: Option<&str>) {
        let cmd = Command::WatchFaces { page: page.map(str::to_string) };
        window.write_all((serde_json::to_string(&cmd).unwrap() + "\n").as_bytes()).unwrap();
    }

    fn wait_until_watched(hub: &Hub, page: Option<&str>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !hub.wants_faces(page) {
            assert!(Instant::now() < deadline, "the window's watch never registered");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The events a window reads within `ms`, after its two greeting lines.
    fn read_for(window: UnixStream, ms: u64) -> Vec<String> {
        window.set_read_timeout(Some(Duration::from_millis(ms))).unwrap();
        BufReader::new(window).lines().map_while(Result::ok).skip(2).collect()
    }

    #[test]
    fn faces_go_only_to_windows_watching_that_page() {
        let path = socket("faces");
        let hub = Hub::start(path.clone()).unwrap();
        let mut stats = UnixStream::connect(&path).unwrap();
        let mut home = UnixStream::connect(&path).unwrap();
        let bar = UnixStream::connect(&path).unwrap();
        wait_for_clients(&hub, 3);
        watch(&mut stats, Some("Stats"));
        watch(&mut home, None);
        wait_until_watched(&hub, Some("Stats"));
        wait_until_watched(&hub, None);
        assert!(!hub.wants_faces(Some("Media")));

        hub.publish_faces(Some("Stats"), &face(Some("Stats"), "42%"));
        hub.publish(Event::KeyUp { index: 3 });

        let got = read_for(stats, 300);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].contains("\"key_face\"") && got[0].contains("42%"), "{got:?}");
        let got = read_for(home, 300);
        assert_eq!(got, [Event::KeyUp { index: 3 }.to_line().trim_end()], "home's window got Stats' face");
        let got = read_for(bar, 300);
        assert_eq!(got, [Event::KeyUp { index: 3 }.to_line().trim_end()], "a window that never asked got a face");
        hub.shutdown();
    }

    #[test]
    fn a_window_watching_faces_that_falls_behind_is_disconnected() {
        let path = socket("faces-stuck");
        let hub = Hub::start(path.clone()).unwrap();
        let mut stuck = UnixStream::connect(&path).unwrap();
        wait_for_clients(&hub, 1);
        watch(&mut stuck, Some("Stats"));
        wait_until_watched(&hub, Some("Stats"));

        let start = Instant::now();
        for i in 0..20_000 {
            hub.publish_faces(Some("Stats"), &face(Some("Stats"), &format!("{i:0>200}")));
        }
        assert!(start.elapsed() < Duration::from_secs(1), "publishing took {:?}", start.elapsed());
        assert!(!hub.wants_faces(Some("Stats")), "the stuck window is still subscribed");
        stuck.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut sink = Vec::new();
        stuck.read_to_end(&mut sink).expect("the socket should close, not time out");
        hub.shutdown();
    }

    #[test]
    fn asking_for_faces_also_reaches_the_daemon() {
        let path = socket("faces-cmd");
        let hub = Hub::start(path.clone()).unwrap();
        let mut window = UnixStream::connect(&path).unwrap();
        watch(&mut window, Some("Stats"));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(cmd) = hub.commands().next() {
                assert_eq!(cmd, Command::WatchFaces { page: Some("Stats".into()) });
                break;
            }
            assert!(Instant::now() < deadline, "the command never arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
        hub.shutdown();
    }
}
