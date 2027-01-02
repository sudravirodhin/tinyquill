pub mod earcon;
pub mod loopback;
pub mod mic;

use std::sync::mpsc::Sender;
pub use tinyquill_core::resampler::{MonoResampler, TARGET_SAMPLE_RATE};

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
