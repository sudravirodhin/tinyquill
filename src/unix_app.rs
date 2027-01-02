use crate::asr::{DictationJob, DictationWorker, TranscriptOutcome};
use crate::audio::earcon::{Earcon, EarconPlayer};
use crate::audio::loopback::{self, LoopbackTarget};
use crate::audio::mic::{MicCapture, SubscriberId};
use crate::audio::AudioChunk;
use crate::config::{self, ConfigManager, MicMode};
use crate::diarization::SpeakerEmbedder;
use crate::dictionary::{DictionaryManager, SuggestionStore};
use crate::errors::MicErrorInfo;
use crate::history::HistoryStore;
use crate::meeting::{MeetingDiarizationConfig, MeetingRecorder, MeetingStartParams};
use crate::speakers::SpeakerStore;
use crate::{models, paste};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCommand {
    Toggle,
    Cancel,
    Status,
    StopDaemon,
}

pub fn parse_ipc_command(raw: &str) -> Option<IpcCommand> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "toggle" => Some(IpcCommand::Toggle),
        "cancel" => Some(IpcCommand::Cancel),
        "status" => Some(IpcCommand::Status),
        "stop-daemon" | "stop_daemon" | "quit" => Some(IpcCommand::StopDaemon),
        _ => None,
    }
}

pub fn format_ipc_command(cmd: IpcCommand) -> &'static str {
    match cmd {
        IpcCommand::Toggle => "toggle",
        IpcCommand::Cancel => "cancel",
        IpcCommand::Status => "status",
        IpcCommand::StopDaemon => "stop-daemon",
    }
}

pub fn default_socket_path() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime.is_empty()
    {
        return PathBuf::from(runtime).join("tinyquill.sock");
    }
    config::data_dir().join("tinyquill.sock")
}

