//! The `command` source: a shell command whose stdout lines are key faces.
//!
//! - With an interval, the command prints and exits, and is run again `interval` after it
//!   started (never two runs at once; a run that's still going is left alone).
//! - Without one, it keeps running; if it exits it's restarted with backoff.
//!
//! Commands run with `sh -c` in the config directory, in their own process group, which is
//! killed when the key stops being live. Their stderr goes to the daemon's (the journal).
//!
//! A source can be asked to report now (a state key's action has finished, see
//! `docs/design/state-keys.md`): a long-running command gets a newline on its stdin, which is
//! a pipe kept open for that; an interval command is run at once, or straight after the run in
//! progress.
//!
//! The same supervisor runs other long-running programs whose output is read line by line
//! (`nvidia-smi` for the `gpu` source): see [`Spec`].

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omadeck_core::live::LiveFace;
use omadeck_core::paths;

use super::Sink;

const BACKOFF_FIRST: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// Longer lines are cut here: a runaway script shouldn't eat the daemon's memory.
const MAX_LINE: usize = 64 * 1024;
/// How long `omadeckd snapshot` waits for a command's first line.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(3);
/// A stopped command that's still around this long after SIGTERM gets SIGKILL.
const KILL_AFTER: Duration = Duration::from_secs(2);

/// A running command source. Dropping it stops the command.
pub struct Running {
    /// Dropped to stop the supervisor; a message asks an interval command to run now.
    stop: Option<mpsc::Sender<()>>,
    /// The process group of the run in progress.
    group: Arc<Mutex<Option<i32>>>,
    /// The stdin of a long-running command's run in progress, if it takes requests.
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    interval: Option<Duration>,
}

