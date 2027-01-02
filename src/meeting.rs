use crate::asr::join_words;
use crate::audio::loopback::{LoopbackCapture, LoopbackTarget};
use crate::audio::mic::{MicCapture, SubscriberId};
use crate::audio::AudioChunk;
use crate::diarization::{refine_remote_utterances, AudioRingBuffer, OnlineDiarizer, SpeakerEmbedder};
use crate::dictionary::Dictionary;
use crate::speakers::{write_label_template, LastMeetingSpeakers, SavedSpeaker};
use chrono::{DateTime, Local};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, Clone, PartialEq)]
pub struct MeetingUtterance {
    pub offset_ms: u64,
    pub end_offset_ms: u64,
    pub seq: u64,
    pub speaker: String,
    pub is_local_mic: bool,
    pub text: String,
    pub embedding: Option<Vec<f32>>,
}

/// Sanitize an application label into a safe lowercase filename slug.
pub fn sanitize_slug(label: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "meeting".to_string()
    } else {
        trimmed
    }
}

/// Generate a collision-free Markdown path `YYYY-MM-DD_HH-MM_<slug>.md` (or `-2`, `-3`, ...).
pub fn unique_meeting_path(dir: &Path, started: DateTime<Local>, label: &str) -> PathBuf {
    let prefix = started.format("%Y-%m-%d_%H-%M");
    let slug = sanitize_slug(label);
    let base = format!("{prefix}_{slug}");
    let first = dir.join(format!("{base}.md"));
    if !first.exists() {
        return first;
    }
    for n in 2..=9999 {
        let candidate = dir.join(format!("{base}-{n}.md"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{base}-{}.md", started.timestamp_millis()))
}

/// Format an utterance's wall-clock start timestamp `[HH:MM:SS]` (handles midnight rollover).
pub fn format_utterance_timestamp(started: DateTime<Local>, offset_ms: u64) -> String {
    let ts = started + chrono::Duration::milliseconds(offset_ms as i64);
    ts.format("[%H:%M:%S]").to_string()
}

pub fn render_utterance_line(started: DateTime<Local>, u: &MeetingUtterance) -> String {
    format!(
        "{} **{}:** {}\n",
        format_utterance_timestamp(started, u.offset_ms),
        u.speaker,
        u.text
    )
}

fn format_duration_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn render_header(started: DateTime<Local>, ended: Option<DateTime<Local>>, target_label: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Meeting Transcript — {target_label}\n\n"));
    out.push_str(&format!(
        "- **Started:** {}\n",
        started.format("%Y-%m-%d %H:%M:%S")
    ));
    if let Some(end) = ended {
        let dur_secs = (end - started).num_seconds().max(0) as u64;
        out.push_str(&format!(
            "- **Ended:** {}\n",
            end.format("%Y-%m-%d %H:%M:%S")
        ));
        out.push_str(&format!("- **Duration:** {}\n", format_duration_hms(dur_secs)));
    }
    out.push_str(&format!(
        "- **Source:** {}\n\n---\n\n",
        if target_label == "Microphone" {
            "Microphone".to_string()
        } else {
            format!("{target_label} + Microphone")
        }
    ));
    out
}

/// Render the finalized Markdown transcript with utterances sorted chronologically by `(offset_ms, seq)`.
pub fn render_meeting_markdown(
    started: DateTime<Local>,
    ended: DateTime<Local>,
    target_label: &str,
    utterances: &[MeetingUtterance],
) -> String {
    let mut sorted = utterances.to_vec();
    sorted.sort_by_key(|u| (u.offset_ms, u.seq));

    let mut out = render_header(started, Some(ended), target_label);
    if sorted.is_empty() {
        out.push_str("_No speech captured._\n");
    } else {
        for u in &sorted {
            out.push_str(&render_utterance_line(started, u));
        }
    }
    out.push_str("\n---\n*Transcribed locally by TinyQuill.*\n");
    out
}

/// Determine whether a meeting has exceeded its configured idle timeout.
/// `idle_stop_minutes == 0` disables idle auto-stop.
pub fn is_idle_timed_out(idle_stop_minutes: u32, now_ms: u64, last_activity_ms: u64) -> bool {
    if idle_stop_minutes == 0 {
        return false;
    }
    let threshold_ms = (idle_stop_minutes as u64).saturating_mul(60_000);
    now_ms.saturating_sub(last_activity_ms) >= threshold_ms
}

/// Return up to `limit` most recent `.md` files in `dir`, newest first.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn list_recent_meetings(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .map(|p| {
            let mtime = fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (mtime, p)
        })
        .collect();

    files.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.file_name().cmp(&a.1.file_name()))
    });
    files.into_iter().take(limit).map(|(_, p)| p).collect()
}

