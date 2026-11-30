//! `omadeckd snapshot` from the running daemon: it draws the page it's showing from its own
//! state (live values, history, the GIF frame of the moment), so the PNG matches the deck. A
//! snapshot taken without the daemon samples each live key once instead. See
//! `docs/design/key-art.md`, rule 11.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::RgbaImage;
use omadeck_core::DeckInfo;
use omadeck_core::ipc::{Command, Event};

/// Key size in a snapshot, and the gap around keys.
pub const KEY_PX: u32 = 144;
const GAP_PX: u32 = 18;

/// How long to wait for the daemon's picture before drawing one without it.
const DAEMON_TIMEOUT: Duration = Duration::from_secs(2);

/// The deck's keys laid out on a dark canvas, as `snapshot` draws them.
pub fn compose(info: &DeckInfo, mut key: impl FnMut(u8) -> RgbaImage) -> RgbaImage {
    let (size, gap) = (KEY_PX, GAP_PX);
    let (w, h) = (info.cols as u32 * (size + gap) + gap, info.rows as u32 * (size + gap) + gap);
    let mut canvas = RgbaImage::from_pixel(w, h, image::Rgba([10, 10, 12, 255]));
    for i in 0..info.key_count() {
        let (r, c) = (i as u32 / info.cols as u32, i as u32 % info.cols as u32);
        let face = key(i);
        image::imageops::overlay(&mut canvas, &face, (gap + c * (size + gap)) as i64, (gap + r * (size + gap)) as i64);
    }
    canvas
}

/// Ask the daemon listening on `socket` to draw `page` to `out`. False (and nothing written)
/// if no daemon answers, it has no deck, it's showing another page, or it's too old to know
/// the command.
pub fn from_daemon(socket: &Path, out: &Path, page: Option<&str>) -> bool {
    from_daemon_within(socket, out, page, DAEMON_TIMEOUT)
}

