//! A thread that samples something on a fixed interval (CPU, memory, the clock) and sends
//! each face to its key. It stops as soon as its `Ticker` is dropped.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use omadeck_core::live::LiveFace;

use super::Sink;

/// A source that samples on its own schedule: asking it to report now changes nothing.
impl super::Source for Ticker {}

pub struct Ticker {
    /// Dropping this wakes the thread, which then exits.
    _stop: mpsc::Sender<()>,
}

/// Call `tick` after `first`, then every `every`, sending each face it returns. `None` means
/// nothing new this time.
pub fn spawn(
    name: &str,
    first: Duration,
    every: Duration,
    mut tick: impl FnMut() -> Option<LiveFace> + Send + 'static,
    sink: Sink,
) -> std::io::Result<Ticker> {
    spawn_paced(name, first, move || (tick(), every), sink)
}

/// Like [`spawn`], with `tick` also saying how long to wait before the next call (the clock
/// waits for the next minute).
pub fn spawn_paced(
    name: &str,
    first: Duration,
    mut tick: impl FnMut() -> (Option<LiveFace>, Duration) + Send + 'static,
    sink: Sink,
) -> std::io::Result<Ticker> {
    let (stop, stopped) = mpsc::channel::<()>();
    std::thread::Builder::new().name(name.into()).spawn(move || {
        let mut wait = first;
        // A message or a dropped `Ticker` both mean stop.
        while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(wait) {
            let (face, next) = tick();
            wait = next;
            if let Some(face) = face
                && !sink.send(face)
            {
                break;
            }
        }
    })?;
    Ok(Ticker { _stop: stop })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sink() -> (Sink, mpsc::Receiver<super::super::Msg>) {
        let (tx, rx) = mpsc::channel();
        (Sink { tx, id: 1, index: 7 }, rx)
    }

    #[test]
    fn a_ticker_sends_what_it_samples() {
        let (sink, rx) = sink();
        let mut n = 0;
        let _t = spawn(
            "test-ticker",
            Duration::ZERO,
            Duration::from_millis(1),
            move || {
                n += 1;
                Some(LiveFace { text: Some(n.to_string()), ..Default::default() })
            },
            sink,
        )
        .unwrap();
        let got: Vec<_> =
            (0..3).map(|_| rx.recv_timeout(Duration::from_secs(5)).expect("no face").face.text.unwrap()).collect();
        assert_eq!(got, ["1", "2", "3"]);
    }

    #[test]
    fn a_ticker_stops_when_its_handle_is_dropped() {
        let (sink, rx) = sink();
        let t = spawn("test-ticker", Duration::from_secs(3600), Duration::from_secs(3600), || None, sink).unwrap();
        let start = Instant::now();
        drop(t);
        // The thread held the only sender: once it exits, the channel disconnects.
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).err(), Some(RecvTimeoutError::Disconnected));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