pub struct MeetingDiarizationConfig {
    pub embedder: Arc<SpeakerEmbedder>,
    pub saved_speakers: Vec<SavedSpeaker>,
    pub threshold: f32,
    pub min_diarization_ms: u64,
    pub last_speakers_path: PathBuf,
    pub label_file_path: PathBuf,
}

pub struct MeetingStartParams {
    pub models: Arc<tinyasr::Models>,
    pub language: String,
    pub hotword_score: f32,
    pub dictionary: Arc<Dictionary>,
    pub output_dir: PathBuf,
    pub idle_stop_minutes: u32,
    pub target: Option<LoopbackTarget>,
    pub diarization: Option<MeetingDiarizationConfig>,
}

/// Active meeting recorder (dual-stream `[You]` + `[<App>]`/`[System]`, or mic-only when `target` is `None`).
pub struct MeetingRecorder {
    target_label: String,
    output_path: PathBuf,
    mic_sub_id: SubscriberId,
    mic_detached: bool,
    loopback: Option<LoopbackCapture>,
    mic_tx: Option<Sender<AudioChunk>>,
    mic_asr_handle: Option<JoinHandle<()>>,
    loopback_asr_handle: Option<JoinHandle<()>>,
    writer_handle: Option<JoinHandle<Result<PathBuf, String>>>,
}