pub fn send_ipc_command(cmd: IpcCommand, socket_override: Option<PathBuf>) -> Result<String, String> {
    let sock_path = socket_override.unwrap_or_else(default_socket_path);
    let mut stream = UnixStream::connect(&sock_path).map_err(|e| {
        format!(
            "TinyQuill daemon is not running at {} (start it with: tinyquill --daemon): {e}",
            sock_path.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    writeln!(stream, "{}", format_ipc_command(cmd))
        .map_err(|e| format!("failed to send IPC command: {e}"))?;
    let _ = stream.flush();
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|e| format!("failed to read IPC response: {e}"))?;
    Ok(resp.trim().to_string())
}

enum DaemonEvent {
    Ipc {
        cmd: IpcCommand,
        reply_tx: Sender<String>,
    },
    TailHoldElapsed {
        session_id: u64,
    },
    TranscriptDone {
        session_id: u64,
        result: Result<TranscriptOutcome, String>,
        duration_ms: u64,
    },
    MicError {
        session_id: u64,
        info: MicErrorInfo,
    },
}

enum DaemonSession {
    Idle,
    Recording {
        id: u64,
        mic_sub_id: SubscriberId,
        #[allow(dead_code)]
        audio_tx: Sender<AudioChunk>,
        cancel: Arc<AtomicBool>,
    },
    TailHold {
        id: u64,
        mic_sub_id: SubscriberId,
        #[allow(dead_code)]
        audio_tx: Sender<AudioChunk>,
        cancel: Arc<AtomicBool>,
    },
    Transcribing {
        id: u64,
    },
}

impl DaemonSession {
    fn status_label(&self) -> &'static str {
        match self {
            DaemonSession::Idle => "idle",
            DaemonSession::Recording { .. } => "listening",
            DaemonSession::TailHold { .. } | DaemonSession::Transcribing { .. } => "transcribing",
        }
    }
}

struct SocketGuard(PathBuf);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn run_daemon(no_paste: bool, socket_override: Option<PathBuf>) -> Result<(), String> {
    let sock_path = socket_override.unwrap_or_else(default_socket_path);
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            return Err(format!(
                "TinyQuill daemon is already running at {}",
                sock_path.display()
            ));
        }
        let _ = fs::remove_file(&sock_path);
    }
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }

    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))?;
    let _sock_guard = SocketGuard(sock_path.clone());

    let mut cfg_mgr = ConfigManager::load_or_create()?;
    let cfg = cfg_mgr.current().clone();
    let mut dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
    let mut suggestions = SuggestionStore::open(config::suggestions_path());
    suggestions.prune_known(&dict_mgr.current());
    let mut history = HistoryStore::open(config::history_path(), cfg.history_limit);
    let earcons = Arc::new(EarconPlayer::new(cfg.earcons.enabled, cfg.earcons.volume));

    let mdir = config::models_dir();
    eprintln!("Loading TinyASR models from {}...", mdir.display());
    let paths = models::ensure_models(&mdir, &cfg, |p| {
        if let Some(total) = p.total_bytes {
            let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
            eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
        }
        if p.done {
            eprintln!();
        }
    })?;
    let loaded = models::load_models(&paths, cfg.threads, cfg.enable_paragraphing)?;
    let worker = DictationWorker::new(loaded);
    let mic = MicCapture::new(cfg.mic_mode, cfg.pre_roll_ms);

    let (ev_tx, ev_rx) = mpsc::channel::<DaemonEvent>();
    let accept_tx = ev_tx.clone();
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_bg = Arc::clone(&shutdown);
    let _accept_thread = thread::Builder::new()
        .name("tinyquill-ipc-accept".into())
        .spawn(move || {
            for incoming in listener.incoming() {
                if shutdown_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = incoming else {
                    continue;
                };
                let mut reader = match stream.try_clone() {
                    Ok(cloned) => BufReader::new(cloned),
                    Err(_) => continue,
                };
                let mut writer = stream;
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let Some(cmd) = parse_ipc_command(&line) else {
                    let _ = writeln!(writer, "error: unknown command");
                    continue;
                };
                let (reply_tx, reply_rx) = mpsc::channel::<String>();
                if accept_tx
                    .send(DaemonEvent::Ipc { cmd, reply_tx })
                    .is_err()
                {
                    break;
                }
                let reply = reply_rx
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|_| "error: daemon busy".to_string());
                let _ = writeln!(writer, "{reply}");
                let _ = writer.flush();
                if cmd == IpcCommand::StopDaemon {
                    break;
                }
            }
        })
        .map_err(|e| format!("failed to spawn IPC listener thread: {e}"))?;

    println!("TinyQuill daemon ready (socket: {})", sock_path.display());
    println!("Bind an OS shortcut to: tinyquill --toggle");

    let mut session = DaemonSession::Idle;
    let mut next_id = 1u64;

    while let Ok(ev) = ev_rx.recv() {
        match ev {
            DaemonEvent::Ipc { cmd, reply_tx } => match cmd {
                IpcCommand::Status => {
                    let _ = reply_tx.send(session.status_label().to_string());
                }
                IpcCommand::Cancel => {
                    let old = std::mem::replace(&mut session, DaemonSession::Idle);
                    match old {
                        DaemonSession::Recording {
                            mic_sub_id, cancel, ..
                        }
                        | DaemonSession::TailHold {
                            mic_sub_id, cancel, ..
                        } => {
                            cancel.store(true, Ordering::Relaxed);
                            mic.unsubscribe(mic_sub_id);
                            earcons.play(Earcon::Cancel);
                        }
                        other => session = other,
                    }
                    let _ = reply_tx.send(session.status_label().to_string());
                }
                IpcCommand::StopDaemon => {
                    let old = std::mem::replace(&mut session, DaemonSession::Idle);
                    if let DaemonSession::Recording {
                        mic_sub_id, cancel, ..
                    }
                    | DaemonSession::TailHold {
                        mic_sub_id, cancel, ..
                    } = old
                    {
                        cancel.store(true, Ordering::Relaxed);
                        mic.unsubscribe(mic_sub_id);
                    }
                    shutdown.store(true, Ordering::Relaxed);
                    let _ = reply_tx.send("stopping".to_string());
                    break;
                }
                IpcCommand::Toggle => match &session {
                    DaemonSession::Idle => {
                        reload_unix_config(&mut cfg_mgr, &mut dict_mgr, &mut suggestions, &earcons, &mic);
                        let id = next_id;
                        next_id = next_id.wrapping_add(1);
                        let (audio_tx, audio_rx) = mpsc::channel();
                        let cancel = Arc::new(AtomicBool::new(false));
                        let use_pre_roll = cfg_mgr.current().mic_mode == MicMode::WarmPreRoll;
                        let err_tx = ev_tx.clone();
                        let ready_earcons = Arc::clone(&earcons);
                        let mic_sub_id = mic.subscribe(
                            audio_tx.clone(),
                            use_pre_roll,
                            move || ready_earcons.play(Earcon::Ready),
                            move |info| {
                                let _ = err_tx.send(DaemonEvent::MicError { session_id: id, info });
                            },
                        );
                        let done_tx = ev_tx.clone();
                        worker.submit(DictationJob {
                            audio_rx,
                            language: cfg_mgr.current().language.clone(),
                            hotword_score: cfg_mgr.current().hotword_score,
                            trailing_ellipsis: cfg_mgr.current().trailing_ellipsis,
                            dictionary: dict_mgr.current(),
                            cancel: Arc::clone(&cancel),
                            on_preview: Box::new(|_| {}),
                            on_done: Box::new(move |result, duration_ms| {
                                let _ = done_tx.send(DaemonEvent::TranscriptDone {
                                    session_id: id,
                                    result,
                                    duration_ms,
                                });
                            }),
                        });
                        session = DaemonSession::Recording {
                            id,
                            mic_sub_id,
                            audio_tx,
                            cancel,
                        };
                        let _ = reply_tx.send("listening".to_string());
                    }
                    DaemonSession::Recording { .. } => {
                        let old = std::mem::replace(&mut session, DaemonSession::Idle);
                        if let DaemonSession::Recording {
                            id,
                            mic_sub_id,
                            audio_tx,
                            cancel,
                        } = old
                        {
                            let hold_ms = cfg_mgr.current().tail_hold_ms;
                            if hold_ms == 0 {
                                mic.unsubscribe(mic_sub_id);
                                drop(audio_tx);
                                session = DaemonSession::Transcribing { id };
                            } else {
                                session = DaemonSession::TailHold {
                                    id,
                                    mic_sub_id,
                                    audio_tx,
                                    cancel,
                                };
                                let tx = ev_tx.clone();
                                let _ = thread::Builder::new()
                                    .name("tinyquill-tail-hold".into())
                                    .spawn(move || {
                                        thread::sleep(Duration::from_millis(hold_ms as u64));
                                        let _ = tx.send(DaemonEvent::TailHoldElapsed { session_id: id });
                                    });
                            }
                        }
                        let _ = reply_tx.send("transcribing".to_string());
                    }
                    DaemonSession::TailHold { .. } | DaemonSession::Transcribing { .. } => {
                        let _ = reply_tx.send("transcribing".to_string());
                    }
                },
            },
            DaemonEvent::TailHoldElapsed { session_id } => {
                if matches!(session, DaemonSession::TailHold { id, .. } if id == session_id) {
                    let old = std::mem::replace(&mut session, DaemonSession::Idle);
                    if let DaemonSession::TailHold {
                        id,
                        mic_sub_id,
                        audio_tx,
                        ..
                    } = old
                    {
                        mic.unsubscribe(mic_sub_id);
                        drop(audio_tx);
                        session = DaemonSession::Transcribing { id };
                    }
                }
            }
            DaemonEvent::MicError { session_id, info } => {
                tracing::error!("mic error (session {session_id}): {}", info.raw);
                eprintln!("mic error: {}", info.pill_message());
                let matches_active = matches!(
                    session,
                    DaemonSession::Recording { id, .. } | DaemonSession::TailHold { id, .. } if id == session_id
                );
                if matches_active {
                    let old = std::mem::replace(&mut session, DaemonSession::Idle);
                    if let DaemonSession::Recording {
                        mic_sub_id, cancel, ..
                    }
                    | DaemonSession::TailHold {
                        mic_sub_id, cancel, ..
                    } = old
                    {
                        cancel.store(true, Ordering::Relaxed);
                        mic.unsubscribe(mic_sub_id);
                        earcons.play(Earcon::Cancel);
                    }
                }
            }
            DaemonEvent::TranscriptDone {
                session_id,
                result,
                duration_ms,
            } => {
                if matches!(session, DaemonSession::Transcribing { id } if id == session_id) {
                    session = DaemonSession::Idle;
                }
                handle_transcript_done(
                    result,
                    duration_ms,
                    no_paste,
                    &cfg_mgr,
                    &mut history,
                    &mut suggestions,
                    &earcons,
                );
            }
        }
    }

    Ok(())
}

