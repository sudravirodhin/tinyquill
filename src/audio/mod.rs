pub mod earcon;
pub mod loopback;
pub mod mic;

use std::sync::mpsc::Sender;

pub const TARGET_SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// Identifies where an audio stream originated (Phase 2 adds `ProcessLoopback` for Discord).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureChannel {
    Mic,
    #[allow(dead_code)]
    ProcessLoopback { pid: u32, label: String },
}

/// Resampled 16 kHz mono f32 chunk routed into ASR sessions.
#[derive(Debug, Clone)]
pub struct AudioChunk {
    #[allow(dead_code)]
    pub source: CaptureChannel,
    #[allow(dead_code)]
    pub timestamp_ms: u64,
    pub samples_16k: Vec<f32>,
}

/// Common trait for Phase 1 mic capture and Phase 2 per-process WASAPI loopback capture.
#[allow(dead_code)]
pub trait CaptureSource {
    fn channel(&self) -> CaptureChannel;
    fn start(
        &mut self,
        tx: Sender<AudioChunk>,
        on_first_frame: Box<dyn FnOnce() + Send>,
    ) -> Result<(), String>;
    fn stop(&mut self);
}

/// Stateful downmixer + linear resampler preserving fractional phase across callbacks.
pub struct MonoResampler {
    in_rate: f64,
    out_rate: f64,
    channels: usize,
    phase: f64,
    prev_sample: Option<f32>,
    mono_buf: Vec<f32>,
}

impl MonoResampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: u16) -> Self {
        Self {
            in_rate: in_rate.max(1) as f64,
            out_rate: out_rate.max(1) as f64,
            channels: channels.max(1) as usize,
            phase: 0.0,
            prev_sample: None,
            mono_buf: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prev_sample = None;
        self.mono_buf.clear();
    }

    pub fn push_f32(&mut self, interleaved: &[f32]) -> Vec<f32> {
        self.mono_buf.clear();
        let ch = self.channels;
        self.mono_buf.reserve(interleaved.len() / ch);
        if ch == 1 {
            self.mono_buf.extend_from_slice(interleaved);
        } else {
            let inv = 1.0 / ch as f32;
            for frame in interleaved.chunks_exact(ch) {
                let sum: f32 = frame.iter().copied().sum();
                self.mono_buf.push((sum * inv).clamp(-1.0, 1.0));
            }
        }
        self.resample_mono()
    }

    pub fn push_i16(&mut self, interleaved: &[i16]) -> Vec<f32> {
        self.mono_buf.clear();
        let ch = self.channels;
        let inv = 1.0 / (ch as f32 * 32768.0);
        for frame in interleaved.chunks_exact(ch) {
            let sum: f32 = frame.iter().map(|&s| s as f32).sum();
            self.mono_buf.push((sum * inv).clamp(-1.0, 1.0));
        }
        self.resample_mono()
    }

    pub fn push_u16(&mut self, interleaved: &[u16]) -> Vec<f32> {
        self.mono_buf.clear();
        let ch = self.channels;
        let inv = 1.0 / (ch as f32 * 32768.0);
        for frame in interleaved.chunks_exact(ch) {
            let sum: f32 = frame.iter().map(|&s| s as f32 - 32768.0).sum();
            self.mono_buf.push((sum * inv).clamp(-1.0, 1.0));
        }
        self.resample_mono()
    }

    pub fn push_i32(&mut self, interleaved: &[i32]) -> Vec<f32> {
        self.mono_buf.clear();
        let ch = self.channels;
        let inv = 1.0 / (ch as f64 * (i32::MAX as f64 + 1.0));
        for frame in interleaved.chunks_exact(ch) {
            let sum: f64 = frame.iter().map(|&s| s as f64).sum();
            self.mono_buf.push(((sum * inv) as f32).clamp(-1.0, 1.0));
        }
        self.resample_mono()
    }

    pub fn push_f64(&mut self, interleaved: &[f64]) -> Vec<f32> {
        self.mono_buf.clear();
        let ch = self.channels;
        let inv = 1.0 / ch as f64;
        for frame in interleaved.chunks_exact(ch) {
            let sum: f64 = frame.iter().copied().sum();
            self.mono_buf.push(((sum * inv) as f32).clamp(-1.0, 1.0));
        }
        self.resample_mono()
    }

    fn resample_mono(&mut self) -> Vec<f32> {
        let n = self.mono_buf.len();
        if n == 0 {
            return Vec::new();
        }
        if (self.in_rate - self.out_rate).abs() < f64::EPSILON {
            self.prev_sample = self.mono_buf.last().copied();
            return self.mono_buf.clone();
        }
        let step = self.in_rate / self.out_rate;
        let est_out = ((n as f64) / step).ceil() as usize + 2;
        let mut out = Vec::with_capacity(est_out);

        // Index -1 corresponds to `prev_sample` from the previous buffer.
        let prev = self.prev_sample.unwrap_or(self.mono_buf[0]);
        let last_idx = (n - 1) as f64;
        while self.phase <= last_idx {
            let s = if self.phase < 0.0 {
                let frac = (self.phase + 1.0) as f32;
                prev + (self.mono_buf[0] - prev) * frac
            } else {
                let i0 = self.phase.floor() as usize;
                let frac = (self.phase - i0 as f64) as f32;
                let a = self.mono_buf[i0];
                let b = if i0 + 1 < n { self.mono_buf[i0 + 1] } else { a };
                a + (b - a) * frac
            };
            out.push(s.clamp(-1.0, 1.0));
            self.phase += step;
        }
        self.phase -= n as f64;
        self.prev_sample = self.mono_buf.last().copied();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_stereo_to_16k_mono_preserving_phase() {
        let mut r = MonoResampler::new(48_000, 16_000, 2);
        // 1 second split across uneven chunks (4800 frames x 10 = 48000)
        let mut total = Vec::new();
        for chunk_idx in 0..10 {
            let mut inter = Vec::with_capacity(4800 * 2);
            for i in 0..4800 {
                let t = (chunk_idx * 4800 + i) as f32 / 48_000.0;
                let val = (2.0 * std::f32::consts::PI * 440.0 * t).sin();
                inter.push(val);
                inter.push(val);
            }
            total.extend(r.push_f32(&inter));
        }
        assert!((total.len() as isize - 16_000).abs() <= 2, "got {}", total.len());
        let peak = total.iter().copied().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.95 && peak <= 1.0, "peak={peak}");
    }

    #[test]
    fn resamples_44100_mono_i16_to_16k() {
        let mut r = MonoResampler::new(44_100, 16_000, 1);
        let input: Vec<i16> = (0..44_100).map(|i| ((i as f32 * 0.05).sin() * 16_000.0) as i16).collect();
        let out = r.push_i16(&input);
        assert!((out.len() as isize - 16_000).abs() <= 2, "got {}", out.len());
        assert!(out.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn resamples_48k_mono_i32_to_16k() {
        let mut r = MonoResampler::new(48_000, 16_000, 1);
        let scale = i32::MAX as f64 * 0.5;
        let input: Vec<i32> = (0..48_000)
            .map(|i| ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() * scale) as i32)
            .collect();
        let out = r.push_i32(&input);
        assert!((out.len() as isize - 16_000).abs() <= 2, "got {}", out.len());
        let peak = out.iter().copied().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.45 && peak <= 0.55, "peak={peak}");
        assert!(out.iter().all(|v| v.abs() <= 1.0));
    }
}
