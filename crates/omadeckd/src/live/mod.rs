//! Live keys on the deck: runs the sources of the page being shown and hands their faces to
//! the scheduler. See `docs/design/live-keys.md`.
//!
//! Sources run on their own threads and only send faces back; all painting stays on the deck
//! loop's thread. Nothing runs while no deck is connected. Each key's last face is remembered
//! per page, so coming back to a page (or reconnecting the deck) shows it at once.

mod clock;
mod command;
mod cpu;
pub mod feed;
mod gpu;
mod ram;
mod ticker;
#[cfg(test)]
mod watchers;

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use omadeck_core::art::{self, History, KeyArt, LiveView};
use omadeck_core::live::{Display, LiveFace, LiveSource, SourceKind};
use omadeck_core::render::RgbaImage;
use omadeck_core::{Config, KeyConfig, Renderer, Style, action};

use crate::anim::{self, Anim, Budget};
use crate::sched::Scheduler;

/// A face from a running source, and when it was sampled.
pub struct Msg {
    id: u64,
    index: u8,
    face: LiveFace,
    at: Instant,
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
        self.tx.send(Msg { id: self.id, index: self.index, face: face.rounded(), at: Instant::now() }).is_ok()
    }
}

/// A running source; dropping it stops the source.
pub trait Source: Send {
    /// Report now: a state key's action has finished (see `docs/design/state-keys.md`). Sources
    /// that sample on their own schedule ignore it.
    fn refresh(&self) {}
}

impl Source for () {}

/// Keeps a source running; dropping it stops the source.
pub type Handle = Box<dyn Source>;

/// Starts a source, given when its key last reported (on an earlier visit to the page), or
/// says why it can't (logged by the caller).
pub type Starter = Box<dyn FnMut(&LiveSource, Sink, Option<Instant>) -> Result<Handle, String>>;

struct Running {
    id: u64,
    source: LiveSource,
    handle: Handle,
}

/// How long a state key's action may run and still count as answered by the next face.
const PRESS_LIMIT: Duration = Duration::from_secs(10);
/// How long after a state key's action finishes its faces are still painted at once.
const ANSWER_WINDOW: Duration = Duration::from_secs(1);
/// How often the deck loop looks for faces while a state key is waiting for one.
const URGENT_LOOK: Duration = Duration::from_millis(10);

/// A key's last face and its history, kept while its page isn't shown.
struct Memo {
    source: LiveSource,
    face: LiveFace,
    at: Instant,
    history: History,
}

/// History columns when no deck has said its key size yet (the MK.2's).
const DEFAULT_KEY_PX: u32 = 72;

pub struct Live {
    start: Starter,
    next_id: u64,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    running: BTreeMap<u8, Running>,
    sched: Scheduler,
    /// Whether a deck is connected; nothing runs while it isn't.
    active: bool,
    /// The page last reconciled.
    page: Option<String>,
    /// Last face of every live key, by page and key.
    memory: HashMap<(Option<String>, u8), Memo>,
    art: KeyArt,
    /// Whether to follow the Omarchy theme's warning/error colours (not in tests).
    read_theme: bool,
    /// The deck's key width in pixels: one history column each.
    key_px: u32,
    /// The deck's number of keys; keys past it aren't live.
    key_count: u8,
    /// Animated pictures on the page being shown.
    anim: Anim,
    /// Background writes (live faces and frames) the deck can take now.
    budget: Budget,
    /// Background writes [`Live::due`] granted that haven't been drawn yet.
    granted: usize,
    /// When each key was last drawn, so due keys go least recently drawn first.
    last_painted: HashMap<u8, Instant>,
    /// State keys whose action finished, by source id: they're asked to report now.
    finished_tx: mpsc::Sender<(u64, u8)>,
    finished_rx: mpsc::Receiver<(u64, u8)>,
    /// State keys answering a press, until when: their faces are painted at once.
    urgent: HashMap<u8, Instant>,
    /// When a state key answering a press was pressed, and when its action finished (logged).
    presses: HashMap<u8, (Instant, Option<Instant>)>,
    /// The state each state key last showed on the deck.
    shown: HashMap<u8, String>,
    /// Faces for configurator windows, at most one per key per [`feed::GAP`]
    /// (`docs/design/live-editor.md`).
    feed: Scheduler,
}

impl Live {
    /// Inactive until [`Live::set_active`] says a deck is connected.
    pub fn new() -> Self {
        let mut live = Self::with_starter(Box::new(start));
        live.read_theme = true;
        live.art.load_theme();
        live
    }

