//! Renders every live display style (with made-up history, warn/crit levels and the pressed
//! look) to a PNG with this machine's font and Omarchy theme, for checking how keys look
//! without a deck:
//!
//! ```bash
//! cargo run -p omadeckd --example key-art -- out.png [SIZE]
//! ```

use std::time::{Duration, Instant};

use omadeck_core::art::{History, KeyArt, LiveView};
use omadeck_core::live::{LiveFace, LiveSource};
use omadeck_core::{Config, Renderer};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = args.next().unwrap_or_else(|| "key-art.png".into());
    let size: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(144);
    let cfg = Config::parse(&format!("[style]\nfollow_theme = true\n{}", include_str!("key-art.toml")))?;
    let mut r = Renderer::new(&cfg.style);
    let mut art = KeyArt::new();
    art.load_theme();

    // A minute of something busy: a slow wave with a spike and a gap where the page was away.
    let t0 = Instant::now();
    let mut h = History::new(72, Some(Duration::from_secs(1)));
    for n in 0..72u64 {
        if (40..48).contains(&n) {
            continue;
        }
        let v = 0.45 + 0.3 * (n as f32 / 7.0).sin() + if n > 60 { 0.35 } else { 0.0 };
        h.push(t0 + Duration::from_secs(n), v);
    }
    let last = h.columns().last().flatten().unwrap_or(0.0);

    let (cols, gap) = (5u32, size / 8);
    let n = cfg.keys.iter().count() as u32;
    let rows = n.div_ceil(cols);
    let mut canvas = image::RgbaImage::from_pixel(
        cols * (size + gap) + gap,
        rows * (size + gap) + gap,
        image::Rgba([10, 10, 12, 255]),
    );
    for (slot, key) in cfg.keys.iter().enumerate() {
        let source = LiveSource::of(key).and_then(Result::ok);
        let p = key.extra.get("progress").and_then(|v| v.as_float()).map_or(last, |v| v as f32);
        let face = LiveFace { text: Some(key.label.clone()), progress: Some(p), ..Default::default() };
        let pressed = key.extra.get("pressed").and_then(|v| v.as_bool()).unwrap_or(false);
        let view = source.as_ref().map(|s| LiveView { face: &face, source: s, history: Some(&h) });
        let img = art.render(&mut r, Some(key), view, &cfg.style, size, pressed);
        let (row, col) = (slot as u32 / cols, slot as u32 % cols);
        image::imageops::overlay(
            &mut canvas,
            &img,
            (gap + col * (size + gap)) as i64,
            (gap + row * (size + gap)) as i64,
        );
    }
    canvas.save(&out)?;
    println!("wrote {out}");
    Ok(())
}
