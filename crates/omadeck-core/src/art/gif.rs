//! Animated GIF icons: every frame decoded and fitted to the key once, with its delay.
//! See `docs/design/key-art.md`, "Animated GIFs".

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, ImageDecoder};

use crate::render::RgbaImage;

/// Frames past this many aren't decoded; the GIF shows its first frame instead.
pub const MAX_FRAMES: usize = 300;
/// Nor is a GIF whose canvas has more pixels than this.
pub const MAX_PIXELS: u64 = 2048 * 2048;
/// What a delay of 10 ms or less means, as browsers treat it.
const SHORT_DELAY_MEANS: Duration = Duration::from_millis(100);

/// A GIF's frames, fitted to a key.
#[derive(Debug, Clone)]
pub struct Frames {
    frames: Vec<(RgbaImage, Duration)>,
    /// One pass through every frame.
    total: Duration,
    /// How many times it plays; `None` is forever.
    loops: Option<u32>,
}

pub fn is_gif(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("gif"))
}

/// Decode every frame of the GIF at `path` and fit each in a `box_px` square the way
/// `render::load_icon` fits an icon, so the first frame is exactly the still picture.
pub fn decode(path: &Path, box_px: u32) -> Result<Frames, String> {
    let file = File::open(path).map_err(|e| format!("can't open it: {e}"))?;
    let decoder = GifDecoder::new(BufReader::new(file)).map_err(|e| format!("not a GIF it can read: {e}"))?;
    let (w, h) = decoder.dimensions();
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(format!("{w}×{h} is too big to animate (at most {} pixels)", MAX_PIXELS));
    }
    let loops = match decoder.loop_count() {
        image::metadata::LoopCount::Infinite => None,
        image::metadata::LoopCount::Finite(n) => Some(n.get()),
    };
    let scale = box_px as f32 / w.max(h).max(1) as f32;
    let (nw, nh) = (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1));
    let mut frames = Vec::new();
    for frame in decoder.into_frames() {
        if frames.len() == MAX_FRAMES {
            return Err(format!("it has more than {MAX_FRAMES} frames"));
        }
        let frame = frame.map_err(|e| format!("frame {} is broken: {e}", frames.len() + 1))?;
        let (n, d) = frame.delay().numer_denom_ms();
        let delay = Duration::from_micros(if d == 0 { 0 } else { n as u64 * 1000 / d as u64 });
        let delay = if delay <= Duration::from_millis(10) { SHORT_DELAY_MEANS } else { delay };
        frames.push((imageops::resize(frame.buffer(), nw, nh, FilterType::Lanczos3), delay));
    }
    if frames.is_empty() {
        return Err("it has no frames".into());
    }
    Ok(Frames::new(frames, loops))
}