    pub fn with_starter(start: Starter) -> Self {
        let (tx, rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        Self {
            start,
            next_id: 0,
            tx,
            rx,
            running: BTreeMap::new(),
            sched: Scheduler::default(),
            active: false,
            page: None,
            memory: HashMap::new(),
            art: KeyArt::new(),
            read_theme: false,
            key_px: DEFAULT_KEY_PX,
            key_count: u8::MAX,
            anim: Anim::default(),
            budget: Budget::default(),
            granted: 0,
            last_painted: HashMap::new(),
            finished_tx,
            finished_rx,
            urgent: HashMap::new(),
            presses: HashMap::new(),
            shown: HashMap::new(),
            feed: Scheduler::default(),
        }
    }

    /// Key `i` was pressed or let go and is about to run an action. For a state key, the
    /// `done` to run it with: when the action finishes, the key's source is asked to report
    /// now. Until then (and a moment after), its faces are painted as soon as they come.
    pub fn after(&mut self, i: u8, now: Instant) -> Option<action::Done> {
        let r = self.running.get(&i).filter(|r| !r.source.states.is_empty())?;
        self.urgent.insert(i, now + PRESS_LIMIT);
        self.presses.insert(i, (now, None));
        let (tx, id) = (self.finished_tx.clone(), r.id);
        Some(Box::new(move || {
            let _ = tx.send((id, i));
        }))
    }

    /// The deck's layout: how many keys it has (keys past that aren't live) and their size,
    /// which is how many samples a history graph holds.
    pub fn set_deck(&mut self, info: &omadeck_core::DeckInfo) {
        self.key_count = info.key_count();
        let px = info.key_size;
        if px != self.key_px {
            self.key_px = px;
            for m in self.memory.values_mut() {
                m.history.resize(px as usize);
            }
        }
    }

    /// A deck was connected (`true`) or went away: start or stop the page's sources.
    pub fn set_active(&mut self, active: bool, cfg: &Config, page: Option<&str>) {
        if self.active != active {
            self.active = active;
            self.anim.reset();
            if !active && !self.running.is_empty() {
                log::info!("no deck; pausing live keys");
            }
        }
        self.reconcile(cfg, page);
    }

    /// Run exactly the sources of `page`'s keys (none while inactive). Sources that run the same
    /// thing as before keep running, even if they're drawn differently now; the rest are
    /// stopped or started.
    pub fn reconcile(&mut self, cfg: &Config, page: Option<&str>) {
        if self.page.as_deref() != page {
            // Animations start over on the new page; the old page's stop.
            self.anim.reset();
            self.last_painted.clear();
        }
        self.page = page.map(str::to_string);
        // Called on every reload, which is also how a theme change or a new GIF arrives.
        if self.read_theme {
            self.art.load_theme();
        }
        self.art.refresh();
        let mut wanted = BTreeMap::new();
        for k in cfg.page(page).into_iter().flat_map(|keys| keys.iter()) {
            if let Err(e) = art::key_max_fps(k) {
                log::warn!("key {}: {e}; animating at up to {} fps", k.index, anim::MAX_ANIM_FPS);
            }
            if k.index >= self.key_count {
                continue;
            }
            match LiveSource::of(k) {
                None => {}
                Some(Ok(s)) => {
                    wanted.insert(k.index, s);
                }
                Some(Err(e)) => log::warn!("key {}: {e:#}; drawing it as configured", k.index),
            }
        }
        // Forget faces of keys that are gone or whose source changed.
        self.memory.retain(|(p, i), m| {
            cfg.key(p.as_deref(), *i)
                .and_then(LiveSource::of)
                .and_then(Result::ok)
                .is_some_and(|s| s.same_feed(&m.source))
        });
        if !self.active {
            wanted.clear();
        }
        self.running.retain(|i, r| match wanted.get(i).filter(|w| w.same_feed(&r.source)) {
            Some(w) => {
                // Same feed, maybe a new look (caption, display, thresholds, max_fps).
                r.source = w.clone();
                true
            }
            None => {
                log::info!("key {i}: live source stopped");
                false
            }
        });
        let running = &self.running;
        self.sched.retain(|i| running.contains_key(&i));
        self.feed.retain(|i| running.contains_key(&i));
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
            let mut memo = self.memory.get_mut(&(self.page.clone(), i)).filter(|m| m.source.same_feed(&source));
            match (self.start)(&source, Sink { tx: self.tx.clone(), id, index: i }, memo.as_ref().map(|m| m.at)) {
                Ok(handle) => {
                    log::info!("key {i}: live, {}", source.summary());
                    if let Some(m) = memo.as_mut() {
                        // Coming back after a pause: the graph gets the time away as a gap.
                        m.history.catch_up(Instant::now());
                        self.sched.offer_rev(i, m.face.clone(), rev(&source, &m.history), source.min_gap());
                        self.feed.offer_rev(i, m.face.clone(), m.history.rev(), feed::GAP);
                    }
                    self.running.insert(i, Running { id, source, handle });
                }
                Err(e) => log::warn!("key {i}: couldn't start its live source: {e}"),
            }
        }
    }

