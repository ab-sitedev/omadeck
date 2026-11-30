//! Run an action and be told when it has finished: a state key re-reads its state then (see
//! `docs/design/state-keys.md`). Fork feature.
//!
//! `run` starts most actions detached and returns at once; the process it started is reaped on
//! a helper thread. `run_then` leaves `done` where that `spawn` picks it up, so the helper
//! thread calls it when the process exits. Through `uwsm-app` that's the command itself:
//! `uwsm-app` ends by `exec`ing it in its own scope. An action that doesn't spawn anything, or
//! fails to start, is finished when `run` returns.

use std::cell::RefCell;

use anyhow::Result;

use crate::config::Action;

/// Called once an action has finished, whether it worked or not.
pub type Done = Box<dyn FnOnce() + Send>;

thread_local! {
    /// The `done` of the `run_then` in progress on this thread, until `spawn` takes it.
    static ON_EXIT: RefCell<Option<Done>> = const { RefCell::new(None) };
}

/// [`super::run`], calling `done` when the action has finished.
pub fn run_then(action: &Action, done: Done) -> Result<()> {
    with_done(done, || super::run(action))
}

/// Run `start`, handing `done` to the process it spawns, if it spawns one.
fn with_done(done: Done, start: impl FnOnce() -> Result<()>) -> Result<()> {
    ON_EXIT.with(|s| *s.borrow_mut() = Some(done));
    let res = start();
    // Nothing was started to wait for (or it couldn't be): it's finished now.
    if let Some(done) = take() {
        done();
    }
    res
}

/// For `spawn`, once its process has started: who to tell when it exits.
pub(super) fn take() -> Option<Done> {
    ON_EXIT.with(|s| s.borrow_mut().take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// A `done` that reports when it was called.
    fn done() -> (Done, mpsc::Receiver<Instant>) {
        let (tx, rx) = mpsc::channel();
        (Box::new(move || tx.send(Instant::now()).unwrap()), rx)
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn done_is_called_when_the_started_process_exits_not_when_run_returns() {
        let (d, rx) = done();
        let start = Instant::now();
        with_done(d, || super::super::spawn(sh("sleep 0.3"))).unwrap();
        assert!(start.elapsed() < Duration::from_millis(250), "it waited for the process");
        assert!(rx.try_recv().is_err(), "done before the process exited");
        let at = rx.recv_timeout(Duration::from_secs(5)).expect("done was never called");
        assert!(at.duration_since(start) >= Duration::from_millis(300), "done came before the process exited");
    }

    #[test]
    fn an_action_that_starts_nothing_is_done_at_once() {
        let (d, rx) = done();
        run_then(&Action::None, d).unwrap();
        rx.try_recv().expect("done straight away");
    }

    #[test]
    fn an_action_that_fails_is_still_done() {
        let (d, rx) = done();
        assert!(run_then(&Action::App { command: "omadeck-no-such-program-here".into() }, d).is_err());
        rx.try_recv().expect("done straight away, so the state is re-read anyway");
        let (d, rx) = done();
        assert!(with_done(d, || super::super::spawn(Command::new("/omadeck/no/such/program"))).is_err());
        rx.try_recv().expect("a process that can't start is done too");
    }

    #[test]
    fn a_spawn_outside_run_then_has_no_done() {
        let (d, rx) = done();
        run_then(&Action::None, d).unwrap();
        rx.try_recv().unwrap();
        assert!(take().is_none());
        super::super::spawn(Command::new("true")).unwrap();
        assert!(take().is_none());
    }
}
