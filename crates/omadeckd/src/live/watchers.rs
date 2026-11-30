//! Tests of the state watchers and actions shipped in `examples/live/`, watchers run the way a
//! command source runs them, against stand-ins for `pactl`, `hyprctl`, `omarchy-osd`,
//! `omarchy-audio-output-volume` and `omarchy-audio-output-sink` (small `sh` scripts reading
//! and writing files this test owns). Nothing here touches the real sound or screen.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::{Msg, Sink, Source, command};

/// A folder of stand-in programs and the files they answer from.
struct Stubs {
    dir: PathBuf,
}

const PACTL: &str = r#"#!/bin/sh
d=$OMADECK_STUBS
case $1 in
  get-default-sink) cat "$d/default" ;;
  get-sink-mute) echo "Mute: $(cat "$d/sink-$2")" ;;
  get-source-mute) echo "Mute: $(cat "$d/source-$2")" ;;
  get-sink-volume) echo "Volume: front-left: 14418 /  22% / -39.46 dB,   front-right: 14418 /  22% / -39.46 dB" ;;
  set-sink-mute)
    case $3 in 0 | no | false) v=no ;; *) v=yes ;; esac
    echo "$v" > "$d/sink-$2"
    echo "set-sink-mute $2 $3" >> "$d/calls"
    echo "Event 'change' on sink #57" >> "$d/events" ;;
  subscribe)
    while :; do
      if mv "$d/events" "$d/events.taken" 2>/dev/null; then cat "$d/events.taken"; fi
      sleep 0.02
    done ;;
esac
"#;

/// Prints `temperature`, and exits with `status` (an error, like hyprctl's, if it's not 0).
const HYPRCTL: &str = r#"#!/bin/sh
cat "$OMADECK_STUBS/temperature"
exit "$(cat "$OMADECK_STUBS/status")"
"#;

const OUTPUT_SINK: &str = "#!/bin/sh\ncat \"$OMADECK_STUBS/controlled\"\n";

/// Programs that only say they were run.
const CALLED: &str = "#!/bin/sh\necho \"${0##*/} $*\" >> \"$OMADECK_STUBS/calls\"\n";