    /// Take in the faces sources sent since the last call, and GIFs decoded since.
    pub fn pump(&mut self) {
        self.pump_at(Instant::now());
    }

    fn pump_at(&mut self, now: Instant) {
        if self.art.poll() {
            self.anim.decoded(now);
        }
        // State keys whose action finished: ask their source for the state it's in now.
        for (id, i) in self.finished_rx.try_iter() {
            if let Some(r) = self.running.get(&i).filter(|r| r.id == id) {
                log::debug!("key {i}: action finished; asking its source to report");
                r.handle.refresh();
                self.urgent.insert(i, now + ANSWER_WINDOW);
                if let Some((_, finished)) = self.presses.get_mut(&i) {
                    finished.get_or_insert(now);
                }
            }
        }
        self.urgent.retain(|i, until| *until > now && self.running.contains_key(i));
        let urgent = &self.urgent;
        self.presses.retain(|i, _| urgent.contains_key(i));
        for m in self.rx.try_iter() {
            // A face from a source that has since been stopped or replaced is stale.
            let Some(r) = self.running.get(&m.index).filter(|r| r.id == m.id) else { continue };
            if self.urgent.contains_key(&m.index) {
                self.sched.hurry(m.index, now);
            }
            let key_px = self.key_px as usize;
            let memo = self.memory.entry((self.page.clone(), m.index)).or_insert_with(|| Memo {
                source: r.source.clone(),
                face: LiveFace::default(),
                at: m.at,
                history: History::new(key_px, r.source.interval()),
            });
            if let Some(p) = m.face.progress {
                memo.history.push(m.at, p);
            }
            self.sched.offer_rev(m.index, m.face.clone(), rev(&r.source, &memo.history), r.source.min_gap());
            self.feed.offer_rev(m.index, m.face.clone(), memo.history.rev(), feed::GAP);
            memo.source = r.source.clone();
            memo.face = m.face;
            memo.at = m.at;
        }
    }

    /// Keys to repaint now: changed live faces and due animation frames, least recently drawn
    /// first, as many as the write budget allows (the rest stay due).
    pub fn due(&mut self, now: Instant) -> Vec<u8> {
        let mut keys = self.sched.due(now);
        for i in self.anim.due(now) {
            if !keys.contains(&i) {
                keys.push(i);
            }
        }
        keys.sort_by_key(|i| (self.last_painted.get(i).copied(), *i));
        let n = self.budget.take(now, keys.len());
        keys.truncate(n);
        self.granted = n;
        keys
    }

    /// How long the deck loop may wait for button presses before looking here again.
    pub fn wait(&self, now: Instant, cap: Duration) -> Duration {
        let mut w = self.sched.wait(now, cap).min(self.anim.wait(now, cap));
        if !self.urgent.is_empty() {
            // A state key is waiting for its answer, which can't wake the loop.
            w = w.min(URGENT_LOOK);
        }
        // Something is due: as soon as the budget allows.
        if w.is_zero() { self.budget.wait(now).min(cap) } else { w }
    }

    /// The face to draw key `i` with, and its source.
    #[cfg(test)]
    pub fn face(&self, i: u8) -> Option<(&LiveFace, &LiveSource)> {
        let source = &self.running.get(&i)?.source;
        self.sched.face(i).map(|f| (f, source))
    }

