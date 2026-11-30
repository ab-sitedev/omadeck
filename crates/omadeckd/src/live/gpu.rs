//! The `gpu` source: an NVIDIA GPU's utilisation, VRAM or temperature.
//!
//! One long-running `nvidia-smi --query-gpu=… -lms N` per key prints a CSV line every
//! interval, so there's no process spawned per sample. It's supervised like a long-running
//! command source (own process group, restarted with backoff, a failure logged once). If
//! `nvidia-smi` is missing or fails, the key keeps the face it has.

use std::time::Duration;

use omadeck_core::live::{GpuShow, LiveFace};

use super::Sink;
use super::command::{self, Spec};
use super::ram::size_text;

/// The fields asked for, in the order they're printed.
const QUERY: &str = "utilization.gpu,memory.used,memory.total,temperature.gpu";

/// One line of `nvidia-smi` output. A field the GPU doesn't report (`[N/A]`,
/// `[Not Supported]`) is `None`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuSample {
    /// Percent.
    pub util: Option<f32>,
    pub mem_used_mib: Option<f32>,
    pub mem_total_mib: Option<f32>,
    /// °C.
    pub temp: Option<f32>,
}

impl GpuSample {
    /// A line of `QUERY` in `csv,noheader,nounits` form; `None` for anything else ("No
    /// devices were found", an error message, a blank line).
    pub fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.trim().split(',').map(str::trim).collect();
        let [util, used, total, temp] = fields[..] else { return None };
        let field = |s: &str| s.parse::<f32>().ok().filter(|n| n.is_finite());
        let sample =
            Self { util: field(util), mem_used_mib: field(used), mem_total_mib: field(total), temp: field(temp) };
        // Four fields that are neither numbers nor bracketed "not available" markers aren't ours.
        let ours =
            [util, used, total, temp].iter().all(|f| field(f).is_some() || (f.starts_with('[') && f.ends_with(']')));
        ours.then_some(sample)
    }
}

/// The face for `show`, or `None` if this GPU doesn't report it.
pub fn face(s: GpuSample, show: GpuShow) -> Option<LiveFace> {
    let (text, progress) = match show {
        GpuShow::Util => {
            let u = s.util?.clamp(0.0, 100.0);
            (format!("{u:.0}%"), u / 100.0)
        }
        GpuShow::Mem => {
            let used = s.mem_used_mib?;
            let share = s.mem_total_mib.filter(|t| *t > 0.0).map_or(0.0, |t| used / t);
            (size_text(used as f64), share)
        }
        GpuShow::Temp => {
            let t = s.temp?;
            (format!("{t:.0}°C"), t / 100.0)
        }
    };
    Some(LiveFace { text: Some(text), progress: Some(progress.clamp(0.0, 1.0)), ..Default::default() })
}

pub fn argv(gpu: u32, interval: Duration) -> Vec<String> {
    vec![
        "nvidia-smi".into(),
        format!("--query-gpu={QUERY}"),
        "--format=csv,noheader,nounits".into(),
        format!("--id={gpu}"),
        format!("-lms={}", interval.as_millis()),
    ]
}

/// Reads `nvidia-smi`'s lines into faces. Something that isn't a sample (it prints errors such
/// as "No devices were found" on stdout) is logged once, until a sample comes through.
fn reader(index: u8, show: GpuShow) -> command::Parse {
    let mut complained = false;
    Box::new(move |line| {
        let Some(sample) = GpuSample::parse(line) else {
            if !complained && !line.trim().is_empty() {
                complained = true;
                log::warn!("key {index}: nvidia-smi said: {}", line.trim());
            }
            return None;
        };
        complained = false;
        face(sample, show)
    })
}

fn spec(index: u8, show: GpuShow, gpu: u32, interval: Duration) -> Spec {
    Spec { name: "nvidia-smi".into(), argv: argv(gpu, interval), parse: reader(index, show), requests: false }
}

pub fn start(show: GpuShow, gpu: u32, interval: Duration, sink: Sink) -> Result<command::Running, String> {
    command::start_spec(spec(sink.index, show, gpu, interval), None, None, sink)
}

pub fn sample_once(index: u8, show: GpuShow, gpu: u32, interval: Duration) -> Option<LiveFace> {
    command::sample_spec(index, spec(index, show, gpu, interval), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMI: &str = include_str!("fixtures/nvidia-smi.txt");
    const UNSUPPORTED: &str = include_str!("fixtures/nvidia-smi-unsupported.txt");

    fn samples(out: &str) -> Vec<GpuSample> {
        out.lines().filter_map(GpuSample::parse).collect()
    }

    #[test]
    fn each_nvidia_smi_line_is_one_sample() {
        let s = samples(SMI);
        assert_eq!(s.len(), 3, "the blank line isn't a sample");
        assert_eq!(
            s[1],
            GpuSample { util: Some(37.0), mem_used_mib: Some(1510.0), mem_total_mib: Some(8192.0), temp: Some(47.0) }
        );
    }

    #[test]
    fn the_gpu_face_shows_util_vram_or_temperature_with_a_bar() {
        let s = samples(SMI)[2];
        let util = face(s, GpuShow::Util).unwrap();
        assert_eq!((util.text.as_deref(), util.progress), (Some("100%"), Some(1.0)));
        let mem = face(s, GpuShow::Mem).unwrap().rounded();
        assert_eq!((mem.text.as_deref(), mem.progress), (Some("7.6G"), Some(0.95)));
        let temp = face(s, GpuShow::Temp).unwrap();
        assert_eq!((temp.text.as_deref(), temp.progress), (Some("71°C"), Some(0.71)));
    }

    #[test]
    fn a_field_the_gpu_does_not_report_gives_no_face() {
        let s = samples(UNSUPPORTED)[0];
        assert_eq!(s.util, None);
        assert_eq!(s.temp, None);
        assert_eq!(face(s, GpuShow::Util), None);
        assert_eq!(face(s, GpuShow::Temp), None);
        assert_eq!(face(s, GpuShow::Mem).unwrap().text.as_deref(), Some("812M"));
    }

    #[test]
    fn nvidia_smi_errors_are_not_samples() {
        for line in
            ["No devices were found", "Failed to initialize NVML: Driver/library version mismatch", "a, b, c, d", ""]
        {
            assert_eq!(GpuSample::parse(line), None, "{line:?}");
        }
        assert_eq!(GpuSample::parse("1, 2, 3"), None, "too few fields");
        assert_eq!(GpuSample::parse("1, 2, 3, 4, 5"), None, "too many fields");
    }

    #[test]
    fn a_reader_turns_lines_into_faces_and_skips_the_rest() {
        let mut read = reader(3, GpuShow::Util);
        assert_eq!(read("No devices were found"), None);
        assert_eq!(read("No devices were found"), None);
        assert_eq!(read("37, 1510, 8192, 47").and_then(|f| f.text), Some("37%".into()));
    }

    #[test]
    fn nvidia_smi_is_asked_for_one_gpu_on_the_interval() {
        let a = argv(1, Duration::from_millis(1500));
        assert_eq!(a[0], "nvidia-smi");
        assert!(a.contains(&"--id=1".to_string()), "{a:?}");
        assert!(a.contains(&"-lms=1500".to_string()), "{a:?}");
        assert!(a.contains(&"--format=csv,noheader,nounits".to_string()), "{a:?}");
    }
}