impl Stubs {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("omadeck-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let s = Self { dir };
        for (prog, body) in [
            ("pactl", PACTL),
            ("hyprctl", HYPRCTL),
            ("omarchy-audio-output-sink", OUTPUT_SINK),
            ("omarchy-osd", CALLED),
            ("omarchy-audio-output-volume", CALLED),
        ] {
            s.set(&format!("bin/{prog}"), body);
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(s.dir.join("bin").join(prog), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        s.set("status", "0");
        s.set("calls", "");
        s
    }

    fn get(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap().trim().to_string()
    }

    /// Run `script` from `examples/live/` as a key's action does, and wait for it to finish.
    fn act(&self, script: &str) {
        let path = format!("{}:{}", self.dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let status = std::process::Command::new("bash")
            .arg(example(script))
            .env("OMADECK_STUBS", &self.dir)
            .env("PATH", path)
            .status()
            .unwrap();
        assert!(status.success(), "{script} failed: {status}");
    }

    fn set(&self, file: &str, text: &str) {
        let tmp = self.dir.join(format!("{file}.new"));
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(tmp, self.dir.join(file)).unwrap();
    }

    /// pactl subscribe prints this line.
    fn event(&self, line: &str) {
        self.set("events", &format!("{line}\n"));
    }

    /// Run `script ARGS` from `examples/live/` as a command source, with the stand-ins first on
    /// `PATH`.
    fn run(&self, script: &str, args: &str) -> (command::Running, mpsc::Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        let command = format!(
            "OMADECK_STUBS='{}' PATH='{}':\"$PATH\" bash '{}' {args}",
            self.dir.display(),
            self.dir.join("bin").display(),
            example(script).display()
        );
        let r = command::start(&command, None, None, Sink { tx, id: 1, index: 10 }).unwrap();
        (r, rx)
    }
}

impl Drop for Stubs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn example(script: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/live").join(script)
}

/// The next state the watcher reports.
fn next_state(rx: &mpsc::Receiver<Msg>) -> String {
    let m = rx.recv_timeout(Duration::from_secs(5)).expect("the watcher reported nothing");
    m.face.state.clone().unwrap_or_else(|| format!("no state in {:?}", m.face))
}

/// Nothing more within `d`.
fn quiet_for(rx: &mpsc::Receiver<Msg>, d: Duration) -> bool {
    rx.recv_timeout(d).is_err()
}

#[test]
fn the_night_light_watcher_says_on_below_6000_k() {
    let s = Stubs::new("night-on");
    s.set("temperature", "6000\n");
    let (_r, rx) = s.run("nightlight-watch.sh", "0.1");
    assert_eq!(next_state(&rx), "off", "6000 K is Omarchy's identity: off");
    s.set("temperature", "4000\n");
    assert_eq!(next_state(&rx), "on");
    s.set("temperature", "6500\n");
    assert_eq!(next_state(&rx), "off");
}

#[test]
fn the_night_light_watcher_reports_only_changes_unless_asked() {
    let s = Stubs::new("night-quiet");
    s.set("temperature", "4000\n");
    let (r, rx) = s.run("nightlight-watch.sh", "0.05");
    assert_eq!(next_state(&rx), "on");
    assert!(quiet_for(&rx, Duration::from_millis(300)), "several polls, no change, nothing said");
    r.refresh();
    assert_eq!(next_state(&rx), "on", "asked: it answers even though nothing changed");
}

#[test]
fn the_night_light_watcher_answers_a_request_at_once() {
    let s = Stubs::new("night-ask");
    s.set("temperature", "6000\n");
    let (r, rx) = s.run("nightlight-watch.sh", "60");
    assert_eq!(next_state(&rx), "off");
    s.set("temperature", "4000\n");
    let t0 = Instant::now();
    r.refresh();
    assert_eq!(next_state(&rx), "on");
    assert!(t0.elapsed() < Duration::from_secs(2), "it waited for its 60 s poll");
}

#[test]
fn the_night_light_watcher_reads_a_failed_query_as_off() {
    let s = Stubs::new("night-fail");
    s.set("temperature", "4000\n");
    let (_r, rx) = s.run("nightlight-watch.sh", "0.1");
    assert_eq!(next_state(&rx), "on");
    // hyprsunset not running: hyprctl's error has numbers in it (the socket's path).
    s.set("temperature", "Couldn't connect to /run/user/1000/hypr/x/.hyprsunset.sock. (3)\n");
    s.set("status", "3");
    assert_eq!(next_state(&rx), "off");
}

#[test]
fn the_night_light_watcher_still_polls_with_no_one_to_ask_it() {
    // An older omadeckd gives commands /dev/null for stdin.
    let s = Stubs::new("night-devnull");
    s.set("temperature", "6000\n");
    let (tx, rx) = mpsc::channel();
    let command = format!(
        "OMADECK_STUBS='{}' PATH='{}':\"$PATH\" bash '{}' 0.1 </dev/null",
        s.dir.display(),
        s.dir.join("bin").display(),
        example("nightlight-watch.sh").display()
    );
    let _r = command::start(&command, None, None, Sink { tx, id: 1, index: 10 }).unwrap();
    assert_eq!(next_state(&rx), "off");
    s.set("temperature", "4000\n");
    assert_eq!(next_state(&rx), "on");
    assert!(quiet_for(&rx, Duration::from_millis(300)), "it sleeps between looks instead of spinning");
}

fn audio(name: &str) -> Stubs {
    let s = Stubs::new(name);
    // The default output is a DSP sink in front of the speakers the volume keys control.
    s.set("default", "dsp\n");
    s.set("controlled", "speakers\n");
    s.set("sink-dsp", "no");
    s.set("sink-speakers", "no");
    s.set("source-@DEFAULT_SOURCE@", "no");
    s
}

#[test]
fn the_mute_watcher_follows_the_sink_omarchy_controls_by_its_events() {
    let s = audio("mute-events");
    let (_r, rx) = s.run("mute-watch.sh", "");
    assert_eq!(next_state(&rx), "off");
    s.set("sink-speakers", "yes");
    s.event("Event 'change' on sink #57");
    assert_eq!(next_state(&rx), "on");
    s.set("sink-speakers", "no");
    s.event("Event 'change' on sink #57");
    assert_eq!(next_state(&rx), "off");
}

#[test]
fn the_mute_watcher_counts_a_muted_default_sink_as_muted() {
    let s = audio("mute-default");
    let (_r, rx) = s.run("mute-watch.sh", "");
    assert_eq!(next_state(&rx), "off");
    s.set("sink-dsp", "yes");
    s.event("Event 'change' on sink #60");
    assert_eq!(next_state(&rx), "on");
}

#[test]
fn the_mute_watcher_ignores_events_that_are_not_about_sinks() {
    let s = audio("mute-noise");
    let (_r, rx) = s.run("mute-watch.sh", "");
    assert_eq!(next_state(&rx), "off");
    s.set("sink-speakers", "yes");
    s.event("Event 'change' on sink-input #12");
    assert!(quiet_for(&rx, Duration::from_millis(300)), "a stream's volume isn't the sink's mute");
    s.event("Event 'change' on server #-1");
    assert_eq!(next_state(&rx), "on", "a new default sink is looked at");
}

#[test]
fn the_mute_watcher_answers_a_request_even_without_a_change() {
    let s = audio("mute-ask");
    let (r, rx) = s.run("mute-watch.sh", "");
    assert_eq!(next_state(&rx), "off");
    r.refresh();
    assert_eq!(next_state(&rx), "off");
}

#[test]
fn the_microphone_watcher_follows_the_default_source() {
    let s = audio("mic");
    let (_r, rx) = s.run("mute-watch.sh", "input");
    assert_eq!(next_state(&rx), "off");
    s.set("sink-speakers", "yes");
    s.event("Event 'change' on sink #57");
    assert!(quiet_for(&rx, Duration::from_millis(300)), "the speakers aren't the microphone");
    s.set("source-@DEFAULT_SOURCE@", "yes");
    s.event("Event 'change' on source #58");
    assert_eq!(next_state(&rx), "on");
}

#[test]
fn the_mute_watcher_says_unknown_when_it_cannot_tell() {
    let s = audio("mute-unknown");
    s.set("default", "");
    s.set("controlled", "");
    let (_r, rx) = s.run("mute-watch.sh", "");
    assert_eq!(next_state(&rx), "unknown");
}

#[test]
fn the_mute_action_unmutes_both_sinks_when_either_is_muted() {
    let s = audio("act-unmute");
    s.set("sink-dsp", "yes");
    s.act("mute-toggle.sh");
    assert_eq!((s.get("sink-dsp"), s.get("sink-speakers")), ("no".into(), "no".into()));
    assert!(!s.get("calls").contains("omarchy-audio-output-volume"), "Omarchy's toggle would mute the speakers");
    assert!(s.get("calls").contains("omarchy-osd -i volume-high -p 22"), "{}", s.get("calls"));
}

#[test]
fn the_mute_action_mutes_the_omarchy_way_when_nothing_is_muted() {
    let s = audio("act-mute");
    s.act("mute-toggle.sh");
    assert_eq!(s.get("calls"), "omarchy-audio-output-volume mute-toggle");
}

#[test]
fn a_key_muted_by_its_default_sink_is_unmuted_by_a_press() {
    let s = audio("act-key");
    let (_r, rx) = s.run("mute-watch.sh", "");
    assert_eq!(next_state(&rx), "off");
    // Muted elsewhere, on the default (DSP) sink the volume keys don't control.
    s.set("sink-dsp", "yes");
    s.event("Event 'change' on sink #60");
    assert_eq!(next_state(&rx), "on");
    s.act("mute-toggle.sh");
    assert_eq!(next_state(&rx), "off");
}