    /// What key `i` shows right now, if its source has reported.
    #[cfg(test)]
    pub fn view(&self, i: u8) -> Option<LiveView<'_>> {
        view(&self.running, &self.sched, &self.memory, &self.page, i)
    }

    /// Draw key `i` of the page being shown, live face and all, and note that it was painted.
    pub fn render(
        &mut self,
        r: &mut Renderer,
        key: Option<&KeyConfig>,
        style: &Style,
        size: u32,
        i: u8,
        pressed: bool,
    ) -> RgbaImage {
        let now = Instant::now();
        let live = view(&self.running, &self.sched, &self.memory, &self.page, i);
        let clock = self.anim.clock(i, now);
        let (img, next) = self.art.render_at(r, key, live, style, size, pressed, clock);
        if let Some(state) = live.filter(|v| !v.source.states.is_empty()).and_then(|v| v.face.state.clone()) {
            self.log_state(i, state, now);
        }
        self.painted(i, now);
        self.last_painted.insert(i, now);
        // Granted writes were taken from the budget already; the rest (presses, page changes)
        // aren't held back, but they use it up.
        if self.granted > 0 {
            self.granted -= 1;
        } else {
            self.budget.spend(now);
        }
        let gap = anim::frame_gap(key.and_then(|k| art::key_max_fps(k).ok().flatten()));
        self.anim.drawn(i, now, next, gap);
        img
    }

    /// Log (at debug) a state key showing a new state, and how long that took.
    fn log_state(&mut self, i: u8, state: String, now: Instant) {
        if self.shown.get(&i) == Some(&state) {
            return;
        }
        let ms = |t: Instant| now.saturating_duration_since(t).as_secs_f64() * 1000.0;
        let reported = self.memory.get(&(self.page.clone(), i)).map_or(0.0, |m| ms(m.at));
        match self.presses.get(&i) {
            Some((pressed, finished)) => log::debug!(
                "key {i}: shows “{state}” {:.1} ms after the press ({} ms after its action finished, {reported:.1} ms \
                 after its source reported it)",
                ms(*pressed),
                finished.map_or("not yet".into(), |f| format!("{:.1}", ms(f))),
            ),
            None => log::debug!("key {i}: shows “{state}” {reported:.1} ms after its source reported it"),
        }
        self.shown.insert(i, state);
    }

    /// Draw key `i` as it is now, without counting it as painted (for a snapshot).
    pub fn draw(&mut self, r: &mut Renderer, key: Option<&KeyConfig>, style: &Style, size: u32, i: u8) -> RgbaImage {
        let live = view(&self.running, &self.sched, &self.memory, &self.page, i);
        let clock = self.anim.clock(i, Instant::now());
        self.art.render_at(r, key, live, style, size, false, clock).0
    }

    /// Key `i` was just drawn with its current face.
    pub fn painted(&mut self, i: u8, now: Instant) {
        self.sched.painted(i, now);
    }
}

fn view<'a>(
    running: &'a BTreeMap<u8, Running>,
    sched: &'a Scheduler,
    memory: &'a HashMap<(Option<String>, u8), Memo>,
    page: &Option<String>,
    i: u8,
) -> Option<LiveView<'a>> {
    let source = &running.get(&i)?.source;
    let face = sched.face(i)?;
    let history = memory.get(&(page.clone(), i)).map(|m| &m.history);
    Some(LiveView { face, source, history })
}

/// What, besides the face, makes a key need repainting: a spark's history moving.
fn rev(source: &LiveSource, history: &History) -> u64 {
    if source.look.display == Display::Spark { history.rev() } else { 0 }
}

fn start(source: &LiveSource, sink: Sink, last: Option<Instant>) -> Result<Handle, String> {
    match &source.kind {
        SourceKind::Cpu { interval } => Ok(Box::new(cpu::start(*interval, sink)?)),
        SourceKind::Ram { interval, show } => Ok(Box::new(ram::start(*interval, *show, sink)?)),
        SourceKind::Gpu { interval, show, gpu } => Ok(Box::new(gpu::start(*show, *gpu, *interval, sink)?)),
        SourceKind::Clock { format } => Ok(Box::new(clock::start(format, sink)?)),
        SourceKind::Command { command, interval } => Ok(Box::new(command::start(command, *interval, last, sink)?)),
        SourceKind::Unknown { kind } => Err(format!("unknown source “{kind}”")),
    }
}