fn from_daemon_within(socket: &Path, out: &Path, page: Option<&str>, timeout: Duration) -> bool {
    let Ok(stream) = UnixStream::connect(socket) else { return false };
    let deadline = Instant::now() + timeout;
    let _ = stream.set_read_timeout(Some(timeout));
    // The daemon greets a client with its deck status and the page it shows.
    let (mut deck, mut shown) = (false, None);
    let mut lines = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return false,
    })
    .lines();
    for _ in 0..2 {
        match lines.next().and_then(Result::ok).and_then(|l| serde_json::from_str::<Event>(&l).ok()) {
            Some(Event::Connected { .. }) => deck = true,
            Some(Event::PageChanged { page }) => shown = Some(page),
            Some(_) => {}
            None => return false,
        }
    }
    if !deck || shown.as_ref().map(Option::as_deref) != Some(page) {
        return false;
    }
    let Some(tmp) = temp_beside(out) else { return false };
    let cmd = Command::Snapshot { path: tmp.to_string_lossy().into_owned(), page: page.map(str::to_string) };
    let line = serde_json::to_string(&cmd).expect("command serializes") + "\n";
    if (&stream).write_all(line.as_bytes()).is_err() {
        return false;
    }
    while Instant::now() < deadline {
        if tmp.exists() {
            return std::fs::rename(&tmp, out).is_ok();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// An absolute path next to `out` for the daemon to write to.
fn temp_beside(out: &Path) -> Option<PathBuf> {
    let out = std::path::absolute(out).ok()?;
    let name = out.file_name()?.to_string_lossy().into_owned();
    Some(out.with_file_name(format!(".{name}.omadeck-{}.png", std::process::id())))
}

/// In the daemon: save `img` to `path` off the deck's thread, appearing there only when it's
/// complete. Only an absolute `.png` path is written.
pub fn save(img: RgbaImage, path: &str) {
    let path = PathBuf::from(path);
    if !path.is_absolute() || path.extension().is_none_or(|e| e != "png") {
        log::warn!("snapshot: not writing to {}: want an absolute .png path", path.display());
        return;
    }
    let _ = std::thread::Builder::new().name("snapshot".into()).spawn(move || {
        let part = path.with_extension("png.part");
        let res = image::DynamicImage::ImageRgba8(img)
            .save_with_format(&part, image::ImageFormat::Png)
            .map_err(anyhow::Error::from)
            .and_then(|_| Ok(std::fs::rename(&part, &path)?));
        if let Err(e) = res {
            let _ = std::fs::remove_file(&part);
            log::warn!("snapshot: couldn't write {}: {e:#}", path.display());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn socket(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("omadeck-test-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn deck() -> DeckInfo {
        DeckInfo::fallback()
    }

    /// A pretend daemon that greets with `hello` and, if asked for a snapshot, writes one.
    fn daemon(sock: &Path, hello: Vec<Event>, answers: bool) -> std::thread::JoinHandle<Option<Command>> {
        let listener = UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().ok()?;
            for ev in hello {
                s.write_all(ev.to_line().as_bytes()).ok()?;
            }
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let line = BufReader::new(s).lines().next()?.ok()?;
            let cmd: Command = serde_json::from_str(&line).ok()?;
            if answers && let Command::Snapshot { path, .. } = &cmd {
                std::fs::write(path, b"png").unwrap();
            }
            Some(cmd)
        })
    }

    #[test]
    fn the_running_daemon_draws_the_page_it_shows() {
        let sock = socket("shot-ok");
        let out = std::env::temp_dir().join(format!("omadeck-test-{}-shot-ok.png", std::process::id()));
        let hello = vec![Event::Connected { deck: deck() }, Event::PageChanged { page: Some("Stats".into()) }];
        let d = daemon(&sock, hello, true);
        assert!(from_daemon(&sock, &out, Some("Stats")));
        let cmd = d.join().unwrap();
        let written = std::fs::read(&out).ok();
        let _ = std::fs::remove_file(&out);
        assert_eq!(written.as_deref(), Some(&b"png"[..]));
        match cmd {
            Some(Command::Snapshot { path, page }) => {
                assert!(Path::new(&path).is_absolute(), "{path}");
                assert_eq!(page.as_deref(), Some("Stats"));
            }
            other => panic!("asked {other:?}"),
        }
    }

    #[test]
    fn a_daemon_showing_another_page_or_without_a_deck_is_not_asked() {
        let out = std::env::temp_dir().join(format!("omadeck-test-{}-shot-no.png", std::process::id()));
        for (n, hello) in [
            vec![Event::Connected { deck: deck() }, Event::PageChanged { page: None }],
            vec![Event::Disconnected, Event::PageChanged { page: Some("Stats".into()) }],
        ]
        .into_iter()
        .enumerate()
        {
            let sock = socket(&format!("shot-no-{n}"));
            let d = daemon(&sock, hello, true);
            assert!(!from_daemon(&sock, &out, Some("Stats")));
            assert_eq!(d.join().unwrap(), None, "nothing was asked");
            assert!(!out.exists());
        }
    }

    #[test]
    fn without_a_daemon_or_an_answer_the_snapshot_is_drawn_here() {
        let out = std::env::temp_dir().join(format!("omadeck-test-{}-shot-none.png", std::process::id()));
        assert!(!from_daemon(&socket("shot-nobody"), &out, None));
        // An older daemon ignores the command it doesn't know.
        let sock = socket("shot-old");
        let d = daemon(&sock, vec![Event::Connected { deck: deck() }, Event::PageChanged { page: None }], false);
        let start = Instant::now();
        let timeout = Duration::from_millis(300);
        assert!(!from_daemon_within(&sock, &out, None, timeout));
        assert!(start.elapsed() < timeout + Duration::from_millis(500), "gave up in time");
        d.join().unwrap();
        assert!(!out.exists());
    }

    #[test]
    fn a_snapshot_lays_the_keys_out_like_the_deck() {
        let info = deck();
        let img = compose(&info, |i| RgbaImage::from_pixel(KEY_PX, KEY_PX, image::Rgba([i, 0, 0, 255])));
        assert_eq!(img.dimensions(), (5 * (KEY_PX + GAP_PX) + GAP_PX, 3 * (KEY_PX + GAP_PX) + GAP_PX));
        let at = |row: u32, col: u32| {
            img.get_pixel(GAP_PX + col * (KEY_PX + GAP_PX) + 1, GAP_PX + row * (KEY_PX + GAP_PX) + 1)[0]
        };
        assert_eq!((at(0, 0), at(0, 4), at(1, 0), at(2, 4)), (0, 4, 5, 14));
    }
}