impl MeetingRecorder {
    pub fn start(
        params: MeetingStartParams,
        mic: &MicCapture,
        on_idle_timeout: impl FnOnce() + Send + 'static,
        on_error: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        fs::create_dir_all(&params.output_dir).map_err(|e| {
            format!(
                "failed to create meetings directory {}: {e}",
                params.output_dir.display()
            )
        })?;

        let started_local = Local::now();
        let started_instant = Instant::now();
        let target_label = params
            .target
            .as_ref()
            .map(LoopbackTarget::display_label)
            .unwrap_or_else(|| "Microphone".to_string());
        let output_path = unique_meeting_path(&params.output_dir, started_local, &target_label);

        // Initialize the Markdown file immediately so partial transcripts survive unexpected exit.
        let mut initial_file = File::create(&output_path)
            .map_err(|e| format!("failed to create {}: {e}", output_path.display()))?;
        initial_file
            .write_all(render_header(started_local, None, &target_label).as_bytes())
            .map_err(|e| format!("failed to write header to {}: {e}", output_path.display()))?;
        let _ = initial_file.flush();
        drop(initial_file);

        let shared_error: Arc<Mutex<Option<Box<dyn FnOnce(String) + Send>>>> =
            Arc::new(Mutex::new(Some(Box::new(on_error))));

        let (loopback, loopback_rx) = if let Some(target) = params.target.as_ref() {
            let (loopback_tx, loopback_rx) = mpsc::channel::<AudioChunk>();
            let err_lb = Arc::clone(&shared_error);
            let lb = LoopbackCapture::start(target.clone(), loopback_tx, move |msg| {
                if let Ok(mut g) = err_lb.lock()
                    && let Some(cb) = g.take()
                {
                    cb(msg);
                }
            })?;
            (Some(lb), Some(loopback_rx))
        } else {
            (None, None)
        };

        let (mic_tx, mic_rx) = mpsc::channel::<AudioChunk>();
        let err_mic = Arc::clone(&shared_error);
        // Meeting Mode uses `use_pre_roll = false` so `Ctrl+Win` dictation keeps its PreRollBuffer.
        let mic_sub_id = mic.subscribe(
            mic_tx.clone(),
            false,
            || {},
            move |info| {
                tracing::error!("meeting mic error: {}", info.raw);
                if let Ok(mut g) = err_mic.lock()
                    && let Some(cb) = g.take()
                {
                    cb(format!("microphone error: {}", info.raw));
                }
            },
        );

        let (utterance_tx, utterance_rx) = mpsc::channel::<MeetingUtterance>();
        let seq_counter = Arc::new(AtomicU64::new(1));
        let last_activity_ms = Arc::new(AtomicU64::new(0));

        let mic_asr_handle = spawn_meeting_asr_thread(
            "tinyquill-meeting-mic",
            "You".to_string(),
            true,
            Arc::clone(&params.models),
            params.language.clone(),
            params.hotword_score,
            Arc::clone(&params.dictionary),
            mic_rx,
            utterance_tx.clone(),
            Arc::clone(&seq_counter),
            Arc::clone(&last_activity_ms),
            started_instant,
            None,
        )?;

        let writer_diarization = if loopback_rx.is_some() {
            params.diarization.as_ref().map(|d| {
                (
                    d.saved_speakers.clone(),
                    d.threshold,
                    d.last_speakers_path.clone(),
                    d.label_file_path.clone(),
                )
            })
        } else {
            None
        };

        let loopback_asr_handle = if let Some(lb_rx) = loopback_rx {
            Some(spawn_meeting_asr_thread(
                "tinyquill-meeting-loopback",
                target_label.clone(),
                false,
                Arc::clone(&params.models),
                params.language,
                params.hotword_score,
                Arc::clone(&params.dictionary),
                lb_rx,
                utterance_tx,
                seq_counter,
                Arc::clone(&last_activity_ms),
                started_instant,
                params.diarization,
            )?)
        } else {
            drop(utterance_tx);
            None
        };

        let writer_path = output_path.clone();
        let writer_label = target_label.clone();
        let writer_idle = params.idle_stop_minutes;
        let writer_handle = thread::Builder::new()
            .name("tinyquill-meeting-writer".into())
            .spawn(move || {
                meeting_writer_main(
                    writer_path,
                    writer_label,
                    started_local,
                    started_instant,
                    writer_idle,
                    last_activity_ms,
                    utterance_rx,
                    writer_diarization,
                    Box::new(on_idle_timeout),
                )
            })
            .map_err(|e| format!("failed to spawn meeting writer thread: {e}"))?;

        tracing::info!(
            "meeting recording started: target={} file={}",
            target_label,
            output_path.display()
        );

        Ok(Self {
            target_label,
            output_path,
            mic_sub_id,
            mic_detached: false,
            loopback,
            mic_tx: Some(mic_tx),
            mic_asr_handle: Some(mic_asr_handle),
            loopback_asr_handle,
            writer_handle: Some(writer_handle),
        })
    }

    pub fn target_label(&self) -> &str {
        &self.target_label
    }

    #[allow(dead_code)]
    pub fn output_path(&self) -> &Path {
        &self.output_path
    }

    /// Unsubscribe from the mic stream and close `mic_tx` so finalization can run off the UI thread.
    pub fn detach_mic(&mut self, mic: &MicCapture) {
        if !self.mic_detached {
            mic.unsubscribe(self.mic_sub_id);
            drop(self.mic_tx.take());
            self.mic_detached = true;
        }
    }

    /// Stop loopback capture, drain final ASR commits, and atomically rewrite the sorted `.md`.
    pub fn finish_stop(mut self) -> Result<PathBuf, String> {
        drop(self.mic_tx.take());
        if let Some(mut lb) = self.loopback.take() {
            lb.stop();
        }
        if let Some(h) = self.mic_asr_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.loopback_asr_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.writer_handle.take() {
            match h.join() {
                Ok(res) => res,
                Err(_) => Err("meeting writer thread panicked".to_string()),
            }
        } else {
            Ok(self.output_path.clone())
        }
    }

