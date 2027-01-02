use crate::audio::AudioChunk;
use crate::config::TrailingEllipsis;
use crate::dictionary::Dictionary;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

#[allow(unused_imports)]
pub use tinyquill_core::asr::{
    apply_events, decode_wav_to_16k_mono, join_words, normalize_trailing_ellipsis,
    transcribe_samples_raw, transcribe_wav_file, StreamingAsrSession, TranscriptOutcome,
    WavTranscription,
};

pub struct DictationJob {
    pub audio_rx: Receiver<AudioChunk>,
    pub language: String,
    pub hotword_score: f32,
    pub trailing_ellipsis: TrailingEllipsis,
    pub dictionary: Arc<Dictionary>,
    pub cancel: Arc<AtomicBool>,
    pub on_preview: Box<dyn Fn(String) + Send>,
    pub on_done: Box<dyn FnOnce(Result<TranscriptOutcome, String>, u64) + Send>,
}

enum WorkerCommand {
    Run(DictationJob),
    Shutdown,
}

pub struct DictationWorker {
    tx: Sender<WorkerCommand>,
    _thread: JoinHandle<()>,
}

impl DictationWorker {
    pub fn new(models: Arc<tinyasr::Models>) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("tinyquill-asr".into())
            .spawn(move || asr_worker_main(models, rx))
            .expect("failed to spawn ASR worker thread");
        Self { tx, _thread: thread }
    }

    pub fn submit(&self, job: DictationJob) {
        let _ = self.tx.send(WorkerCommand::Run(job));
    }
}

impl Drop for DictationWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCommand::Shutdown);
    }
}

fn asr_worker_main(models: Arc<tinyasr::Models>, rx: Receiver<WorkerCommand>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCommand::Run(job) => run_session(&models, job),
            WorkerCommand::Shutdown => break,
        }
    }
}

fn run_session(models: &Arc<tinyasr::Models>, job: DictationJob) {
    let started = Instant::now();
    let hotwords = job.dictionary.decoder_hotwords();
    let mut session =
        match StreamingAsrSession::new(models, &job.language, &hotwords, job.hotword_score) {
            Ok(s) => s,
            Err(e) => {
                (job.on_done)(Err(e), 0);
                return;
            }
        };

    while let Ok(chunk) = job.audio_rx.recv() {
        if job.cancel.load(Ordering::Relaxed) {
            tracing::debug!("ASR session cancelled mid-stream");
            return;
        }
        if let Some(shown) = session.push_f32(&chunk.samples_16k, job.trailing_ellipsis) {
            (job.on_preview)(shown);
        }
    }

    if job.cancel.load(Ordering::Relaxed) {
        return;
    }

    let outcome = session.finish(&job.dictionary, job.trailing_ellipsis);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    (job.on_done)(Ok(outcome), elapsed_ms);
}
