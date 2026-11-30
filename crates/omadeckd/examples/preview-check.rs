//! Checks that the configurator's live previews match the deck (`docs/design/live-editor.md`,
//! rule 8): watches the faces of the page the running daemon shows, as the app does, asks the
//! daemon for a snapshot of that page, and draws every key from the faces it was sent, the way
//! the app's previews do (`KeyFace::fits` → `feed::view` → `KeyArt::render`). Then compares
//! each key with the snapshot, pixel by pixel, after laying it out as the snapshot is.
//!
//! ```bash
//! cargo run -p omadeckd --example preview-check -- [PAGE] [OUT_DIR]
//! ```
//!
//! Faces change while it runs (a CPU key every second), so it tries up to five times and
//! reports the round where the most keys matched. With OUT_DIR it also writes the snapshot and
//! the previews laid out the same way.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use image::RgbaImage;
use omadeck_core::art::KeyArt;
use omadeck_core::ipc::{Command, Event};
use omadeck_core::live::feed::{self, KeyFace};
use omadeck_core::{Config, DeckInfo, Renderer, device, paths};

/// As `omadeckd snapshot` lays keys out (`shot.rs`).
const KEY_PX: u32 = 144;
const GAP_PX: u32 = 18;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let page = args.next().filter(|p| p != "Home" && !p.is_empty());
    let out_dir = args.next().map(PathBuf::from);
    let info = device::detect().into_iter().next().unwrap_or_else(DeckInfo::fallback);
    let cfg = Config::load()?;
    let mut best: Option<(usize, Vec<String>)> = None;
    for round in 1..=5 {
        let (matched, lines) = round_once(&cfg, &info, page.as_deref(), out_dir.as_ref())?;
        println!("round {round}: {matched}/{} keys identical", info.key_count());
        if best.as_ref().is_none_or(|(m, _)| matched > *m) {
            best = Some((matched, lines));
        }
        if matched == info.key_count() as usize {
            break;
        }
    }
    for l in best.map(|(_, l)| l).unwrap_or_default() {
        println!("  {l}");
    }
    Ok(())
}

fn round_once(
    cfg: &Config,
    info: &DeckInfo,
    page: Option<&str>,
    out_dir: Option<&PathBuf>,
) -> anyhow::Result<(usize, Vec<String>)> {
    let stream = UnixStream::connect(paths::socket_path()?)?;
    let mut w = stream.try_clone()?;
    let send = |w: &mut UnixStream, c: &Command| w.write_all((serde_json::to_string(c).unwrap() + "\n").as_bytes());
    send(&mut w, &Command::WatchFaces { page: page.map(str::to_string) })?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    let mut lines = BufReader::new(stream);
    let mut faces: HashMap<u8, KeyFace> = HashMap::new();
    let mut read_for = |faces: &mut HashMap<u8, KeyFace>, d: Duration| {
        let end = Instant::now() + d;
        let mut line = String::new();
        while Instant::now() < end {
            line.clear();
            if lines.read_line(&mut line).is_ok()
                && let Ok(Event::KeyFace(f)) = serde_json::from_str::<Event>(&line)
            {
                faces.insert(f.index, *f);
            }
        }
    };
    read_for(&mut faces, Duration::from_millis(1500));
    let shot = std::env::temp_dir().join(format!("omadeck-preview-check-{}.png", std::process::id()));
    let _ = std::fs::remove_file(&shot);
    send(&mut w, &Command::Snapshot { path: shot.to_string_lossy().into(), page: page.map(str::to_string) })?;
    // Anything sent just before the snapshot was drawn (the feed may be up to 250 ms behind).
    read_for(&mut faces, Duration::from_millis(400));
    let deadline = Instant::now() + Duration::from_secs(3);
    while !shot.exists() {
        anyhow::ensure!(Instant::now() < deadline, "the daemon drew no snapshot: is it showing that page?");
        std::thread::sleep(Duration::from_millis(20));
    }
    let snap = image::open(&shot)?.to_rgba8();
    let _ = std::fs::remove_file(&shot);

    let keys = cfg.page(page).ok_or_else(|| anyhow::anyhow!("no such page"))?;
    let mut r = Renderer::new(&cfg.style);
    let mut art = KeyArt::decoding_here();
    art.load_theme();
    let mut canvas = RgbaImage::from_pixel(snap.width(), snap.height(), image::Rgba([10, 10, 12, 255]));
    let (mut matched, mut report) = (0, Vec::new());
    for i in 0..info.key_count() {
        let key = keys.get(i);
        // What the app's `Previews::render` does.
        let fit = key.zip(faces.get(&i)).and_then(|(k, f)| Some((f, f.fits(k)?)));
        let preview = match &fit {
            Some((f, source)) => {
                let h = f.history.as_ref().map(feed::Columns::history);
                art.render(&mut r, key, Some(feed::view(&f.face, source, h.as_ref())), &cfg.style, KEY_PX, false)
            }
            None => r.render(key, &cfg.style, KEY_PX, false),
        };
        let (x, y) = (
            GAP_PX + (i as u32 % info.cols as u32) * (KEY_PX + GAP_PX),
            GAP_PX + (i as u32 / info.cols as u32) * (KEY_PX + GAP_PX),
        );
        let deck = image::imageops::crop_imm(&snap, x, y, KEY_PX, KEY_PX).to_image();
        // Laid on the dark canvas exactly as `snapshot` lays out the deck's keys: a key's few
        // not-quite-opaque pixels (alpha 254 from glyph blending) are flattened the same way.
        image::imageops::overlay(&mut canvas, &preview, x as i64, y as i64);
        let preview = image::imageops::crop_imm(&canvas, x, y, KEY_PX, KEY_PX).to_image();
        let diffs: Vec<(u32, u32)> = deck
            .enumerate_pixels()
            .filter(|(x, y, p)| preview.get_pixel(*x, *y) != *p)
            .map(|(x, y, _)| (x, y))
            .collect();
        let differ = diffs.len();
        if std::env::var_os("PREVIEW_CHECK_DUMP").is_some() {
            for (x, y) in diffs.iter().take(6) {
                eprintln!(
                    "key {i} ({x},{y}): deck {:?} preview {:?}",
                    deck.get_pixel(*x, *y).0,
                    preview.get_pixel(*x, *y).0
                );
            }
        }
        let bbox = diffs
            .iter()
            .fold((u32::MAX, u32::MAX, 0, 0), |(a, b, c, d), (x, y)| (a.min(*x), b.min(*y), c.max(*x), d.max(*y)));
        if differ == 0 {
            matched += 1;
        }
        let what = match &fit {
            Some((f, _)) => format!("live {:?}", f.face.text.as_deref().unwrap_or("")),
            None => "static".into(),
        };
        report.push(format!(
            "key {i:>2} ({what}): {}",
            if differ == 0 {
                "identical".into()
            } else {
                format!("{differ} pixels differ, within x {}–{}, y {}–{}", bbox.0, bbox.2, bbox.1, bbox.3)
            }
        ));
    }
    if let Some(dir) = out_dir {
        std::fs::create_dir_all(dir)?;
        snap.save(dir.join("snapshot.png"))?;
        canvas.save(dir.join("previews.png"))?;
    }
    Ok((matched, report))
}