/// One face for `source` right now, for `omadeckd snapshot`. May take a moment (CPU usage is
/// measured over a short span; a command or `nvidia-smi` gets a few seconds for its first line).
pub fn sample_once(index: u8, source: &LiveSource) -> Option<LiveFace> {
    let face = match &source.kind {
        SourceKind::Cpu { .. } => cpu::sample_once()?,
        SourceKind::Ram { show, .. } => ram::sample_once(*show)?,
        SourceKind::Gpu { interval, show, gpu } => gpu::sample_once(index, *show, *gpu, *interval)?,
        SourceKind::Clock { format } => clock::sample_once(format)?,
        SourceKind::Command { command, interval } => command::sample_once(index, command, *interval)?,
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
    /// Each start: the key, its sink, and when the key last reported.
    pub(super) type Started = Rc<RefCell<Vec<(u8, Sink, Option<Instant>)>>>;

    /// Like `fake_offline`, with a deck connected.
    pub(super) fn fake() -> (Live, Started) {
        let (mut live, started) = fake_offline();
        live.active = true;
        (live, started)
    }

    fn fake_offline() -> (Live, Started) {
        let started = Rc::new(RefCell::new(Vec::new()));
        let log = started.clone();
        let live = Live::with_starter(Box::new(move |_, sink: Sink, last| {
            log.borrow_mut().push((sink.index, sink, last));
            Ok(Box::new(()) as Handle)
        }));
        (live, started)
    }

    pub(super) fn config(src: &str) -> Config {
        Config::parse(src).unwrap()
    }

    pub(super) const CPU_ON_3: &str = "[[key]]\nindex = 3\nlabel = \"CPU\"\n[key.source]\ntype = \"cpu\"\n";

    pub(super) fn text(t: &str) -> LiveFace {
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
        assert_eq!(live.face(3).unwrap().1.default_glyph(), Some("f4bc"));
    }

    const STATS: &str = "[[key]]\nindex = 4\nlabel = \"Stats\"\n\
                         [[page]]\nname = \"Stats\"\n[[page.key]]\nindex = 3\n\
                         [page.key.source]\ntype = \"command\"\ncommand = \"weather\"\ninterval_ms = 600000\n";

    fn face_on(live: &Live, i: u8) -> Option<LiveFace> {
        live.face(i).map(|(f, _)| f.clone())
    }

    #[test]
    fn nothing_runs_without_a_deck() {
        let (mut live, started) = fake_offline();
        let cfg = config(CPU_ON_3);
        live.reconcile(&cfg, None);
        assert!(started.borrow().is_empty());
        live.set_active(true, &cfg, None);
        assert_eq!(started.borrow().len(), 1);
        live.set_active(false, &cfg, None);
        assert!(live.running.is_empty());
        // A page change or reload while the deck is away starts nothing either.
        live.reconcile(&cfg, None);
        assert!(live.running.is_empty());
    }

    #[test]
    fn returning_to_a_page_shows_its_last_face_at_once() {
        let (mut live, started) = fake();
        let cfg = config(STATS);
        live.reconcile(&cfg, Some("Stats"));
        started.borrow()[0].1.send(text("23°"));
        live.pump();
        live.reconcile(&cfg, None);
        assert_eq!(face_on(&live, 3), None);
        live.reconcile(&cfg, Some("Stats"));
        assert_eq!(face_on(&live, 3), Some(text("23°")), "the last face should be back before any new sample");
        assert_eq!(live.due(Instant::now()), vec![3]);
    }

    #[test]
    fn a_source_is_told_when_its_key_last_reported() {
        let (mut live, started) = fake();
        let cfg = config(STATS);
        live.reconcile(&cfg, Some("Stats"));
        let before = Instant::now();
        started.borrow()[0].1.send(text("23°"));
        live.pump();
        live.reconcile(&cfg, None);
        live.reconcile(&cfg, Some("Stats"));
        let s = started.borrow();
        assert_eq!(s[0].2, None, "the first visit has nothing to go on");
        assert!(s[1].2.is_some_and(|t| t >= before), "the second start wasn't told about the first face");
    }

    #[test]
    fn a_reconnected_deck_shows_the_last_faces_at_once() {
        let (mut live, started) = fake();
        let cfg = config(CPU_ON_3);
        live.reconcile(&cfg, None);
        started.borrow()[0].1.send(text("12%"));
        live.pump();
        live.set_active(false, &cfg, None);
        live.set_active(true, &cfg, None);
        assert_eq!(face_on(&live, 3), Some(text("12%")));
    }

    #[test]
    fn the_last_face_is_forgotten_when_the_source_changes() {
        let (mut live, started) = fake();
        live.reconcile(&config(STATS), Some("Stats"));
        started.borrow()[0].1.send(text("23°"));
        live.pump();
        live.reconcile(&config(STATS), None);
        let changed = STATS.replace("command = \"weather\"", "command = \"weather Paris\"");
        live.reconcile(&config(&changed), Some("Stats"));
        assert_eq!(face_on(&live, 3), None);
        assert_eq!(started.borrow()[1].2, None);
    }

    #[test]
    fn a_key_on_another_page_does_not_get_this_pages_face() {
        let src = format!(
            "{CPU_ON_3}[[page]]\nname = \"B\"\n[[page.key]]\nindex = 3\n[page.key.source]\ntype = \"cpu\"\ninterval_ms = 500\n"
        );
        let (mut live, started) = fake();
        let cfg = config(&src);
        live.reconcile(&cfg, None);
        started.borrow()[0].1.send(text("12%"));
        live.pump();
        live.reconcile(&cfg, Some("B"));
        assert_eq!(face_on(&live, 3), None);
        assert!(live.due(Instant::now()).is_empty());
    }

    /// Send a face as the source started `n`-th, sampled at `at`.
    pub(super) fn send_at(started: &Started, n: usize, face: LiveFace, at: Instant) {
        let s = started.borrow();
        let sink = &s[n].1;
        sink.tx.send(Msg { id: sink.id, index: sink.index, face, at }).unwrap();
    }

    pub(super) fn progress(p: f32) -> LiveFace {
        LiveFace { text: Some(format!("{:.0}%", p * 100.0)), progress: Some(p), ..Default::default() }
    }

    fn history_of(live: &Live, i: u8) -> Vec<Option<f32>> {
        live.view(i).and_then(|v| v.history).map(|h| h.columns().collect()).unwrap_or_default()
    }

    #[test]
    fn changing_how_a_key_looks_does_not_restart_its_source() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        started.borrow()[0].1.send(progress(0.5));
        live.pump();
        for look in ["caption = \"CPU\"", "display = \"spark\"", "max_fps = 10", "display = \"gauge\"\ncaption = \"x\""]
        {
            live.reconcile(&config(&format!("{CPU_ON_3}{look}\n")), None);
            assert_eq!(started.borrow().len(), 1, "{look} restarted the source");
        }
        let v = live.view(3).unwrap();
        assert_eq!(
            (v.source.look.display, v.source.caption.as_deref()),
            (Display::Gauge, Some("x")),
            "the new look is used"
        );
        assert_eq!(history_of(&live, 3), vec![Some(0.5)], "and the history is kept");
    }

    #[test]
    fn each_sample_with_progress_goes_into_the_keys_history() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        let t0 = Instant::now();
        for (n, p) in [0.1, 0.2, 0.3].into_iter().enumerate() {
            send_at(&started, 0, progress(p), t0 + Duration::from_secs(n as u64));
        }
        send_at(&started, 0, text("no progress"), t0 + Duration::from_secs(3));
        live.pump();
        assert_eq!(history_of(&live, 3), vec![Some(0.1), Some(0.2), Some(0.3)]);
    }

    #[test]
    fn a_spark_key_is_repainted_on_every_sample_even_if_the_value_is_the_same() {
        for (display, repaints) in [("spark", true), ("bar", false), ("gauge", false)] {
            let (mut live, started) = fake();
            live.reconcile(&config(&format!("{CPU_ON_3}display = \"{display}\"\n")), None);
            let t0 = Instant::now();
            send_at(&started, 0, progress(0.03), t0);
            live.pump();
            live.painted(3, t0);
            send_at(&started, 0, progress(0.03), t0 + Duration::from_secs(1));
            live.pump();
            assert_eq!(!live.due(t0 + Duration::from_secs(1)).is_empty(), repaints, "{display}");
        }
    }

    #[test]
    fn returning_to_a_page_shows_its_history_with_the_time_away_as_a_gap() {
        let src = "[[page]]\nname = \"Stats\"\n[[page.key]]\nindex = 0\n[page.key.source]\ntype = \"cpu\"\ndisplay = \"spark\"\n";
        let (mut live, started) = fake();
        let cfg = config(src);
        live.reconcile(&cfg, Some("Stats"));
        let away = Duration::from_secs(10);
        let t0 = Instant::now() - away - Duration::from_secs(2);
        send_at(&started, 0, progress(0.4), t0);
        send_at(&started, 0, progress(0.5), t0 + Duration::from_secs(1));
        live.pump();
        live.reconcile(&cfg, None);
        // Back about 11 s after the last sample: the gap is there before any new sample.
        live.reconcile(&cfg, Some("Stats"));
        let h = history_of(&live, 0);
        assert_eq!(&h[..2], &[Some(0.4), Some(0.5)]);
        assert!(h.len() >= 2 + 9 && h[2..].iter().all(Option::is_none), "{h:?}");
        assert_eq!(live.due(Instant::now()), vec![0]);
    }

    #[test]
    fn a_keys_history_is_forgotten_when_its_source_changes() {
        let (mut live, started) = fake();
        live.reconcile(&config(CPU_ON_3), None);
        started.borrow()[0].1.send(progress(0.5));
        live.pump();
        live.reconcile(&config(&format!("{CPU_ON_3}interval_ms = 500\n")), None);
        started.borrow()[1].1.send(progress(0.6));
        live.pump();
        assert_eq!(history_of(&live, 3), vec![Some(0.6)]);
    }

    #[test]
    fn the_history_holds_one_sample_per_pixel_of_the_decks_keys() {
        let (mut live, started) = fake();
        live.set_deck(&omadeck_core::DeckInfo { key_size: 4, ..omadeck_core::DeckInfo::fallback() });
        live.reconcile(&config(CPU_ON_3), None);
        let t0 = Instant::now();
        for n in 0..6 {
            send_at(&started, 0, progress(n as f32 / 10.0), t0 + Duration::from_secs(n));
        }
        live.pump();
        assert_eq!(history_of(&live, 3), vec![Some(0.2), Some(0.3), Some(0.4), Some(0.5)]);
        assert_eq!(live.view(3).unwrap().history.unwrap().cap(), 4);
    }

    /// Five CPU keys (0–4), each with a face waiting to be painted.
    fn five_live_keys() -> (Live, Started) {
        let src: String = (0..5).map(|i| format!("[[key]]\nindex = {i}\n[key.source]\ntype = \"cpu\"\n")).collect();
        let (mut live, started) = fake();
        live.reconcile(&config(&src), None);
        for (n, (_, sink, _)) in started.borrow().iter().enumerate() {
            sink.send(text(&format!("{n}%")));
        }
        live.pump();
        (live, started)
    }

    #[test]
    fn live_faces_and_animation_frames_share_the_write_budget() {
        let (mut live, _started) = five_live_keys();
        let t0 = Instant::now();
        live.anim.drawn(9, t0, omadeck_core::art::Next::Frame(Duration::ZERO), Duration::ZERO);
        let first = live.due(t0);
        assert_eq!(first.len(), anim::WRITES_PER_TURN as usize, "at most a turn's worth at once");
        for i in &first {
            live.painted(*i, t0);
            live.last_painted.insert(*i, t0);
        }
        live.granted = 0;
        assert!(live.due(t0).is_empty(), "the budget is spent");
        assert!(live.wait(t0, Duration::from_millis(100)) > Duration::ZERO, "so the loop doesn't spin");
        let later = live.due(t0 + Duration::from_millis(20));
        assert_eq!(later.len(), 2, "the rest come at 120 a second");
        assert!(later.iter().all(|i| !first.contains(i)), "the ones that waited go first: {first:?} then {later:?}");
    }

    #[test]
    fn due_keys_go_least_recently_painted_first() {
        let (mut live, _started) = five_live_keys();
        let t0 = Instant::now();
        for (i, ago) in [(0, 5), (1, 1), (2, 9), (3, 3), (4, 7)] {
            live.last_painted.insert(i, t0 - Duration::from_secs(ago));
        }
        assert_eq!(live.due(t0), vec![2, 4, 0, 3]);
    }

    #[test]
    fn a_press_or_page_change_is_never_held_back_but_animation_yields_to_it() {
        let (mut live, _started) = five_live_keys();
        let t0 = Instant::now();
        // Fifteen writes nobody asked the budget about (a page change)...
        for _ in 0..15 {
            live.budget.spend(t0);
        }
        // ...leave nothing for background writes this turn.
        assert!(live.due(t0).is_empty());
    }

    #[test]
    fn a_new_page_restarts_animation_and_stops_the_old_pages() {
        let src = "[[page]]\nname = \"B\"\n";
        let (mut live, _) = fake();
        let t0 = Instant::now();
        live.reconcile(&config(src), None);
        live.anim.drawn(3, t0, omadeck_core::art::Next::Frame(Duration::from_millis(50)), Duration::ZERO);
        live.reconcile(&config(src), None);
        assert_eq!(live.anim.due(t0 + Duration::from_secs(1)), vec![3], "a reload keeps it going");
        live.reconcile(&config(src), Some("B"));
        assert!(live.anim.due(t0 + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn a_live_key_past_the_decks_last_key_is_not_started() {
        // It could never be painted, so the loop would never stop waking for it.
        let (mut live, started) = fake();
        live.set_deck(&omadeck_core::DeckInfo::fallback());
        live.reconcile(&config("[[key]]\nindex = 20\n[key.source]\ntype = \"cpu\"\n"), None);
        assert!(started.borrow().is_empty());
        assert_eq!(live.wait(Instant::now(), Duration::from_millis(100)), Duration::from_millis(100));
    }

    /// A fake source that counts how often it was asked to report.
    struct Probe(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Source for Probe {
        fn refresh(&self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    type Asked = Vec<std::sync::Arc<std::sync::atomic::AtomicUsize>>;

    /// Like `fake`, with every source a `Probe`: `asked()[n]` counts the nth start's requests.
    fn fake_probes() -> (Live, Started, Rc<RefCell<Asked>>) {
        let started: Started = Rc::new(RefCell::new(Vec::new()));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let (log, counters) = (started.clone(), asked.clone());
        let mut live = Live::with_starter(Box::new(move |_, sink: Sink, last| {
            let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            counters.borrow_mut().push(n.clone());
            log.borrow_mut().push((sink.index, sink, last));
            Ok(Box::new(Probe(n)) as Handle)
        }));
        live.active = true;
        (live, started, asked)
    }

    fn times_asked(asked: &Rc<RefCell<Asked>>, n: usize) -> usize {
        asked.borrow()[n].load(std::sync::atomic::Ordering::SeqCst)
    }

    const MUTE_ON_10: &str = "[[key]]\nindex = 10\nglyph = \"f075f\"\n[key.source]\ntype = \"command\"\n\
                              command = \"live/mute-watch.sh\"\n[key.states.on]\nbackground = \"error\"\n";

    fn state(s: &str) -> LiveFace {
        LiveFace { state: Some(s.into()), ..Default::default() }
    }

    #[test]
    fn only_a_state_keys_action_is_followed_up() {
        let (mut live, _, _) = fake_probes();
        live.reconcile(&config(&format!("{MUTE_ON_10}{CPU_ON_3}")), None);
        let now = Instant::now();
        assert!(live.after(10, now).is_some(), "the state key");
        assert!(live.after(3, now).is_none(), "a live key without states");
        assert!(live.after(5, now).is_none(), "a key that isn't live");
    }

    #[test]
    fn when_a_state_keys_action_finishes_its_source_is_asked_to_report() {
        let (mut live, _, asked) = fake_probes();
        live.reconcile(&config(MUTE_ON_10), None);
        let done = live.after(10, Instant::now()).unwrap();
        live.pump();
        assert_eq!(times_asked(&asked, 0), 0, "not while the action is still running");
        done();
        live.pump();
        assert_eq!(times_asked(&asked, 0), 1);
        live.pump();
        assert_eq!(times_asked(&asked, 0), 1, "once per finished action");
    }

    #[test]
    fn an_action_that_finishes_after_its_source_was_replaced_asks_nothing() {
        let (mut live, _, asked) = fake_probes();
        live.reconcile(&config(MUTE_ON_10), None);
        let done = live.after(10, Instant::now()).unwrap();
        live.reconcile(&config(&MUTE_ON_10.replace("mute-watch.sh", "mute-watch.sh input")), None);
        done();
        live.pump();
        assert_eq!((times_asked(&asked, 0), times_asked(&asked, 1)), (0, 0));
    }

    #[test]
    fn a_state_keys_answer_to_a_press_is_painted_at_once_whatever_its_cap() {
        let (mut live, started, _) = fake_probes();
        live.reconcile(&config(MUTE_ON_10), None);
        let t0 = Instant::now();
        started.borrow()[0].1.send(state("off"));
        live.pump_at(t0);
        live.painted(10, t0);
        // Without a press, a change this soon waits for the cap (4 fps: 250 ms).
        started.borrow()[0].1.send(state("on"));
        live.pump_at(t0);
        assert!(live.due(t0 + Duration::from_millis(10)).is_empty());
        // A press: the release repaint just now counts toward the cap, but the answer doesn't wait.
        let done = live.after(10, t0).unwrap();
        live.painted(10, t0 + Duration::from_millis(5));
        done();
        started.borrow()[0].1.send(state("off"));
        live.pump_at(t0 + Duration::from_millis(10));
        assert_eq!(live.due(t0 + Duration::from_millis(10)), vec![10]);
        assert_eq!(face_on(&live, 10), Some(state("off")), "the state the source reported, not a guess");
    }

    #[test]
    fn the_loop_looks_often_while_a_state_key_waits_for_its_answer_then_settles() {
        let (mut live, started, _) = fake_probes();
        live.reconcile(&config(MUTE_ON_10), None);
        let t0 = Instant::now();
        started.borrow()[0].1.send(state("off"));
        live.pump_at(t0);
        live.painted(10, t0);
        let tick = Duration::from_millis(100);
        assert_eq!(live.wait(t0, tick), tick);
        let done = live.after(10, t0).unwrap();
        assert_eq!(live.wait(t0, tick), URGENT_LOOK, "while the action runs");
        done();
        live.pump_at(t0 + Duration::from_millis(50));
        assert_eq!(live.wait(t0, tick), URGENT_LOOK, "just after it finished");
        live.pump_at(t0 + Duration::from_millis(50) + ANSWER_WINDOW + Duration::from_millis(1));
        assert_eq!(live.wait(t0, tick), tick, "a moment later");
    }

    #[test]
    fn an_action_that_never_finishes_stops_hurrying_the_loop() {
        let (mut live, _, _) = fake_probes();
        live.reconcile(&config(MUTE_ON_10), None);
        let t0 = Instant::now();
        let _done = live.after(10, t0).unwrap();
        live.pump_at(t0 + PRESS_LIMIT + Duration::from_millis(1));
        assert_eq!(live.wait(t0, Duration::from_millis(100)), Duration::from_millis(100));
    }

    #[test]
    fn changing_only_a_keys_states_does_not_restart_its_source() {
        let (mut live, started, _) = fake_probes();
        live.reconcile(&config(MUTE_ON_10), None);
        live.reconcile(&config(&MUTE_ON_10.replace("\"error\"", "\"accent\"")), None);
        assert_eq!(started.borrow().len(), 1);
        assert_eq!(
            live.running[&10].source.states.get(Some("on")).unwrap().background,
            Some(omadeck_core::live::state::Colour::Theme(omadeck_core::live::state::Role::Accent)),
            "the new look is used"
        );
    }
}
