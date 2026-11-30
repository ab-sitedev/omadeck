//! Live keys on the deck: runs the sources of the page being shown and hands their faces to
//! the scheduler. See `docs/design/live-keys.md`.
//!
//! Sources run on their own threads and only send faces back; all painting stays on the deck
//! loop's thread.

mod cpu;
mod ticker;

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::Instant;

use omadeck_core::Config;
use omadeck_core::live::{LiveFace, LiveSource, SourceKind};

use crate::sched::Scheduler;

/// A face from a running source.
pub struct Msg {
    id: u64,
    index: u8,
    face: LiveFace,
}

/// Where a source sends its faces.
pub struct Sink {
    tx: mpsc::Sender<Msg>,
    id: u64,
    index: u8,
}

impl Sink {
    /// False once nobody is listening, so the source should stop.
    pub fn send(&self, face: LiveFace) -> bool {
        self.tx.send(Msg { id: self.id, index: self.index, face: face.rounded() }).is_ok()
    }
}

/// Keeps a source running; dropping it stops the source.
pub type Handle = Box<dyn Send>;

/// Starts a source, or says why it can't (logged by the caller).
pub type Starter = Box<dyn FnMut(&LiveSource, Sink) -> Result<Handle, String>>;

struct Running {
    id: u64,
    source: LiveSource,
    _handle: Handle,
}

pub struct Live {
    start: Starter,
    next_id: u64,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    running: BTreeMap<u8, Running>,
    sched: Scheduler,
}

impl Live {
    pub fn new() -> Self {
        Self::with_starter(Box::new(start))
    }

    pub fn with_starter(start: Starter) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { start, next_id: 0, tx, rx, running: BTreeMap::new(), sched: Scheduler::default() }
    }

    /// Run exactly the sources of `page`'s keys. Sources that are the same as before keep
    /// running; the rest are stopped or started.
    pub fn reconcile(&mut self, cfg: &Config, page: Option<&str>) {
        let mut wanted = BTreeMap::new();
        for k in cfg.page(page).into_iter().flat_map(|keys| keys.iter()) {
            match LiveSource::of(k) {
                None => {}
                Some(Ok(s)) => {
                    wanted.insert(k.index, s);
                }
                Some(Err(e)) => log::warn!("key {}: {e:#}; drawing it as configured", k.index),
            }
        }
        self.running.retain(|i, r| {
            let keep = wanted.get(i) == Some(&r.source);
            if !keep {
                log::info!("key {i}: live source stopped");
            }
            keep
        });
        for (i, source) in wanted {
            if self.running.contains_key(&i) {
                continue;
            }
            if let SourceKind::Unknown { kind } = &source.kind {
                log::warn!("key {i}: this omadeckd doesn't know the live source “{kind}”; drawing it as configured");
                continue;
            }
            self.next_id += 1;
            let id = self.next_id;
            match (self.start)(&source, Sink { tx: self.tx.clone(), id, index: i }) {
                Ok(handle) => {
                    log::info!("key {i}: live, {}", source.summary());
                    self.running.insert(i, Running { id, source, _handle: handle });
                }
                Err(e) => log::warn!("key {i}: couldn't start its live source: {e}"),
            }
        }
        let running = &self.running;
        self.sched.retain(|i| running.contains_key(&i));
    }

    /// Take in the faces sources sent since the last call.
    pub fn pump(&mut self) {
        for m in self.rx.try_iter() {
            // A face from a source that has since been stopped or replaced is stale.
            if let Some(r) = self.running.get(&m.index).filter(|r| r.id == m.id) {
                self.sched.offer(m.index, m.face, r.source.min_gap());
            }
        }
    }

    /// Keys to repaint now.
    pub fn due(&self, now: Instant) -> Vec<u8> {
        self.sched.due(now)
    }

    /// The face to draw key `i` with, and the glyph to use if the key has none.
    pub fn face(&self, i: u8) -> Option<(&LiveFace, Option<&'static str>)> {
        let glyph = self.running.get(&i)?.source.default_glyph();
        self.sched.face(i).map(|f| (f, glyph))
    }

    /// Key `i` was just drawn with its current face.
    pub fn painted(&mut self, i: u8, now: Instant) {
        self.sched.painted(i, now);
    }
}

fn start(source: &LiveSource, sink: Sink) -> Result<Handle, String> {
    match &source.kind {
        SourceKind::Cpu { interval } => Ok(Box::new(cpu::start(*interval, sink)?)),
        SourceKind::Unknown { kind } => Err(format!("unknown source “{kind}”")),
    }
}