pub fn run_interactive_dictate(no_paste: bool) -> Result<(), String> {
    let mut cfg_mgr = ConfigManager::load_or_create()?;
    let cfg = cfg_mgr.current().clone();
    let mut dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
    let mut suggestions = SuggestionStore::open(config::suggestions_path());
    suggestions.prune_known(&dict_mgr.current());
    let mut history = HistoryStore::open(config::history_path(), cfg.history_limit);
    let earcons = Arc::new(EarconPlayer::new(cfg.earcons.enabled, cfg.earcons.volume));

    let mdir = config::models_dir();
    let paths = models::ensure_models(&mdir, &cfg, |p| {
        if let Some(total) = p.total_bytes {
            let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
            eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
        }
        if p.done {
            eprintln!();
        }
    })?;
    let loaded = models::load_models(&paths, cfg.threads, cfg.enable_paragraphing)?;
    let worker = DictationWorker::new(loaded);
    let mic = MicCapture::new(cfg.mic_mode, cfg.pre_roll_ms);

    println!("TinyQuill interactive dictation (experimental)");
    println!("Press Enter to start/stop recording, or type 'q' + Enter to quit.");

    let stdin = io::stdin();
    let mut line = String::new();
    let mut seq = 1u64;

    loop {
        line.clear();
        if stdin.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            break;
        }
        if line.trim().eq_ignore_ascii_case("q") {
            break;
        }

        reload_unix_config(&mut cfg_mgr, &mut dict_mgr, &mut suggestions, &earcons, &mic);
        let id = seq;
        seq = seq.wrapping_add(1);
        let (audio_tx, audio_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel::<(Result<TranscriptOutcome, String>, u64)>();
        let cancel = Arc::new(AtomicBool::new(false));
        let ready_earcons = Arc::clone(&earcons);

        let sub_id = mic.subscribe(
            audio_tx.clone(),
            cfg_mgr.current().mic_mode == MicMode::WarmPreRoll,
            move || ready_earcons.play(Earcon::Ready),
            move |info| {
                tracing::error!("mic error (session {id}): {}", info.raw);
                eprintln!("\nmic error: {}", info.pill_message());
            },
        );

        worker.submit(DictationJob {
            audio_rx,
            language: cfg_mgr.current().language.clone(),
            hotword_score: cfg_mgr.current().hotword_score,
            trailing_ellipsis: cfg_mgr.current().trailing_ellipsis,
            dictionary: dict_mgr.current(),
            cancel: Arc::clone(&cancel),
            on_preview: Box::new(|text| {
                let tail: String = text.chars().rev().take(64).collect::<Vec<_>>().into_iter().rev().collect();
                eprint!("\rListening: {tail:<64}");
                let _ = io::stderr().flush();
            }),
            on_done: Box::new(move |result, duration_ms| {
                let _ = done_tx.send((result, duration_ms));
            }),
        });

        eprint!("Listening... press Enter to stop.");
        let _ = io::stderr().flush();
        line.clear();
        let _ = stdin.read_line(&mut line);

        let hold_ms = cfg_mgr.current().tail_hold_ms;
        if hold_ms > 0 {
            thread::sleep(Duration::from_millis(hold_ms as u64));
        }
        mic.unsubscribe(sub_id);
        drop(audio_tx);
        eprintln!("\rFinalizing...{:60}", "");

        match done_rx.recv_timeout(Duration::from_secs(30)) {
            Ok((res, duration_ms)) => {
                handle_transcript_done(
                    res,
                    duration_ms,
                    no_paste,
                    &cfg_mgr,
                    &mut history,
                    &mut suggestions,
                    &earcons,
                );
            }
            Err(_) => {
                cancel.store(true, Ordering::Relaxed);
                eprintln!("Timed out waiting for final transcript.");
            }
        }
    }
    Ok(())
}