impl Frames {
    pub fn new(frames: Vec<(RgbaImage, Duration)>, loops: Option<u32>) -> Self {
        let total = frames.iter().map(|(_, d)| *d).sum();
        Self { frames, total, loops }
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Whether there's anything to animate.
    pub fn animated(&self) -> bool {
        self.frames.len() > 1 && !self.total.is_zero()
    }

    /// The frame showing `clock` after the animation started, and how long until the next one
    /// (`None` once it has stopped: a single frame, or a GIF that has played its loops).
    pub fn at(&self, clock: Duration) -> (&RgbaImage, Option<Duration>) {
        let last = &self.frames[self.frames.len() - 1].0;
        if !self.animated() {
            return (&self.frames[0].0, None);
        }
        let passes = clock.as_nanos() / self.total.as_nanos();
        if self.loops.is_some_and(|n| passes >= n as u128) {
            return (last, None);
        }
        let mut t = Duration::from_nanos((clock.as_nanos() % self.total.as_nanos()) as u64);
        for (img, delay) in &self.frames {
            if t < *delay {
                return (img, Some(*delay - t));
            }
            t -= *delay;
        }
        (last, Some(Duration::ZERO))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba};

    /// Write a GIF of solid frames, `(colour, delay in ms)` each, to a temp file.
    pub(crate) fn gif(name: &str, size: u32, frames: &[([u8; 3], u32)], repeat: Repeat) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("omadeck-test-{}-{name}.gif", std::process::id()));
        let mut enc = GifEncoder::new(File::create(&path).unwrap());
        enc.set_repeat(repeat).unwrap();
        for (c, ms) in frames {
            let img = RgbaImage::from_pixel(size, size, Rgba([c[0], c[1], c[2], 255]));
            enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(*ms, 1))).unwrap();
        }
        drop(enc);
        path
    }

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    fn color(img: &RgbaImage) -> [u8; 3] {
        let p = img.get_pixel(img.width() / 2, img.height() / 2);
        [p[0], p[1], p[2]]
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn frames_play_for_their_own_delays_and_loop() {
        let path = gif("delays", 16, &[(RED, 100), (GREEN, 300), (BLUE, 50)], Repeat::Infinite);
        let f = decode(&path, 8).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(f.len(), 3);
        let at = |t| {
            let (img, left) = f.at(ms(t));
            (color(img), left)
        };
        assert_eq!(at(0), (RED, Some(ms(100))));
        assert_eq!(at(99), (RED, Some(ms(1))));
        assert_eq!(at(100), (GREEN, Some(ms(300))));
        assert_eq!(at(420), (BLUE, Some(ms(30))));
        assert_eq!(at(450), (RED, Some(ms(100))), "round again");
        assert_eq!(at(450 * 7 + 150), (GREEN, Some(ms(250))));
    }

    #[test]
    fn a_delay_of_ten_ms_or_less_means_a_tenth_of_a_second() {
        let path = gif("short", 4, &[(RED, 0), (GREEN, 10), (BLUE, 20)], Repeat::Infinite);
        let f = decode(&path, 4).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(f.at(ms(0)).1, Some(ms(100)));
        assert_eq!(f.at(ms(100)).1, Some(ms(100)));
        assert_eq!(f.at(ms(200)).1, Some(ms(20)));
    }

    #[test]
    fn a_gif_that_loops_n_times_stops_on_its_last_frame() {
        let path = gif("twice", 4, &[(RED, 100), (GREEN, 100)], Repeat::Finite(2));
        let f = decode(&path, 4).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(color(f.at(ms(350)).0), GREEN);
        let (img, left) = f.at(ms(400));
        assert_eq!((color(img), left), (GREEN, None), "done after two plays");
        assert_eq!(f.at(ms(10_000)).1, None);
    }

    #[test]
    fn frames_are_fitted_like_a_still_icon() {
        let path = gif("fit", 40, &[(RED, 100), (GREEN, 100)], Repeat::Infinite);
        let f = decode(&path, 33).unwrap();
        let still = crate::render::load_icon(&path, 33).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(*f.at(ms(0)).0 == still, "the first frame is exactly what upstream draws");
        assert_eq!(f.at(ms(100)).0.dimensions(), (33, 33));
    }

    #[test]
    fn a_single_frame_gif_is_not_animated() {
        let path = gif("one", 4, &[(RED, 100)], Repeat::Infinite);
        let f = decode(&path, 4).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!f.animated());
        assert_eq!(f.at(ms(500)).1, None);
    }

    #[test]
    fn too_many_frames_or_a_missing_file_is_an_error() {
        let many: Vec<_> = (0..=MAX_FRAMES).map(|n| ([n as u8, 0, 0], 20)).collect();
        let path = gif("many", 2, &many, Repeat::Infinite);
        let e = decode(&path, 2).unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(e.contains("frames"), "{e}");
        assert!(decode(Path::new("/nonexistent/omadeck.gif"), 8).is_err());
        assert!(is_gif("icons/cat.GIF") && !is_gif("icons/cat.png"));
    }
}
