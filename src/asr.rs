use crate::audio::{AudioChunk, MonoResampler, TARGET_SAMPLE_RATE};
use crate::config::TrailingEllipsis;
use crate::dictionary::{AutoFix, CandidateSuggestion, Dictionary};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

pub fn join_words(words: &[tinyasr::Word]) -> String {
    let mut out = String::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        let needs_space = !w.join
            && !out.is_empty()
            && !out.ends_with('\n')
            && !out.ends_with(' ')
            && !w.text.starts_with('\n');
        if needs_space {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

#[derive(Debug, Clone)]
pub struct TranscriptOutcome {
    pub text: String,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub auto_fixes: Vec<AutoFix>,
    pub suggestions: Vec<CandidateSuggestion>,
}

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

/// Normalize a trailing `...` or `…` emitted by `tinyasr`'s end-of-turn head.
pub fn normalize_trailing_ellipsis(text: &str, mode: TrailingEllipsis) -> String {
    if mode == TrailingEllipsis::Keep {
        return text.to_string();
    }
    let rtrimmed = text.trim_end();
    let base = if let Some(b) = rtrimmed.strip_suffix("...") {
        b
    } else if let Some(b) = rtrimmed.strip_suffix('…') {
        b
    } else {
        return text.to_string();
    };
    let trimmed = base.trim_end();
    match mode {
        TrailingEllipsis::Keep => text.to_string(),
        TrailingEllipsis::Strip => trimmed.to_string(),
        TrailingEllipsis::Period => {
            if trimmed.is_empty() || !trimmed.chars().any(|c| c.is_alphanumeric()) {
                String::new()
            } else if trimmed.ends_with('.') || trimmed.ends_with('?') || trimmed.ends_with('!') {
                trimmed.to_string()
            } else {
                format!("{trimmed}.")
            }
        }
    }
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

pub(crate) fn apply_events(
    events: Vec<tinyasr::Event>,
    committed: &mut Vec<tinyasr::Word>,
    open: &mut Vec<tinyasr::Word>,
    tail: &mut Vec<tinyasr::Word>,
) -> bool {
    let mut changed = false;
    for ev in events {
        match ev {
            tinyasr::Event::Commit(ws) => {
                committed.extend(ws);
                open.clear();
                tail.clear();
                changed = true;
            }
            tinyasr::Event::Replace(ws) => {
                *committed = ws;
                open.clear();
                tail.clear();
                changed = true;
            }
            tinyasr::Event::Partial {
                open: new_open,
                tail: new_tail,
            } => {
                *open = new_open;
                *tail = new_tail;
                changed = true;
            }
            tinyasr::Event::Eou { .. } => {}
        }
    }
    changed
}

fn run_session(models: &Arc<tinyasr::Models>, job: DictationJob) {
    let started = Instant::now();
    let mut session = match tinyasr::Session::new(models, &job.language, tinyasr::Options::default()) {
        Ok(s) => s,
        Err(e) => {
            (job.on_done)(Err(format!("tinyasr Session::new failed: {e}")), 0);
            return;
        }
    };

    let hotwords = job.dictionary.decoder_hotwords();
    if !hotwords.is_empty() {
        let refs: Vec<&str> = hotwords.iter().map(String::as_str).collect();
        session.set_context_phrases(&refs, job.hotword_score);
    }

    let mut committed: Vec<tinyasr::Word> = Vec::new();
    let mut open: Vec<tinyasr::Word> = Vec::new();
    let mut tail: Vec<tinyasr::Word> = Vec::new();

    while let Ok(chunk) = job.audio_rx.recv() {
        if job.cancel.load(Ordering::Relaxed) {
            tracing::debug!("ASR session cancelled mid-stream");
            return;
        }
        if chunk.samples_16k.is_empty() {
            continue;
        }
        let events = session.push(&chunk.samples_16k);
        if apply_events(events, &mut committed, &mut open, &mut tail) {
            let mut preview = committed.clone();
            preview.extend(open.iter().cloned());
            preview.extend(tail.iter().cloned());
            let text = join_words(&preview);
            let shown = if job.trailing_ellipsis == TrailingEllipsis::Keep {
                text
            } else {
                normalize_trailing_ellipsis(&text, TrailingEllipsis::Strip)
            };
            if !shown.is_empty() {
                (job.on_preview)(shown);
            }
        }
    }

    if job.cancel.load(Ordering::Relaxed) {
        return;
    }

    let final_events = session.finish();
    apply_events(final_events, &mut committed, &mut open, &mut tail);
    let raw = join_words(&committed);
    let processed = job.dictionary.process(raw.trim());
    let final_text = normalize_trailing_ellipsis(&processed.text, job.trailing_ellipsis);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    (job.on_done)(
        Ok(TranscriptOutcome {
            text: final_text,
            auto_fixes: processed.auto_fixes,
            suggestions: processed.suggestions,
        }),
        elapsed_ms,
    );
}

/// Transcribe in-memory 16 kHz mono samples with explicit hotwords and return raw ASR text
/// (skipping `dictionary.process()`), appending 320 ms of silence so short clips flush cleanly.
pub fn transcribe_samples_raw(
    models: &tinyasr::Models,
    lang: &str,
    samples_16k: &[f32],
    hotwords: &[String],
    hotword_score: f32,
) -> Result<String, String> {
    if samples_16k.is_empty() {
        return Ok(String::new());
    }
    let mut session = tinyasr::Session::new(models, lang, tinyasr::Options::default())
        .map_err(|e| format!("tinyasr Session::new failed: {e}"))?;
    if !hotwords.is_empty() {
        let refs: Vec<&str> = hotwords.iter().map(String::as_str).collect();
        session.set_context_phrases(&refs, hotword_score);
    }

    let mut committed = Vec::new();
    let mut open = Vec::new();
    let mut tail = Vec::new();

    for chunk in samples_16k.chunks(3200) {
        let events = session.push(chunk);
        apply_events(events, &mut committed, &mut open, &mut tail);
    }
    let silence = [0.0f32; 5120];
    let sil_events = session.push(&silence);
    apply_events(sil_events, &mut committed, &mut open, &mut tail);
    let finish_events = session.finish();
    apply_events(finish_events, &mut committed, &mut open, &mut tail);

    Ok(join_words(&committed).trim().to_string())
}

#[derive(Debug)]
pub struct WavTranscription {
    pub text: String,
    pub audio_duration_s: f64,
    pub elapsed_ms: u64,
    pub rtf: f64,
}

/// Pure-Rust WAV transcription helper (supports PCM 16-bit and IEEE float 32-bit).
pub fn transcribe_wav_file(
    models: &tinyasr::Models,
    lang: &str,
    wav_path: &Path,
    dictionary: Option<&Dictionary>,
    hotword_score: f32,
) -> Result<WavTranscription, String> {
    let bytes =
        fs::read(wav_path).map_err(|e| format!("failed to read {}: {e}", wav_path.display()))?;
    let (samples_16k, audio_duration_s) = decode_wav_to_16k_mono(&bytes)?;

    let t0 = Instant::now();
    let mut session = tinyasr::Session::new(models, lang, tinyasr::Options::default())
        .map_err(|e| format!("tinyasr Session::new failed: {e}"))?;
    if let Some(dict) = dictionary {
        let hotwords = dict.decoder_hotwords();
        if !hotwords.is_empty() {
            let refs: Vec<&str> = hotwords.iter().map(String::as_str).collect();
            session.set_context_phrases(&refs, hotword_score);
        }
    }
    let mut committed = Vec::new();
    let mut open = Vec::new();
    let mut tail = Vec::new();

    for chunk in samples_16k.chunks(3200) {
        let events = session.push(chunk);
        apply_events(events, &mut committed, &mut open, &mut tail);
    }
    let finish_events = session.finish();
    apply_events(finish_events, &mut committed, &mut open, &mut tail);

    let elapsed = t0.elapsed();
    let elapsed_s = elapsed.as_secs_f64();
    let rtf = if audio_duration_s > 0.0 {
        elapsed_s / audio_duration_s
    } else {
        0.0
    };

    let raw = join_words(&committed);
    let text = match dictionary {
        Some(dict) => dict.process(raw.trim()).text,
        None => raw.trim().to_string(),
    };

    Ok(WavTranscription {
        text,
        audio_duration_s,
        elapsed_ms: elapsed.as_millis() as u64,
        rtf,
    })
}

pub(crate) fn decode_wav_to_16k_mono(bytes: &[u8]) -> Result<(Vec<f32>, f64), String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("invalid WAV header (expected RIFF/WAVE)".to_string());
    }
    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        let end = pos.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " => {
                if end - pos < 16 {
                    return Err("truncated WAV fmt chunk".to_string());
                }
                audio_format = u16::from_le_bytes(bytes[pos..pos + 2].try_into().unwrap());
                channels = u16::from_le_bytes(bytes[pos + 2..pos + 4].try_into().unwrap());
                sample_rate = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap());
                bits_per_sample = u16::from_le_bytes(bytes[pos + 14..pos + 16].try_into().unwrap());
            }
            b"data" => {
                data_slice = Some(&bytes[pos..end]);
            }
            _ => {}
        }
        pos = end + (size & 1);
    }

    let data = data_slice.ok_or_else(|| "WAV missing data chunk".to_string())?;
    if channels == 0 || sample_rate == 0 {
        return Err("WAV has invalid channels or sample rate".to_string());
    }

    let mut resampler = MonoResampler::new(sample_rate, TARGET_SAMPLE_RATE, channels);
    let samples = match (audio_format, bits_per_sample) {
        (1, 16) => {
            let i16s: Vec<i16> = data
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            resampler.push_i16(&i16s)
        }
        (3, 32) => {
            let f32s: Vec<f32> = data
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            resampler.push_f32(&f32s)
        }
        (1, 8) => {
            let u16s: Vec<u16> = data.iter().map(|&b| (b as u16) << 8).collect();
            resampler.push_u16(&u16s)
        }
        _ => {
            return Err(format!(
                "unsupported WAV format={audio_format}, bits={bits_per_sample} (expected PCM 16-bit or IEEE float 32-bit)"
            ));
        }
    };

    let duration_s = samples.len() as f64 / TARGET_SAMPLE_RATE as f64;
    Ok((samples, duration_s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_words_respects_join_flag_and_newlines() {
        let ws = vec![
            tinyasr::Word { text: "Hello".into(), start: 0.0, end: 0.2, join: false },
            tinyasr::Word { text: "world.".into(), start: 0.2, end: 0.5, join: false },
            tinyasr::Word { text: "\n".into(), start: 0.5, end: 0.5, join: true },
            tinyasr::Word { text: "Next".into(), start: 0.6, end: 0.8, join: false },
            tinyasr::Word { text: "line".into(), start: 0.8, end: 1.0, join: false },
            tinyasr::Word { text: "!".into(), start: 1.0, end: 1.1, join: true },
        ];
        assert_eq!(join_words(&ws), "Hello world.\nNext line!");
    }

    #[test]
    fn normalize_trailing_ellipsis_handles_all_modes_and_edge_cases() {
        assert_eq!(
            normalize_trailing_ellipsis("Let's grab coffee...", TrailingEllipsis::Period),
            "Let's grab coffee."
        );
        assert_eq!(
            normalize_trailing_ellipsis("Trailing unicode…", TrailingEllipsis::Period),
            "Trailing unicode."
        );
        assert_eq!(
            normalize_trailing_ellipsis("Wait...", TrailingEllipsis::Strip),
            "Wait"
        );
        assert_eq!(
            normalize_trailing_ellipsis("Wait...", TrailingEllipsis::Keep),
            "Wait..."
        );
        assert_eq!(
            normalize_trailing_ellipsis("...", TrailingEllipsis::Period),
            ""
        );
        assert_eq!(
            normalize_trailing_ellipsis("Hello?...", TrailingEllipsis::Period),
            "Hello?"
        );
        assert_eq!(
            normalize_trailing_ellipsis("Done.", TrailingEllipsis::Period),
            "Done."
        );
        assert_eq!(
            normalize_trailing_ellipsis("Done.", TrailingEllipsis::Strip),
            "Done."
        );
    }
}