pub fn run_cli_meeting(target_arg: Option<&str>, mic_only: bool) -> Result<(), String> {
    let cfg_mgr = ConfigManager::load_or_create()?;
    let cfg = cfg_mgr.current().clone();
    let dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
    let earcons = EarconPlayer::new(cfg.earcons.enabled, cfg.earcons.volume);

    let target: Option<LoopbackTarget> = if mic_only
        || target_arg.is_some_and(|t| t.eq_ignore_ascii_case("mic-only") || t.eq_ignore_ascii_case("mic"))
    {
        None
    } else if cfg!(target_os = "macos") {
        if target_arg.is_some() {
            eprintln!("Note: macOS loopback capture is not yet implemented; recording microphone only.");
        }
        None
    } else {
        match target_arg.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) if s.eq_ignore_ascii_case("system") => Some(LoopbackTarget::SystemAudio),
            Some(query) => {
                let apps = loopback::list_audio_apps().unwrap_or_default();
                let q = query.to_ascii_lowercase();
                if let Some(found) = apps
                    .into_iter()
                    .find(|a| a.label.to_ascii_lowercase().contains(&q) || a.exe_name.to_ascii_lowercase().contains(&q))
                {
                    Some(LoopbackTarget::Process(found))
                } else {
                    return Err(format!("no running audio app matched \"{query}\" (run --list-audio-apps or use --target system / --mic-only)"));
                }
            }
            None => None,
        }
    };

    let mdir = config::models_dir();
    let paths = models::ensure_models(&mdir, &cfg, |_| {})?;
    let loaded = models::load_models(&paths, cfg.threads, cfg.enable_paragraphing)?;
    let mic = MicCapture::new(cfg.mic_mode, cfg.pre_roll_ms);
    let output_dir = config::meetings_output_dir(&cfg);

    let (stop_tx, stop_rx) = mpsc::channel::<String>();
    let idle_tx = stop_tx.clone();
    let err_tx = stop_tx.clone();
    let diarization = if target.is_some() && cfg.meetings.diarization {
        match models::ensure_speaker_model(&mdir, |p| {
            if let Some(total) = p.total_bytes {
                let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
            }
            if p.done {
                eprintln!();
            }
        })
        .and_then(|p| SpeakerEmbedder::load(&p))
        {
            Ok(emb) => {
                let store = SpeakerStore::open(config::speakers_path());
                Some(MeetingDiarizationConfig {
                    embedder: emb,
                    saved_speakers: store.speakers().to_vec(),
                    threshold: cfg.meetings.diarization_threshold,
                    min_diarization_ms: cfg.meetings.min_diarization_ms as u64,
                    last_speakers_path: config::last_meeting_speakers_path(),
                    label_file_path: config::label_speakers_path(),
                })
            }
            Err(e) => {
                eprintln!("Note: speaker diarization unavailable ({e}); continuing without speaker separation.");
                None
            }
        }
    } else {
        None
    };

    let recorder = MeetingRecorder::start(
        MeetingStartParams {
            models: loaded,
            language: cfg.language,
            hotword_score: cfg.hotword_score,
            dictionary: dict_mgr.current(),
            output_dir,
            idle_stop_minutes: cfg.meetings.idle_stop_minutes,
            target,
            diarization,
        },
        &mic,
        move || {
            let _ = idle_tx.send("idle timeout reached".to_string());
        },
        move |err| {
            let _ = err_tx.send(format!("meeting error: {err}"));
        },
    )?;

    earcons.play(Earcon::Ready);
    println!(
        "Recording meeting ({}) -> {}",
        recorder.target_label(),
        recorder.output_path().display()
    );
    println!("Press Enter to stop and save...");

    let enter_tx = stop_tx;
    let _ = thread::Builder::new()
        .name("tinyquill-meeting-stdin".into())
        .spawn(move || {
            let mut buf = String::new();
            let _ = io::stdin().read_line(&mut buf);
            let _ = enter_tx.send("stopped by user".to_string());
        });

    let reason = loop {
        match stop_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(msg) => break msg,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break "stopped".to_string(),
        }
    };

    let saved = recorder.stop(&mic)?;
    earcons.play(Earcon::Done);
    println!("Saved ({reason}): {}", saved.display());
    Ok(())
}

