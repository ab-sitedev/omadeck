//! Measures what a key write costs on the attached deck: render, encode (`set_button_image`,
//! which converts to the deck's JPEG/BMP), and the HID write (`flush`), plus how many key
//! writes per second the deck sustains. The numbers set the animation limits in
//! `docs/design/key-art.md`.
//!
//! The daemon owns the deck, so stop it first:
//!
//! ```bash
//! systemctl --user stop omadeckd
//! cargo run --release -p omadeckd --example frame-budget
//! systemctl --user start omadeckd
//! ```
//!
//! Without a deck only the render timings are printed.

use std::time::{Duration, Instant};

use elgato_streamdeck::images::convert_image;
use image::DynamicImage;
use omadeck_core::art::{KeyArt, LiveView};
use omadeck_core::config::Style;
use omadeck_core::device::{self, StreamDeck};
use omadeck_core::live::{LiveFace, LiveSource};
use omadeck_core::{Config, Renderer};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let style = Style { follow_theme: true, ..Default::default() };
    let mut r = Renderer::new(&style);
    let mut art = KeyArt::new();
    let cfg = Config::parse(
        "[[key]]\nindex = 0\nlabel = \"CPU\"\n[key.source]\ntype = \"cpu\"\ncaption = \"CPU\"\n\
         [[key]]\nindex = 1\nlabel = \"Terminal\"\nglyph = \"f489\"\n",
    )?;
    let live_key = cfg.keys.get(0).unwrap().clone();
    let static_key = cfg.keys.get(1).unwrap().clone();
    let source = LiveSource::of(&live_key).unwrap()?;

    let hid = device::new_hidapi()?;
    let found = device::list_devices(&hid).into_iter().find(|(k, _)| k.is_visual());
    let size = found.as_ref().map_or(72, |(k, s)| omadeck_core::DeckInfo::new(*k, s).key_size);
    println!("key size {size} px");

    let face = |n: usize| LiveFace {
        text: Some(format!("{}%", n % 100)),
        progress: Some((n % 100) as f32 / 100.0),
        ..Default::default()
    };
    report("render: static key (glyph + label)", 300, |_| {
        r.render(Some(&static_key), &style, size, false);
    });
    report("render: live key (glyph + value + caption + bar)", 300, |n| {
        art.render(&mut r, Some(&live_key), Some(LiveView::new(&face(n), &source)), &style, size, false);
    });
    report("render: live key, pressed", 300, |n| {
        art.render(&mut r, Some(&live_key), Some(LiveView::new(&face(n), &source)), &style, size, true);
    });

    let Some((kind, serial)) = found else {
        println!("no deck attached: skipping the encode and HID measurements");
        return Ok(());
    };
    let dev = StreamDeck::connect(&hid, kind, &serial)
        .map_err(|e| anyhow::anyhow!("can't open the deck ({e}); is omadeckd still running?"))?;
    let keys = kind.key_count();
    println!("deck: {} ({keys} keys)", device::model_name(kind));

    // Realistic faces (what the daemon sends) and a worst case for JPEG: noise.
    let faces: Vec<DynamicImage> = (0..100)
        .map(|n| {
            DynamicImage::ImageRgba8(art.render(
                &mut r,
                Some(&live_key),
                Some(LiveView::new(&face(n), &source)),
                &style,
                size,
                false,
            ))
        })
        .collect();
    let noise = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(size, size, |x, y| {
        let v = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)).wrapping_mul(2246822519);
        image::Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, 255])
    }));
    let sizes: Vec<usize> = faces.iter().map(|f| convert_image(kind, f.clone()).map_or(0, |d| d.len())).collect();
    println!(
        "encoded size: live face {}–{} bytes, noise {} bytes",
        sizes.iter().min().unwrap(),
        sizes.iter().max().unwrap(),
        convert_image(kind, noise.clone()).map_or(0, |d| d.len())
    );

    report("encode (convert_image, what set_button_image does)", 300, |n| {
        convert_image(kind, faces[n % faces.len()].clone()).unwrap();
    });

    report("one key: encode + HID write (set_button_image + flush)", 300, |n| {
        dev.set_button_image(7, faces[n % faces.len()].clone()).unwrap();
        dev.flush().unwrap();
    });
    report("one key: HID write only (flush), live face", 300, |n| {
        dev.set_button_image(7, faces[n % faces.len()].clone()).unwrap();
        let t = Instant::now();
        dev.flush().unwrap();
        HID.with(|h| h.borrow_mut().push(t.elapsed()));
    });
    print_hid("  …of which flush");
    report("one key: noise image, encode + HID write", 200, |_| {
        dev.set_button_image(7, noise.clone()).unwrap();
        dev.flush().unwrap();
    });
    report(&format!("whole deck: {keys} keys per flush, back to back (saturates)"), 40, |n| {
        for k in 0..keys {
            dev.set_button_image(k, faces[(n + k as usize) % faces.len()].clone()).unwrap();
        }
        dev.flush().unwrap();
    });

    // Sustained rate: write keys round-robin for 3 s, flushing after each.
    let until = Instant::now() + Duration::from_secs(3);
    let (mut writes, start) = (0usize, Instant::now());
    while Instant::now() < until {
        dev.set_button_image((writes % keys as usize) as u8, faces[writes % faces.len()].clone())?;
        dev.flush()?;
        writes += 1;
    }
    let rate = writes as f64 / start.elapsed().as_secs_f64();
    println!("sustained: {writes} key writes in 3 s = {rate:.0} writes/s ({:.2} ms each)", 1000.0 / rate);

    // The deck stalls now and then for tens of ms. At what write rate does that start? Write at
    // a steady pace for 3 s (round-robin over all keys) and look at the slowest writes.
    for rate in [15u32, 60, 120, 240, 360, 420, 480, 540] {
        let gap = Duration::from_secs_f64(1.0 / rate as f64);
        let (mut times, mut next, start) = (Vec::new(), Instant::now(), Instant::now());
        let mut n = 0usize;
        while start.elapsed() < Duration::from_secs(3) {
            let now = Instant::now();
            if now < next {
                std::thread::sleep(next - now);
            }
            next += gap;
            let t = Instant::now();
            dev.set_button_image((n % keys as usize) as u8, faces[n % faces.len()].clone())?;
            dev.flush()?;
            times.push(t.elapsed());
            n += 1;
        }
        let stalls = times.iter().filter(|t| **t > Duration::from_millis(5)).count();
        stats(&format!("paced {rate:>3} writes/s: {stalls:>3} stalls >5 ms;"), &mut times);
    }
    // A burst of N keys after idling: the daemon's page change, or several live keys due at once.
    for burst in [1u8, 2, 3, 4, 6, 8, 15] {
        let mut times = Vec::new();
        for i in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            let t = Instant::now();
            for k in 0..burst {
                dev.set_button_image(k, faces[(i + k as usize) % faces.len()].clone())?;
            }
            dev.flush()?;
            times.push(t.elapsed());
        }
        stats(&format!("burst of {burst:>2} keys after 150 ms idle"), &mut times);
    }
    // Whole-deck repaints back to back, as flicking through pages quickly does.
    for every in [100u64, 50, 25] {
        let mut times = Vec::new();
        for i in 0..30 {
            std::thread::sleep(Duration::from_millis(every).saturating_sub(times.last().copied().unwrap_or_default()));
            let t = Instant::now();
            for k in 0..keys {
                dev.set_button_image(k, faces[(i + k as usize) % faces.len()].clone())?;
            }
            dev.flush()?;
            times.push(t.elapsed());
        }
        stats(&format!("whole deck every {every:>3} ms"), &mut times);
    }
    Ok(())
}

thread_local! {
    static HID: std::cell::RefCell<Vec<Duration>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn print_hid(what: &str) {
    HID.with(|h| {
        let mut v = std::mem::take(&mut *h.borrow_mut());
        stats(what, &mut v);
    });
}

fn report(what: &str, n: usize, mut f: impl FnMut(usize)) {
    for i in 0..5 {
        f(i); // warm caches
    }
    let mut times: Vec<Duration> = (0..n)
        .map(|i| {
            let t = Instant::now();
            f(i + 5);
            t.elapsed()
        })
        .collect();
    stats(what, &mut times);
}

fn stats(what: &str, times: &mut [Duration]) {
    times.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    println!(
        "{what}: mean {:.3} ms, p50 {:.3}, p95 {:.3}, max {:.3} (n={})",
        ms(mean),
        ms(times[times.len() / 2]),
        ms(times[times.len() * 95 / 100]),
        ms(times[times.len() - 1]),
        times.len()
    );
}