/// One face for `source` right now, for `omadeckd snapshot`. May take a moment (CPU usage is
/// measured over a short span).
pub fn sample_once(source: &LiveSource) -> Option<LiveFace> {
    let face = match &source.kind {
        SourceKind::Cpu { .. } => cpu::sample_once()?,
        SourceKind::Unknown { .. } => return None,
    };
    Some(face.rounded())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    /// A `Live` whose sources don't run: each start is recorded, and its sink kept so the test
    /// can send faces as that source.
    type Started = Rc<RefCell<Vec<(u8, Sink)>>>;

    fn fake() -> (Live, Started) {
        let started = Rc::new(RefCell::new(Vec::new()));
        let log = started.clone();
        let live = Live::with_starter(Box::new(move |_, sink: Sink| {
            log.borrow_mut().push((sink.index, sink));
            Ok(Box::new(()) as Handle)
        }));
        (live, started)
    }

    fn config(src: &str) -> Config {
        Config::parse(src).unwrap()
    }

    const CPU_ON_3: &str = "[[key]]\nindex = 3\nlabel = \"CPU\"\n[key.source]\ntype = \"cpu\"\n";

    fn text(t: &str) -> LiveFace {
        LiveFace { text: Some(t.into()), ..Default::default() }
    }

    #[test]
    fn an_unrelated_config_change_does_not_restart_a_source() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        let edited = format!("{CPU_ON_3}\n[[key]]\nindex = 4\nlabel = \"New\"\n");
        live.reconcile(&config(&edited), None);
        let mut relabelled = config(CPU_ON_3);
        relabelled.keys.get_mut(3).label = "Processor".into();
        live.reconcile(&relabelled, None);
        assert_eq!(started.borrow().len(), 1);
    }

    #[test]
    fn a_changed_source_is_restarted() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        live.reconcile(&config(&format!("{CPU_ON_3}interval_ms = 500\n")), None);
        assert_eq!(started.borrow().len(), 2);
    }

    #[test]
    fn leaving_a_page_stops_its_sources() {
        let src = "[[page]]\nname = \"Stats\"\n[[page.key]]\nindex = 0\n[page.key.source]\ntype = \"cpu\"\n";
        let (mut live, started) = fake();
        live.reconcile(&config(src), Some("Stats"));
        assert_eq!(started.borrow().len(), 1);
        live.reconcile(&config(src), None);
        assert!(live.running.is_empty());
        // Back again: started afresh.
        live.reconcile(&config(src), Some("Stats"));
        assert_eq!(started.borrow().len(), 2);
    }

    #[test]
    fn faces_from_a_stopped_source_are_ignored() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        live.reconcile(&config(&format!("{CPU_ON_3}interval_ms = 500\n")), None);
        let sinks = started.borrow();
        assert!(sinks[0].1.send(text("old")), "the channel is still open");
        live.pump();
        assert!(live.face(3).is_none(), "a face from the replaced source got through");
        sinks[1].1.send(text("new"));
        live.pump();
        assert_eq!(live.face(3).map(|(f, _)| f.clone()), Some(text("new")));
    }

    #[test]
    fn a_key_whose_source_is_removed_goes_back_to_its_configured_face() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        started.borrow()[0].1.send(text("12%"));
        live.pump();
        assert_eq!(live.due(Instant::now()), vec![3]);
        live.reconcile(&config("[[key]]\nindex = 3\nlabel = \"CPU\"\n"), None);
        assert!(live.face(3).is_none());
        assert!(live.due(Instant::now()).is_empty());
    }

    #[test]
    fn an_unknown_or_broken_source_is_not_started() {
        let (mut live, started) = fake();
        let src = "[[key]]\nindex = 0\n[key.source]\ntype = \"weather\"\n\
                   [[key]]\nindex = 1\n[key.source]\ntype = \"cpu\"\ninterval_ms = 1\n";
        live.reconcile(&config(src), None);
        assert!(started.borrow().is_empty());
    }

    #[test]
    fn faces_respect_the_source_cap() {
        let (mut live, started) = fake();
        live.reconcile(&config(&format!("{CPU_ON_3}max_fps = 2\n")), None);
        let t0 = Instant::now();
        started.borrow()[0].1.send(text("1%"));
        live.pump();
        live.painted(3, t0);
        started.borrow()[0].1.send(text("2%"));
        live.pump();
        assert!(live.due(t0 + Duration::from_millis(400)).is_empty());
        assert_eq!(live.due(t0 + Duration::from_millis(500)), vec![3]);
        assert_eq!(live.face(3).unwrap().1, Some("f4bc"));
    }
}