    /// Stop both capture streams, drain final ASR commits, and atomically rewrite the sorted `.md`.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn stop(mut self, mic: &MicCapture) -> Result<PathBuf, String> {
        self.detach_mic(mic);
        self.finish_stop()
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_meeting_asr_thread(
    name: &str,
    speaker: String,
    is_local_mic: bool,
    models: Arc<tinyasr::Models>,
    language: String,
    hotword_score: f32,
    dictionary: Arc<Dictionary>,
    audio_rx: Receiver<AudioChunk>,
    utterance_tx: Sender<MeetingUtterance>,
    seq_counter: Arc<AtomicU64>,
    last_activity_ms: Arc<AtomicU64>,
    started_instant: Instant,
    diarization: Option<MeetingDiarizationConfig>,
) -> Result<JoinHandle<()>, String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            run_meeting_asr_stream(
                speaker,
                is_local_mic,
                models,
                language,
                hotword_score,
                dictionary,
                audio_rx,
                utterance_tx,
                seq_counter,
                last_activity_ms,
                started_instant,
                diarization,
            );
        })
        .map_err(|e| format!("failed to spawn {name}: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_meeting_asr_stream(
    speaker: String,
    is_local_mic: bool,
    models: Arc<tinyasr::Models>,
    language: String,
    hotword_score: f32,
    dictionary: Arc<Dictionary>,
    audio_rx: Receiver<AudioChunk>,
    utterance_tx: Sender<MeetingUtterance>,
    seq_counter: Arc<AtomicU64>,
    last_activity_ms: Arc<AtomicU64>,
    started_instant: Instant,
    diarization: Option<MeetingDiarizationConfig>,
) {
    let mut session = match tinyasr::Session::new(&models, &language, tinyasr::Options::default()) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("meeting ASR Session::new({speaker}) failed: {e}");
            return;
        }
    };

    let hotwords = dictionary.decoder_hotwords();
    if !hotwords.is_empty() {
        let refs: Vec<&str> = hotwords.iter().map(String::as_str).collect();
        session.set_context_phrases(&refs, hotword_score);
    }

    let mut ring = diarization.as_ref().map(|_| AudioRingBuffer::new(30));
    let mut online_diarizer = diarization.as_ref().map(|d| {
        OnlineDiarizer::new(d.saved_speakers.clone(), d.threshold, speaker.clone())
    });

    let mut handle_events = |events: Vec<tinyasr::Event>, ring_ref: Option<&AudioRingBuffer>| {
        for ev in events {
            match ev {
                tinyasr::Event::Partial { open, tail } => {
                    if !open.is_empty() || !tail.is_empty() {
                        last_activity_ms.store(
                            started_instant.elapsed().as_millis() as u64,
                            Ordering::Relaxed,
                        );
                    }
                }
                tinyasr::Event::Commit(words) => {
                    if words.is_empty() {
                        continue;
                    }
                    last_activity_ms.store(
                        started_instant.elapsed().as_millis() as u64,
                        Ordering::Relaxed,
                    );
                    let offset_ms = (words[0].start.max(0.0) * 1000.0).round() as u64;
                    let end_offset_ms = words
                        .last()
                        .map(|w| (w.end.max(words[0].start).max(0.0) * 1000.0).round() as u64)
                        .unwrap_or(offset_ms);
                    let raw = join_words(&words);
                    let processed = dictionary.process(raw.trim());
                    let text = processed.text.trim().to_string();
                    if !text.is_empty() {
                        let (label, embedding) = if let (Some(dcfg), Some(diar)) =
                            (diarization.as_ref(), online_diarizer.as_mut())
                        {
                            let dur_ms = end_offset_ms.saturating_sub(offset_ms);
                            let emb = if dur_ms >= dcfg.min_diarization_ms
                                && let Some(rb) = ring_ref
                                && let Some(slice) = rb.slice_ms(offset_ms, end_offset_ms)
                            {
                                match dcfg.embedder.embed(&slice) {
                                    Ok(v) => Some(v),
                                    Err(e) => {
                                        tracing::debug!("diarization embed skipped: {e}");
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            let lbl = diar.assign_live(offset_ms, end_offset_ms, emb.as_deref());
                            (lbl, emb)
                        } else {
                            (speaker.clone(), None)
                        };
                        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
                        let _ = utterance_tx.send(MeetingUtterance {
                            offset_ms,
                            end_offset_ms,
                            seq,
                            speaker: label,
                            is_local_mic,
                            text,
                            embedding,
                        });
                    }
                }
                // Explicitly ignore `Event::Replace(_)` on `session.finish()`: when `tinypar` is
                // loaded, `tinyasr` emits `Commit(last)` followed by `Replace(all_words_combined)`,
                // which would collapse/duplicate per-utterance timestamps in Meeting Mode.
                tinyasr::Event::Replace(_) | tinyasr::Event::Eou { .. } => {}
            }
        }
    };

    while let Ok(chunk) = audio_rx.recv() {
        if chunk.samples_16k.is_empty() {
            continue;
        }
        if let Some(ref mut rb) = ring {
            rb.push(&chunk.samples_16k);
        }
        handle_events(session.push(&chunk.samples_16k), ring.as_ref());
    }

    handle_events(session.finish(), ring.as_ref());
}

type WriterDiarizationMeta = (Vec<SavedSpeaker>, f32, PathBuf, PathBuf);

#[allow(clippy::too_many_arguments)]
fn meeting_writer_main(
    output_path: PathBuf,
    target_label: String,
    started_local: DateTime<Local>,
    started_instant: Instant,
    idle_stop_minutes: u32,
    last_activity_ms: Arc<AtomicU64>,
    utterance_rx: Receiver<MeetingUtterance>,
    diarization_meta: Option<WriterDiarizationMeta>,
    on_idle_timeout: Box<dyn FnOnce() + Send>,
) -> Result<PathBuf, String> {
    let mut all_utterances: Vec<MeetingUtterance> = Vec::new();
    let mut append_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&output_path)
        .ok();
    let mut idle_cb = Some(on_idle_timeout);

    loop {
        match utterance_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(u) => {
                if let Some(ref mut f) = append_file {
                    let line = render_utterance_line(started_local, &u);
                    let _ = f.write_all(line.as_bytes());
                    let _ = f.flush();
                }
                all_utterances.push(u);
            }
            Err(RecvTimeoutError::Timeout) => {
                let now_ms = started_instant.elapsed().as_millis() as u64;
                let last_ms = last_activity_ms.load(Ordering::Relaxed);
                if is_idle_timed_out(idle_stop_minutes, now_ms, last_ms)
                    && let Some(cb) = idle_cb.take()
                {
                    tracing::info!(
                        "meeting idle timeout reached ({idle_stop_minutes} min); requesting stop"
                    );
                    cb();
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    drop(append_file);

    if let Some((saved_speakers, threshold, last_path, label_path)) = diarization_meta {
        let summaries = refine_remote_utterances(
            &mut all_utterances,
            &saved_speakers,
            threshold,
            &target_label,
        );
        if !summaries.is_empty() {
            let last = LastMeetingSpeakers {
                transcript_path: output_path.clone(),
                speakers: summaries,
            };
            if let Err(e) = last.save(&last_path) {
                tracing::warn!("failed to save last meeting speakers: {e}");
            }
            if let Err(e) = write_label_template(&label_path, &last) {
                tracing::warn!("failed to write label_speakers.txt: {e}");
            }
        }
    }

    let ended_local = Local::now();
    let final_md = render_meeting_markdown(started_local, ended_local, &target_label, &all_utterances);
    let tmp_path = output_path.with_extension("md.tmp");
    fs::write(&tmp_path, final_md)
        .map_err(|e| format!("failed to write {}: {e}", tmp_path.display()))?;
    fs::rename(&tmp_path, &output_path)
        .map_err(|e| format!("failed to finalize {}: {e}", output_path.display()))?;
    tracing::info!(
        "meeting transcript finalized: {} ({} utterances)",
        output_path.display(),
        all_utterances.len()
    );
    Ok(output_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn sanitize_slug_handles_spaces_punctuation_unicode_and_empty() {
        assert_eq!(sanitize_slug("Discord"), "discord");
        assert_eq!(sanitize_slug("Microsoft Teams (Work)"), "microsoft-teams-work");
        assert_eq!(sanitize_slug("  ---  "), "meeting");
        assert_eq!(sanitize_slug("日本語"), "meeting");
        assert_eq!(sanitize_slug("Zoom 6.0!"), "zoom-6-0");
    }

    #[test]
    fn unique_meeting_path_avoids_collisions() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_meeting_path_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let started = Local.with_ymd_and_hms(2026, 5, 10, 14, 30, 0).unwrap();

        let p1 = unique_meeting_path(&dir, started, "Discord");
        assert!(p1.ends_with("2026-05-10_14-30_discord.md"));
        fs::write(&p1, "first").unwrap();

        let p2 = unique_meeting_path(&dir, started, "Discord");
        assert!(p2.ends_with("2026-05-10_14-30_discord-2.md"));
        fs::write(&p2, "second").unwrap();

        let p3 = unique_meeting_path(&dir, started, "Discord");
        assert!(p3.ends_with("2026-05-10_14-30_discord-3.md"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_utterance_timestamp_handles_midnight_rollover() {
        let started = Local.with_ymd_and_hms(2026, 5, 10, 23, 59, 50).unwrap();
        assert_eq!(format_utterance_timestamp(started, 0), "[23:59:50]");
        assert_eq!(format_utterance_timestamp(started, 15_000), "[00:00:05]");
    }

    #[test]
    fn render_meeting_markdown_sorts_chronologically_with_seq_tiebreak() {
        let started = Local.with_ymd_and_hms(2026, 5, 10, 10, 0, 0).unwrap();
        let ended = Local.with_ymd_and_hms(2026, 5, 10, 10, 5, 30).unwrap();
        let utterances = vec![
            MeetingUtterance {
                offset_ms: 12_000,
                end_offset_ms: 13_500,
                seq: 3,
                speaker: "You".into(),
                is_local_mic: true,
                text: "Sounds good.".into(),
                embedding: None,
            },
            MeetingUtterance {
                offset_ms: 5_000,
                end_offset_ms: 7_000,
                seq: 2,
                speaker: "Discord".into(),
                is_local_mic: false,
                text: "Second at same offset.".into(),
                embedding: None,
            },
            MeetingUtterance {
                offset_ms: 5_000,
                end_offset_ms: 6_500,
                seq: 1,
                speaker: "You".into(),
                is_local_mic: true,
                text: "First at same offset.".into(),
                embedding: None,
            },
        ];

        let md = render_meeting_markdown(started, ended, "Discord", &utterances);
        assert!(md.contains("# Meeting Transcript — Discord"));
        assert!(md.contains("- **Duration:** 00:05:30"));
        let idx1 = md.find("[10:00:05] **You:** First at same offset.").unwrap();
        let idx2 = md.find("[10:00:05] **Discord:** Second at same offset.").unwrap();
        let idx3 = md.find("[10:00:12] **You:** Sounds good.").unwrap();
        assert!(idx1 < idx2 && idx2 < idx3);
        assert!(md.contains("*Transcribed locally by TinyQuill.*"));
    }

    #[test]
    fn idle_timeout_logic_respects_disabled_and_threshold() {
        assert!(!is_idle_timed_out(0, 999_999_999, 0));
        assert!(!is_idle_timed_out(15, 15 * 60_000 - 1, 0));
        assert!(is_idle_timed_out(15, 15 * 60_000, 0));
        assert!(is_idle_timed_out(15, 20 * 60_000, 2 * 60_000));
        assert!(!is_idle_timed_out(15, 20 * 60_000, 10 * 60_000));
    }

    #[test]
    fn list_recent_meetings_filters_md_and_respects_limit() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_recent_meetings_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("notes.txt"), "ignore me").unwrap();
        fs::write(dir.join("2026-05-01_10-00_discord.md"), "a").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(dir.join("2026-05-02_10-00_teams.md"), "b").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(dir.join("2026-05-03_10-00_zoom.md"), "c").unwrap();

        let recent = list_recent_meetings(&dir, 2);
        assert_eq!(recent.len(), 2);
        assert!(recent[0].ends_with("2026-05-03_10-00_zoom.md"));
        assert!(recent[1].ends_with("2026-05-02_10-00_teams.md"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_header_handles_mic_only_source() {
        let started = Local.with_ymd_and_hms(2026, 5, 10, 10, 0, 0).unwrap();
        let hdr = render_header(started, None, "Microphone");
        assert!(hdr.contains("- **Source:** Microphone\n"));
        assert!(!hdr.contains("Microphone + Microphone"));
    }
}