impl super::Source for Running {
    /// Ask for a fresh reading. Never blocks: a command that doesn't read its stdin, or whose
    /// pipe is full or closed, just doesn't get this one.
    fn refresh(&self) {
        match self.interval {
            Some(_) => {
                if let Some(stop) = &self.stop {
                    let _ = stop.send(());
                }
            }
            None => {
                if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
                    let _ = stdin.write(b"\n");
                }
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Wakes a supervisor that's waiting between runs …
        self.stop.take();
        // … and ends a run in progress (its stdout closes, so the reader returns).
        if let Some(g) = *self.group.lock().unwrap() {
            terminate(g);
        }
    }
}

impl Running {
    /// Stop at once with SIGKILL, for a one-off sample whose process is about to exit.
    fn kill_now(self) {
        if let Some(g) = *self.group.lock().unwrap() {
            kill_group(g, libc::SIGKILL);
        }
    }
}

/// Ask a command's process group to stop, and make sure it does: whatever is still in the
/// group `KILL_AFTER` later (a script that ignores SIGTERM) is killed. The wait happens on its
/// own thread, so stopping a source never holds up the deck.
fn terminate(group: i32) {
    kill_group(group, libc::SIGTERM);
    let reaper = move || {
        std::thread::sleep(KILL_AFTER);
        if group_alive(group) {
            log::warn!("a live command (process group {group}) ignored SIGTERM; killing it");
            kill_group(group, libc::SIGKILL);
        }
    };
    if std::thread::Builder::new().name("live-kill".into()).spawn(reaper).is_err() {
        kill_group(group, libc::SIGKILL);
    }
}

fn kill_group(group: i32, signal: i32) {
    // SAFETY: kill(2) with a negative pid signals that process group; it touches no memory.
    unsafe {
        libc::kill(-group, signal);
    }
}

/// Whether any process is left in the group (signal 0 only checks).
fn group_alive(group: i32) -> bool {
    // SAFETY: as in `kill_group`; signal 0 sends nothing.
    unsafe { libc::kill(-group, 0) == 0 }
}

/// How long to wait before the first run. An interval source whose last result (from an
/// earlier visit to the page) is still fresh waits out the rest of its interval.
pub fn first_wait(interval: Option<Duration>, last: Option<Instant>, now: Instant) -> Duration {
    match (interval, last) {
        (Some(i), Some(t)) => i.saturating_sub(now.saturating_duration_since(t)),
        _ => Duration::ZERO,
    }
}

/// Turns one line of a program's output into a face (`None`: nothing to show for it).
pub type Parse = Box<dyn FnMut(&str) -> Option<LiveFace> + Send>;

/// A program to supervise and how to read its output.
pub struct Spec {
    /// How log messages name it: "live command `…`", "nvidia-smi".
    pub name: String,
    /// The program and its arguments.
    pub argv: Vec<String>,
    pub parse: Parse,
    /// Whether a long-running run gets a pipe on stdin for requests to report now (a newline
    /// each); otherwise its stdin is `/dev/null`.
    pub requests: bool,
}

impl Spec {
    /// A command source: `sh -c command`, its lines read with the line protocol.
    pub fn shell(command: &str) -> Self {
        Self {
            name: format!("live command `{command}`"),
            argv: vec!["sh".into(), "-c".into(), command.into()],
            parse: Box::new(LiveFace::from_line),
            requests: true,
        }
    }
}

pub fn start(command: &str, interval: Option<Duration>, last: Option<Instant>, sink: Sink) -> Result<Running, String> {
    start_spec(Spec::shell(command), interval, last, sink)
}

/// Run `spec` the way a command source runs: re-run every `interval`, or kept running and
/// restarted with backoff.
pub fn start_spec(
    spec: Spec,
    interval: Option<Duration>,
    last: Option<Instant>,
    sink: Sink,
) -> Result<Running, String> {
    let (stop, stopped) = mpsc::channel::<()>();
    let group = Arc::new(Mutex::new(None));
    let stdin = Arc::new(Mutex::new(None));
    let sup = Supervisor {
        spec,
        interval,
        sink,
        stopped,
        group: group.clone(),
        stdin: stdin.clone(),
        logged: None,
        asked: false,
    };
    let wait = first_wait(interval, last, Instant::now());
    std::thread::Builder::new()
        .name("live-command".into())
        .spawn(move || sup.run(wait))
        .map_err(|e| format!("couldn't start a thread: {e}"))?;
    Ok(Running { stop: Some(stop), group, stdin, interval })
}

/// One face from `command` for `omadeckd snapshot`: its first line, if it prints one soon.
pub fn sample_once(index: u8, command: &str, interval: Option<Duration>) -> Option<LiveFace> {
    sample_spec(index, Spec::shell(command), interval)
}

/// The first face `spec` gives, if it gives one within a few seconds.
pub fn sample_spec(index: u8, spec: Spec, interval: Option<Duration>) -> Option<LiveFace> {
    let (tx, rx) = mpsc::channel();
    let running = start_spec(spec, interval, None, Sink { tx, id: 0, index }).ok()?;
    let face = rx.recv_timeout(SNAPSHOT_WAIT).ok().map(|m| m.face);
    running.kill_now();
    face
}

enum Run {
    Exited(ExitStatus),
    Failed(String),
    /// Nobody wants its faces any more.
    Unwanted,
}

struct Supervisor {
    spec: Spec,
    interval: Option<Duration>,
    sink: Sink,
    stopped: mpsc::Receiver<()>,
    group: Arc<Mutex<Option<i32>>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    /// The last problem logged, so a command failing every run is logged once.
    logged: Option<String>,
    /// An interval command was asked to run now while a run was in progress.
    asked: bool,
}

impl Supervisor {
    fn run(mut self, mut wait: Duration) {
        let mut backoff = BACKOFF_FIRST;
        loop {
            if !self.sleep(wait) {
                return;
            }
            let started = Instant::now();
            let problem = match self.run_once() {
                Run::Unwanted => return,
                _ if self.stop_requested() => return,
                Run::Exited(status) if status.success() => None,
                Run::Exited(status) => Some(format!("exited with {status}")),
                Run::Failed(e) => Some(e),
            };
            match self.interval {
                Some(interval) => {
                    self.note(problem);
                    wait = interval.saturating_sub(started.elapsed());
                }
                None => {
                    // A long-running command that ran a good while has earned a fresh start.
                    if started.elapsed() >= BACKOFF_MAX {
                        backoff = BACKOFF_FIRST;
                    }
                    self.note(Some(problem.unwrap_or_else(|| "exited".into())));
                    wait = backoff;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
        }
    }

    /// Wait `d`, or until asked to run now; false if the source was stopped meanwhile.
    fn sleep(&mut self, d: Duration) -> bool {
        if std::mem::take(&mut self.asked) {
            return !self.stop_requested();
        }
        match self.stopped.recv_timeout(d) {
            Err(RecvTimeoutError::Timeout) => true,
            Ok(()) => !self.stop_requested(),
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// Whether the source was stopped. Notes any request to run now that came meanwhile.
    fn stop_requested(&mut self) -> bool {
        loop {
            match self.stopped.try_recv() {
                Ok(()) => self.asked = true,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => return true,
            }
        }
    }

    /// Log a problem the first time it happens; clear it after a clean run.
    fn note(&mut self, problem: Option<String>) {
        if problem.is_some() && problem != self.logged {
            let restart = if self.interval.is_none() { "; restarting it" } else { "" };
            log::warn!(
                "key {}: {} {}{restart}",
                self.sink.index,
                self.spec.name,
                problem.as_deref().unwrap_or_default()
            );
        }
        self.logged = problem;
    }

    fn run_once(&mut self) -> Run {
        let (program, args) = self.spec.argv.split_first().expect("a Spec names a program");
        let requests = self.spec.requests && self.interval.is_none();
        let mut child = match Command::new(program)
            .args(args)
            .current_dir(paths::config_dir())
            .stdin(if requests { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .process_group(0)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return Run::Failed(format!("couldn't be started: {e}")),
        };
        let group = child.id() as i32;
        *self.group.lock().unwrap() = Some(group);
        if let Some(stdin) = child.stdin.take() {
            set_nonblocking(&stdin);
            *self.stdin.lock().unwrap() = Some(stdin);
        }
        // Stopped between the spawn and the line above: nobody else will end this run.
        if self.stop_requested() {
            terminate(group);
        }
        let mut out = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut unwanted = false;
        while let Some(line) = read_line(&mut out) {
            if let Some(face) = (self.spec.parse)(&line)
                && !self.sink.send(face)
            {
                unwanted = true;
                kill_group(group, libc::SIGKILL);
                break;
            }
        }
        // Closing stdin tells anything left reading it that nobody will ask again.
        *self.stdin.lock().unwrap() = None;
        let status = child.wait();
        *self.group.lock().unwrap() = None;
        match status {
            _ if unwanted => Run::Unwanted,
            Ok(s) => Run::Exited(s),
            Err(e) => Run::Failed(format!("couldn't be waited for: {e}")),
        }
    }
}

/// Writes to `stdin` fail at once instead of waiting when its pipe is full.
fn set_nonblocking(stdin: &ChildStdin) {
    let fd = stdin.as_raw_fd();
    // SAFETY: fcntl on a file descriptor this process owns; no memory is passed.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

/// The next line, without its newline, cut to `MAX_LINE` bytes. `None` at the end.
fn read_line(r: &mut impl BufRead) -> Option<String> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut buf).ok()?;
    if n == 0 {
        return None;
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if n == MAX_LINE {
        // Skip the rest of an overlong line.
        let mut rest = Vec::new();
        loop {
            rest.clear();
            let m = r.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut rest).ok()?;
            if m == 0 || rest.last() == Some(&b'\n') {
                break;
            }
        }
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    use super::super::Msg;
    use super::*;

    fn sink() -> (Sink, mpsc::Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        (Sink { tx, id: 1, index: 5 }, rx)
    }

    fn next_text(rx: &mpsc::Receiver<Msg>) -> String {
        let m = rx.recv_timeout(Duration::from_secs(5)).expect("no face from the command");
        m.face.text.unwrap_or_default()
    }

    #[test]
    fn a_long_running_command_sends_each_line() {
        let (sink, rx) = sink();
        let _r = start("echo 1; echo '{\"text\": \"2\", \"progress\": 0.5}'; echo; echo 3; sleep 30", None, None, sink)
            .unwrap();
        assert_eq!([next_text(&rx), next_text(&rx), next_text(&rx)], ["1", "2", "3"]);
    }

    #[test]
    fn a_spec_reads_its_lines_with_its_own_parser() {
        let (sink, rx) = sink();
        let spec = Spec {
            name: "test".into(),
            argv: vec!["sh".into(), "-c".into(), "echo skip; echo 7; sleep 30".into()],
            parse: Box::new(|l| {
                l.parse::<u8>().ok().map(|n| LiveFace { text: Some(format!("#{n}")), ..Default::default() })
            }),
            requests: false,
        };
        let _r = start_spec(spec, None, None, sink).unwrap();
        assert_eq!(next_text(&rx), "#7", "the line the parser skipped shouldn't be a face");
    }

    #[test]
    fn an_interval_command_is_run_again() {
        let (sink, rx) = sink();
        let _r = start("echo tick", Some(Duration::from_millis(100)), None, sink).unwrap();
        let start = Instant::now();
        for _ in 0..3 {
            assert_eq!(next_text(&rx), "tick");
        }
        assert!(start.elapsed() >= Duration::from_millis(200), "runs came faster than the interval");
    }

    #[test]
    fn a_long_running_command_that_exits_is_restarted() {
        let (sink, rx) = sink();
        let _r = start("echo once", None, None, sink).unwrap();
        assert_eq!(next_text(&rx), "once");
        assert_eq!(next_text(&rx), "once", "not restarted after its backoff");
    }

    #[test]
    fn a_fresh_result_is_not_fetched_again_on_page_entry() {
        let now = Instant::now();
        let minute = Duration::from_secs(60);
        assert_eq!(first_wait(Some(minute), Some(now - Duration::from_secs(20)), now), Duration::from_secs(40));
        assert_eq!(first_wait(Some(minute), Some(now - Duration::from_secs(90)), now), Duration::ZERO);
        assert_eq!(first_wait(Some(minute), None, now), Duration::ZERO);
        assert_eq!(first_wait(None, Some(now), now), Duration::ZERO, "long-running commands always start");
    }

    #[test]
    fn stopping_a_command_kills_its_whole_process_group() {
        let (sink, rx) = sink();
        let r = start("sleep 30 & echo $!; wait", None, None, sink).unwrap();
        let pid: u32 = next_text(&rx).parse().expect("the sleep's pid");
        assert!(alive(pid), "the sleep should be running");
        drop(r);
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(pid) {
            assert!(Instant::now() < deadline, "the command's child outlived the source");
            std::thread::yield_now();
        }
        // The supervisor is gone too, and with it the only sender.
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_source_waiting_between_runs_stops_at_once() {
        let (sink, rx) = sink();
        let r = start("echo hi", Some(Duration::from_secs(3600)), None, sink).unwrap();
        assert_eq!(next_text(&rx), "hi");
        drop(r);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_command_that_ignores_sigterm_is_killed() {
        let (sink, rx) = sink();
        let r = start("trap '' TERM; echo $$; sleep 30", None, None, sink).unwrap();
        let pid: u32 = next_text(&rx).parse().expect("the shell's pid");
        let stopped = Instant::now();
        drop(r);
        let deadline = stopped + KILL_AFTER + Duration::from_secs(5);
        while alive(pid) {
            assert!(Instant::now() < deadline, "the command outlived SIGKILL");
            std::thread::yield_now();
        }
        assert!(stopped.elapsed() >= KILL_AFTER, "it was meant to shrug off SIGTERM");
        // Its supervisor got out too, rather than waiting on the sleep.
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
    }

    /// Running, not a zombie awaiting its parent.
    fn alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| !rest.starts_with('Z')))
            .unwrap_or(false)
    }

    #[test]
    fn an_overlong_line_is_cut_and_the_next_line_still_read() {
        let mut input = vec![b'x'; MAX_LINE * 2 + 10];
        input.extend_from_slice(b"\nnext\n");
        let mut r = BufReader::new(&input[..]);
        assert_eq!(read_line(&mut r).map(|l| l.len()), Some(MAX_LINE));
        assert_eq!(read_line(&mut r).as_deref(), Some("next"));
        assert_eq!(read_line(&mut r), None);
    }

    use super::super::Source;

    #[test]
    fn a_long_running_command_is_asked_to_report_with_a_line_on_stdin() {
        let (sink, rx) = sink();
        let r = start("echo start; while read -r _; do echo asked; done", None, None, sink).unwrap();
        assert_eq!(next_text(&rx), "start");
        r.refresh();
        assert_eq!(next_text(&rx), "asked");
        r.refresh();
        assert_eq!(next_text(&rx), "asked");
    }

    #[test]
    fn asking_a_command_that_never_reads_its_stdin_does_not_block() {
        let (sink, rx) = sink();
        let r = start("echo up; sleep 30", None, None, sink).unwrap();
        assert_eq!(next_text(&rx), "up");
        let t0 = Instant::now();
        // Far more than a pipe holds (64 KiB).
        for _ in 0..200_000 {
            r.refresh();
        }
        assert!(t0.elapsed() < Duration::from_secs(2), "asking blocked ({:?})", t0.elapsed());
    }

    #[test]
    fn an_interval_command_asked_to_report_runs_at_once() {
        let (sink, rx) = sink();
        let r = start("echo run", Some(Duration::from_secs(600)), None, sink).unwrap();
        assert_eq!(next_text(&rx), "run");
        r.refresh();
        assert_eq!(next_text(&rx), "run", "not 10 minutes later");
    }

    #[test]
    fn an_interval_command_asked_during_a_run_runs_again_when_it_ends() {
        let (sink, rx) = sink();
        let r = start("echo run; sleep 0.3", Some(Duration::from_secs(600)), None, sink).unwrap();
        assert_eq!(next_text(&rx), "run");
        r.refresh();
        r.refresh();
        assert_eq!(next_text(&rx), "run");
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err(), "two requests during a run are one rerun");
    }

    #[test]
    fn an_interval_command_gets_no_requests_on_stdin() {
        let (sink, rx) = sink();
        let _r = start("if read -r _; then echo got; else echo eof; fi", Some(Duration::from_secs(600)), None, sink)
            .unwrap();
        assert_eq!(next_text(&rx), "eof");
    }
}