fn reload_unix_config(
    cfg_mgr: &mut ConfigManager,
    dict_mgr: &mut DictionaryManager,
    suggestions: &mut SuggestionStore,
    earcons: &EarconPlayer,
    mic: &MicCapture,
) {
    let old = cfg_mgr.current().clone();
    match cfg_mgr.reload_if_changed() {
        Ok(true) => {
            let new_cfg = cfg_mgr.current();
            if old.earcons != new_cfg.earcons {
                earcons.update(new_cfg.earcons.enabled, new_cfg.earcons.volume);
            }
            if old.mic_mode != new_cfg.mic_mode || old.pre_roll_ms != new_cfg.pre_roll_ms {
                mic.set_mode(new_cfg.mic_mode, new_cfg.pre_roll_ms);
            }
            if old.hotwords != new_cfg.hotwords || old.replacements != new_cfg.replacements {
                if let Ok(()) = dict_mgr.force_reload(new_cfg) {
                    suggestions.prune_known(&dict_mgr.current());
                }
            }
        }
        Ok(false) => {}
        Err(e) => tracing::warn!("config reload failed: {e}"),
    }
    if dict_mgr.reload_if_changed(cfg_mgr.current()) {
        suggestions.prune_known(&dict_mgr.current());
    }
}

fn handle_transcript_done(
    result: Result<TranscriptOutcome, String>,
    duration_ms: u64,
    no_paste: bool,
    cfg_mgr: &ConfigManager,
    history: &mut HistoryStore,
    suggestions: &mut SuggestionStore,
    earcons: &EarconPlayer,
) {
    match result {
        Ok(outcome) if !outcome.text.is_empty() => {
            let _ = suggestions.record_many(&outcome.suggestions);
            let _ = history.record(&outcome.text, duration_ms);
            println!("{}", outcome.text);
            if !no_paste {
                if let Err(e) = paste::paste_text(&outcome.text, &cfg_mgr.current().paste) {
                    tracing::warn!("paste/clipboard failed: {e}");
                    eprintln!("warning: {e}");
                }
            }
            earcons.play(Earcon::Done);
        }
        Ok(outcome) => {
            let _ = suggestions.record_many(&outcome.suggestions);
            tracing::info!("empty transcript ({duration_ms} ms)");
        }
        Err(e) => {
            tracing::error!("transcription failed: {e}");
            eprintln!("error: {e}");
            earcons.play(Earcon::Cancel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_command_roundtrip_and_unknown_rejection() {
        for cmd in [
            IpcCommand::Toggle,
            IpcCommand::Cancel,
            IpcCommand::Status,
            IpcCommand::StopDaemon,
        ] {
            let wire = format_ipc_command(cmd);
            assert_eq!(parse_ipc_command(wire), Some(cmd));
            assert_eq!(parse_ipc_command(&format!("  {} \n", wire.to_uppercase())), Some(cmd));
        }
        assert_eq!(parse_ipc_command("stop_daemon"), Some(IpcCommand::StopDaemon));
        assert_eq!(parse_ipc_command("unknown"), None);
        assert_eq!(parse_ipc_command(""), None);
    }

    #[test]
    fn unix_socket_roundtrip_temp_path() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_ipc_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join("test.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        let _guard = SocketGuard(sock_path.clone());

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(parse_ipc_command(&line), Some(IpcCommand::Status));
            writeln!(stream, "idle").unwrap();
            stream.flush().unwrap();
        });

        let reply = send_ipc_command(IpcCommand::Status, Some(sock_path)).unwrap();
        assert_eq!(reply, "idle");
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
