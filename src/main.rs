#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod asr;
mod audio;
mod config;
mod diarization;
mod dictionary;
mod history;
mod hotkey;
mod meeting;
mod models;
mod overlay;
mod paste;
mod speakers;
mod startup;
mod tray;

use asr::{DictationJob, DictationWorker, TranscriptOutcome};
use audio::earcon::{Earcon, EarconPlayer};
use audio::loopback::{self, AudioAppTarget, LoopbackTarget};
use audio::mic::{MicCapture, SubscriberId};
use audio::AudioChunk;
use config::{ConfigManager, MicMode, PillPosition};
use diarization::SpeakerEmbedder;
use dictionary::{AutoFix, DictionaryManager, SuggestionStore};
use history::HistoryStore;
use hotkey::{HotkeyAction, HotkeyHook};
use meeting::{MeetingDiarizationConfig, MeetingRecorder, MeetingStartParams};
use overlay::{OverlayPill, PillState};
use speakers::{LabelFileWatcher, LastMeetingSpeakers, SpeakerStore};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tray::{
    TrayIcon, TrayState, CMD_COPY_LAST, CMD_DISMISS_SUGGESTIONS, CMD_IGNORE_LAST_AUTOFIX,
    CMD_LABEL_LAST_SPEAKERS, CMD_MEETING_APP_BASE, CMD_MEETING_SYSTEM_AUDIO, CMD_OPEN_CONFIG,
    CMD_OPEN_DICTIONARY,
    CMD_OPEN_LOG, CMD_OPEN_MEETINGS_DIR, CMD_OPEN_MODELS, CMD_PILL_POS_BASE, CMD_QUIT,
    CMD_RECENT_BASE, CMD_RECENT_MEETING_BASE, CMD_SCAN_HISTORY, CMD_STOP_MEETING,
    CMD_SUGGESTION_BASE, CMD_TOGGLE_DICTATION, CMD_TOGGLE_EARCONS, CMD_TOGGLE_PRE_ROLL,
    CMD_TOGGLE_STARTUP, WM_TRAY_ICON,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, TranslateMessage, MSG, SW_SHOWNORMAL, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

const WM_APP_EVENT: u32 = WM_APP + 2;

enum AppEvent {
    HotkeyWake,
    DownloadProgress(String),
    ModelsReady(Result<Arc<tinyasr::Models>, String>),
    MicReady { session_id: u64, hands_free: bool },
    MicError { session_id: u64, error: String },
    Preview { session_id: u64, text: String },
    TailHoldElapsed { session_id: u64 },
    TranscriptDone { session_id: u64, result: Result<TranscriptOutcome, String>, duration_ms: u64 },
    MeetingToastExpired { generation: u64 },
    MeetingIdleStop,
    MeetingError(String),
    SpeakerModelReady {
        pending_target: LoopbackTarget,
        result: Result<Arc<SpeakerEmbedder>, String>,
    },
}

enum SessionState {
    Idle,
    Recording {
        id: u64,
        hands_free: bool,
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

struct AppState {
    cfg_mgr: ConfigManager,
    models_dir: PathBuf,
    dict_mgr: DictionaryManager,
    suggestions: SuggestionStore,
    last_autofix: Option<AutoFix>,
    history: HistoryStore,
    earcons: Arc<EarconPlayer>,
    mic: MicCapture,
    hotkey: HotkeyHook,
    overlay: OverlayPill,
    tray: TrayIcon,
    models: Option<Arc<tinyasr::Models>>,
    worker: Option<DictationWorker>,
    meeting: Option<MeetingRecorder>,
    speaker_embedder: Option<Arc<SpeakerEmbedder>>,
    speaker_model_loading: bool,
    label_watcher: LabelFileWatcher,
    toast_gen: u64,
    cached_audio_apps: Vec<AudioAppTarget>,
    cached_recent_meetings: Vec<PathBuf>,
    session: SessionState,
    next_session_id: u64,
    event_tx: Sender<AppEvent>,
    event_rx: Receiver<AppEvent>,
    hwnd: HWND,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
        init_cli_logging();
        if let Err(e) = run_cli(&args) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }

    init_file_logging();

    // Ensure only one tray instance runs per user session.
    let _mutex = unsafe {
        let name = wide("Local\\TinyQuillSingleInstance");
        let h = CreateMutexW(None, true, PCWSTR(name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            tracing::info!("TinyQuill is already running; exiting duplicate instance");
            return;
        }
        h.ok()
    };

    if let Err(e) = run_tray_app() {
        tracing::error!("fatal error: {e}");
        std::process::exit(1);
    }
}

fn init_cli_logging() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .try_init();
}

fn init_file_logging() {
    let path = config::log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(file)
            .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
            .try_init();
    }
}

fn run_cli(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "--help" | "-h" => {
            println!("TinyQuill — offline Windows dictation powered by TinyASR");
            println!("Usage:");
            println!("  tinyquill.exe                    Launch system tray app");
            println!("  tinyquill.exe --download-models [--with-diarization]");
            println!("  tinyquill.exe --transcribe-wav <path>");
            println!("  tinyquill.exe --scan-suggestions Scan history.jsonl for near-miss suggestions");
            println!("  tinyquill.exe --list-audio-apps  List active Windows render audio sessions");
            println!("  tinyquill.exe --label-speaker <\"Speaker 1\"> <\"Name\">");
            println!("  tinyquill.exe --enroll-speaker <\"Name\"> <path.wav>");
            println!("  tinyquill.exe --list-speakers    List saved speaker voiceprints");
            println!("  tinyquill.exe --forget-speaker <\"Name\">");
            println!("  tinyquill.exe --smoke-check      Verify config, earcons, and model load");
            Ok(())
        }
        "--download-models" => {
            let with_diarization = args.iter().any(|a| a == "--with-diarization");
            let (cfg, cfg_path) = config::load_or_create()?;
            let mdir = config::models_dir();
            println!("Config: {}", cfg_path.display());
            println!("Models dir: {}", mdir.display());
            let paths = models::ensure_models(&mdir, &cfg, |p| {
                if let Some(total) = p.total_bytes {
                    let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                    eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
                } else {
                    eprint!("\rDownloading {}: {:.2} MiB   ", p.file_name, p.bytes_downloaded as f64 / 1_048_576.0);
                }
                if p.done {
                    eprintln!();
                }
            })?;
            println!("ASR model: {}", paths.asr.display());
            println!("VAD model: {}", paths.vad.display());
            if let Some(para) = paths.para {
                println!("Paragraph model: {}", para.display());
            }
            if with_diarization {
                let spk_path = models::ensure_speaker_model(&mdir, |p| {
                    if let Some(total) = p.total_bytes {
                        let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                        eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
                    } else {
                        eprint!("\rDownloading {}: {:.2} MiB   ", p.file_name, p.bytes_downloaded as f64 / 1_048_576.0);
                    }
                    if p.done {
                        eprintln!();
                    }
                })?;
                println!("Speaker model: {}", spk_path.display());
            }
            Ok(())
        }
        "--label-speaker" => {
            let old_label = args
                .get(1)
                .ok_or_else(|| "missing current speaker label (e.g., \"Speaker 1\")".to_string())?;
            let new_name = args
                .get(2)
                .ok_or_else(|| "missing new speaker name after label".to_string())?;
            let mut store = SpeakerStore::open(config::speakers_path());
            let last_path = config::last_meeting_speakers_path();
            let applied = speakers::apply_speaker_labels(
                &mut store,
                &last_path,
                &[(old_label.clone(), new_name.clone())],
            )?;
            if applied.is_empty() {
                return Err(format!(
                    "speaker \"{old_label}\" not found in last diarized meeting ({})",
                    last_path.display()
                ));
            }
            if let Some(updated) = LastMeetingSpeakers::load(&last_path) {
                let _ = speakers::write_label_template(&config::label_speakers_path(), &updated);
            }
            for (from, to, lines) in applied {
                println!("Saved voiceprint \"{to}\" and updated {lines} line(s) (\"{from}\" -> \"{to}\")");
            }
            Ok(())
        }
        "--enroll-speaker" => {
            let name = args
                .get(1)
                .ok_or_else(|| "missing speaker name after --enroll-speaker".to_string())?;
            let wav_path = args
                .get(2)
                .ok_or_else(|| "missing WAV file path after speaker name".to_string())?;
            let bytes = fs::read(wav_path)
                .map_err(|e| format!("failed to read {wav_path}: {e}"))?;
            let (samples_16k, dur_s) = asr::decode_wav_to_16k_mono(&bytes)?;
            let spk_path = models::ensure_speaker_model(&config::models_dir(), |p| {
                if let Some(total) = p.total_bytes {
                    let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                    eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
                }
                if p.done {
                    eprintln!();
                }
            })?;
            let embedder = SpeakerEmbedder::load(&spk_path)?;
            let emb = embedder.embed(&samples_16k)?;
            let mut store = SpeakerStore::open(config::speakers_path());
            store.upsert(name, emb, 1)?;
            println!("Enrolled speaker \"{name}\" from {wav_path} ({dur_s:.2}s)");
            Ok(())
        }
        "--list-speakers" => {
            let store = SpeakerStore::open(config::speakers_path());
            if store.speakers().is_empty() {
                println!("No saved speaker voiceprints yet.");
            } else {
                println!("Saved speakers ({}):", store.speakers().len());
                for s in store.speakers() {
                    println!(
                        "  {} (dim={}, samples={})",
                        s.name,
                        s.embedding.len(),
                        s.sample_count
                    );
                }
            }
            Ok(())
        }
        "--forget-speaker" => {
            let name = args
                .get(1)
                .ok_or_else(|| "missing speaker name after --forget-speaker".to_string())?;
            let mut store = SpeakerStore::open(config::speakers_path());
            if store.forget(name)? {
                println!("Removed saved speaker \"{name}\".");
            } else {
                println!("Speaker \"{name}\" was not found.");
            }
            Ok(())
        }
        "--transcribe-wav" => {
            let wav_path = args
                .get(1)
                .ok_or_else(|| "missing WAV file path after --transcribe-wav".to_string())?;
            let (cfg, _) = config::load_or_create()?;
            let dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
            let dict = dict_mgr.current();
            let mdir = config::models_dir();
            let paths = models::ensure_models(&mdir, &cfg, |_| {})?;
            let loaded = models::load_models(&paths, cfg.threads, cfg.enable_paragraphing)?;
            let res = asr::transcribe_wav_file(
                &loaded,
                &cfg.language,
                Path::new(wav_path),
                Some(&dict),
                cfg.hotword_score,
            )?;
            println!("{}", res.text);
            println!(
                "audio={:.2}s elapsed={}ms rtf={:.4}",
                res.audio_duration_s, res.elapsed_ms, res.rtf
            );
            Ok(())
        }
        "--scan-suggestions" => {
            let (cfg, _) = config::load_or_create()?;
            let dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
            let dict = dict_mgr.current();
            let entries = HistoryStore::load_all(&config::history_path());
            let (fixes, suggs) = dictionary::scan_history(&dict, &entries);
            let mut store = SuggestionStore::open(config::suggestions_path());
            store.prune_known(&dict);
            store.record_from_scan(&suggs);
            println!(
                "Scanned {} history entries (dictionary={}): {} auto-fixable, {} near-miss suggestions ({} pending total)",
                entries.len(),
                dict_mgr.path().display(),
                fixes.len(),
                suggs.len(),
                store.items().len()
            );
            for item in store.items().iter().take(20) {
                println!("  \"{}\" -> \"{}\" ({}x)", item.heard, item.suggested, item.count);
            }
            Ok(())
        }
        "--list-audio-apps" => {
            let apps = loopback::list_audio_apps()?;
            if apps.is_empty() {
                println!("No active render audio sessions found.");
            } else {
                println!("Audio apps ({}):", apps.len());
                for app in apps {
                    let state = if app.active { "active" } else { "inactive" };
                    println!("  [{}] {} (exe={}, root_pid={})", state, app.label, app.exe_name, app.pid);
                }
            }
            Ok(())
        }
        "--smoke-check" => {
            let (cfg, cfg_path) = config::load_or_create()?;
            let dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
            let earcons = EarconPlayer::new(cfg.earcons.enabled, cfg.earcons.volume);
            for e in [Earcon::Ready, Earcon::Locked, Earcon::Done, Earcon::Cancel] {
                if earcons.wav_bytes(e).len() <= 44 {
                    return Err(format!("earcon {e:?} synthesized empty WAV"));
                }
            }
            let mdir = config::models_dir();
            let paths = models::model_paths(&mdir, &cfg);
            let loaded = models::load_models(&paths, cfg.threads, cfg.enable_paragraphing)?;
            println!(
                "smoke-check ok: config={} dictionary={} langs={:?} chunk_ms={}",
                cfg_path.display(),
                dict_mgr.path().display(),
                loaded.langs(),
                loaded.chunk_ms()
            );
            Ok(())
        }
        other => Err(format!("unknown flag: {other} (try --help)")),
    }
}

fn post_event(hwnd: HWND, tx: &Sender<AppEvent>, ev: AppEvent) {
    let _ = tx.send(ev);
    unsafe {
        let _ = PostMessageW(hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
    }
}

fn run_tray_app() -> Result<(), String> {
    let cfg_mgr = ConfigManager::load_or_create()?;
    let cfg = cfg_mgr.current().clone();
    let mdir = config::models_dir();
    let dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
    let mut suggestions = SuggestionStore::open(config::suggestions_path());
    suggestions.prune_known(&dict_mgr.current());
    let history = HistoryStore::open(config::history_path(), cfg.history_limit);
    let earcons = Arc::new(EarconPlayer::new(cfg.earcons.enabled, cfg.earcons.volume));

    let class_name = wide("TinyQuillMessageWindow");
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(main_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("TinyQuill").as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("failed to create message window: {e}"))?
    };

    let tray = TrayIcon::create(hwnd, "TinyQuill — Starting...")?;
    let overlay = OverlayPill::create(&cfg.overlay)?;
    overlay.update(PillState::Downloading, "Loading TinyASR models...");

    let (event_tx, event_rx) = mpsc::channel();
    let mic = MicCapture::new(cfg.mic_mode, cfg.pre_roll_ms);

    let wake_tx = event_tx.clone();
    let hwnd_raw = hwnd.0 as isize;
    let hotkey = HotkeyHook::start(&cfg.hotkey, cfg.meetings.hotkey_enabled, move || {
        let h = HWND(hwnd_raw as *mut _);
        post_event(h, &wake_tx, AppEvent::HotkeyWake);
    });

    // Background model bootstrap so UI message pump stays responsive.
    let boot_tx = event_tx.clone();
    let boot_cfg = cfg.clone();
    let boot_mdir = mdir.clone();
    let boot_hwnd_raw = hwnd.0 as isize;
    thread::Builder::new()
        .name("tinyquill-bootstrap".into())
        .spawn(move || {
            let h = HWND(boot_hwnd_raw as *mut _);
            let res = (|| -> Result<Arc<tinyasr::Models>, String> {
                let paths = models::ensure_models(&boot_mdir, &boot_cfg, |p| {
                    let msg = if let Some(total) = p.total_bytes {
                        let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                        format!("Downloading {} ({pct:.0}%)", p.file_name)
                    } else {
                        format!("Downloading {}", p.file_name)
                    };
                    post_event(h, &boot_tx, AppEvent::DownloadProgress(msg));
                })?;
                post_event(
                    h,
                    &boot_tx,
                    AppEvent::DownloadProgress("Loading TinyASR models...".to_string()),
                );
                models::load_models(&paths, boot_cfg.threads, boot_cfg.enable_paragraphing)
            })();
            post_event(h, &boot_tx, AppEvent::ModelsReady(res));
        })
        .map_err(|e| format!("failed to spawn bootstrap thread: {e}"))?;

    APP.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            cfg_mgr,
            models_dir: mdir,
            dict_mgr,
            suggestions,
            last_autofix: None,
            history,
            earcons,
            mic,
            hotkey,
            overlay,
            tray,
            models: None,
            worker: None,
            meeting: None,
            speaker_embedder: None,
            speaker_model_loading: false,
            label_watcher: LabelFileWatcher::new(config::label_speakers_path()),
            toast_gen: 0,
            cached_audio_apps: Vec::new(),
            cached_recent_meetings: Vec::new(),
            session: SessionState::Idle,
            next_session_id: 1,
            event_tx,
            event_rx,
            hwnd,
        });
    });

    tracing::info!("TinyQuill tray app started");

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP.with(|cell| {
        *cell.borrow_mut() = None;
    });
    Ok(())
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_EVENT => {
            drain_events();
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let event = lparam.0 as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                show_tray_menu();
            }
            LRESULT(0)
        }
        WM_CLOSE | WM_DESTROY => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    stop_meeting(app, false);
                }
            });
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn drain_events() {
    APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(app) = borrow.as_mut() else {
            return;
        };
        let events: Vec<AppEvent> = app.event_rx.try_iter().collect();
        for ev in events {
            match ev {
                AppEvent::HotkeyWake => {
                    while let Some(act) = app.hotkey.try_recv() {
                        handle_hotkey_action(app, act);
                    }
                }
                AppEvent::DownloadProgress(msg) => {
                    app.tray.set_state(TrayState::Downloading, &format!("TinyQuill — {msg}"));
                    app.overlay.update(PillState::Downloading, msg);
                }
                AppEvent::ModelsReady(res) => match res {
                    Ok(loaded) => {
                        app.models = Some(Arc::clone(&loaded));
                        app.worker = Some(DictationWorker::new(loaded));
                        app.overlay.hide();
                        refresh_idle_tray_state(app);
                        tracing::info!("models ready");
                    }
                    Err(err) => {
                        tracing::error!("model initialization failed: {err}");
                        app.overlay.update(PillState::Downloading, format!("Error: {err}"));
                        app.tray
                            .set_state(TrayState::Downloading, "TinyQuill — Model error (see log)");
                    }
                },
                AppEvent::MicReady { session_id, hands_free } => {
                    if matches!(app.session, SessionState::Recording { id, .. } if id == session_id) {
                        app.earcons.play(if hands_free {
                            Earcon::Locked
                        } else {
                            Earcon::Ready
                        });
                        let label = if hands_free {
                            "Listening (Hands-Free)..."
                        } else {
                            "Listening..."
                        };
                        app.overlay.update(
                            if hands_free {
                                PillState::HandsFree
                            } else {
                                PillState::Listening
                            },
                            label,
                        );
                    }
                }
                AppEvent::MicError { session_id, error } => {
                    tracing::error!("mic error (session {session_id}): {error}");
                    let active_match = matches!(
                        app.session,
                        SessionState::Recording { id, .. } | SessionState::TailHold { id, .. } if id == session_id
                    );
                    if active_match {
                        app.hotkey.notify_manual_stop();
                        cancel_dictation(app, false);
                    }
                }
                AppEvent::Preview { session_id, text } => {
                    if app.cfg_mgr.current().overlay.show_live_preview
                        && let SessionState::Recording { id, hands_free, .. } = &app.session
                        && *id == session_id
                    {
                        let state = if *hands_free {
                            PillState::HandsFree
                        } else {
                            PillState::Listening
                        };
                        app.overlay.update(state, text);
                    }
                }
                AppEvent::TailHoldElapsed { session_id } => {
                    if matches!(app.session, SessionState::TailHold { id, .. } if id == session_id) {
                        finalize_session(app, session_id);
                    }
                }
                AppEvent::TranscriptDone { session_id, result, duration_ms } => {
                    if matches!(app.session, SessionState::Transcribing { id } if id == session_id) {
                        app.session = SessionState::Idle;
                        app.overlay.hide();
                        refresh_idle_tray_state(app);
                    }
                    match result {
                        Ok(outcome) if !outcome.text.is_empty() => {
                            if !outcome.auto_fixes.is_empty() {
                                for af in &outcome.auto_fixes {
                                    tracing::info!("auto-fixed \"{}\" -> \"{}\"", af.heard, af.replaced_with);
                                }
                                app.last_autofix = outcome.auto_fixes.last().cloned();
                            }
                            if app.suggestions.record_many(&outcome.suggestions) {
                                tracing::info!(
                                    "recorded {} near-miss suggestion(s)",
                                    outcome.suggestions.len()
                                );
                            }
                            let _ = app.history.record(&outcome.text, duration_ms);
                            if let Err(e) =
                                paste::paste_text(&outcome.text, &app.cfg_mgr.current().paste)
                            {
                                tracing::error!("paste failed: {e}");
                            }
                            app.earcons.play(Earcon::Done);
                            tracing::info!(
                                "transcribed {} chars in {} ms",
                                outcome.text.len(),
                                duration_ms
                            );
                        }
                        Ok(outcome) => {
                            let _ = app.suggestions.record_many(&outcome.suggestions);
                            tracing::info!("empty transcript ({duration_ms} ms)");
                        }
                        Err(e) => {
                            tracing::error!("transcription failed: {e}");
                            app.earcons.play(Earcon::Cancel);
                        }
                    }
                }
                AppEvent::MeetingToastExpired { generation } => {
                    if generation == app.toast_gen && matches!(app.session, SessionState::Idle) {
                        app.overlay.hide();
                    }
                }
                AppEvent::MeetingIdleStop => {
                    if app.meeting.is_some() {
                        stop_meeting(app, true);
                    }
                }
                AppEvent::MeetingError(err) => {
                    tracing::error!("meeting recording error: {err}");
                    if app.meeting.is_some() {
                        stop_meeting(app, true);
                    }
                }
                AppEvent::SpeakerModelReady {
                    pending_target,
                    result,
                } => {
                    app.speaker_model_loading = false;
                    let embedder = match result {
                        Ok(emb) => {
                            app.speaker_embedder = Some(Arc::clone(&emb));
                            Some(emb)
                        }
                        Err(e) => {
                            tracing::warn!(
                                "speaker diarization unavailable ({e}); continuing with app label"
                            );
                            None
                        }
                    };
                    if matches!(app.session, SessionState::Idle) {
                        app.overlay.hide();
                    }
                    start_meeting_with_embedder(app, pending_target, embedder);
                }
            }
        }
    });
}

fn handle_hotkey_action(app: &mut AppState, action: HotkeyAction) {
    match action {
        HotkeyAction::StartDictation { hands_free } => {
            if let SessionState::TailHold { id, .. } = app.session {
                finalize_session(app, id);
            }
            if matches!(app.session, SessionState::Idle | SessionState::Transcribing { .. }) {
                start_dictation(app, hands_free);
            }
        }
        HotkeyAction::FinishDictation => {
            finish_dictation(app);
        }
        HotkeyAction::CancelDictation { silent } => {
            cancel_dictation(app, silent);
        }
        HotkeyAction::ToggleMeeting => {
            toggle_meeting_hotkey(app);
        }
        HotkeyAction::SuppressStartMenu => {}
    }
}

fn reload_config_if_changed(app: &mut AppState) {
    let old_cfg = app.cfg_mgr.current().clone();
    match app.cfg_mgr.reload_if_changed() {
        Ok(false) => return,
        Err(e) => {
            tracing::warn!("config hot-reload failed (keeping previous config): {e}");
            return;
        }
        Ok(true) => {
            tracing::info!("reloaded {}", app.cfg_mgr.path().display());
        }
    }
    let new_cfg = app.cfg_mgr.current();
    if old_cfg.earcons != new_cfg.earcons {
        app.earcons
            .update(new_cfg.earcons.enabled, new_cfg.earcons.volume);
    }
    if old_cfg.overlay != new_cfg.overlay {
        app.overlay.set_layout(&new_cfg.overlay);
    }
    if old_cfg.hotkey != new_cfg.hotkey {
        app.hotkey.update_config(&new_cfg.hotkey);
    }
    if old_cfg.meetings.hotkey_enabled != new_cfg.meetings.hotkey_enabled {
        app.hotkey
            .set_meeting_hotkey_enabled(new_cfg.meetings.hotkey_enabled);
    }
    if old_cfg.mic_mode != new_cfg.mic_mode || old_cfg.pre_roll_ms != new_cfg.pre_roll_ms {
        app.mic.set_mode(new_cfg.mic_mode, new_cfg.pre_roll_ms);
    }
    if old_cfg.hotwords != new_cfg.hotwords || old_cfg.replacements != new_cfg.replacements {
        if let Err(e) = app.dict_mgr.force_reload(new_cfg) {
            tracing::warn!("failed to reload dictionary after config update: {e}");
        } else {
            app.suggestions.prune_known(&app.dict_mgr.current());
        }
    }
}

fn start_dictation(app: &mut AppState, hands_free: bool) {
    reload_config_if_changed(app);
    if app.worker.is_none() {
        tracing::info!("hotkey pressed before models finished loading");
        return;
    }
    let session_id = app.next_session_id;
    app.next_session_id = app.next_session_id.wrapping_add(1);

    let (audio_tx, audio_rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let use_pre_roll = app.cfg_mgr.current().mic_mode == MicMode::WarmPreRoll;

    let tray_state = if hands_free {
        TrayState::HandsFree
    } else {
        TrayState::Listening
    };
    app.tray.set_state(
        tray_state,
        if hands_free {
            "TinyQuill — Listening (Hands-Free)"
        } else {
            "TinyQuill — Listening"
        },
    );
    app.overlay.update(
        if hands_free {
            PillState::HandsFree
        } else {
            PillState::Listening
        },
        "Opening mic...",
    );

    let h_raw = app.hwnd.0 as isize;
    let tx_ready = app.event_tx.clone();
    let tx_err = app.event_tx.clone();
    let mic_sub_id = app.mic.subscribe(
        audio_tx.clone(),
        use_pre_roll,
        move || {
            let h = HWND(h_raw as *mut _);
            post_event(h, &tx_ready, AppEvent::MicReady { session_id, hands_free });
        },
        move |error| {
            let h = HWND(h_raw as *mut _);
            post_event(h, &tx_err, AppEvent::MicError { session_id, error });
        },
    );

    app.session = SessionState::Recording {
        id: session_id,
        hands_free,
        mic_sub_id,
        audio_tx,
        cancel: Arc::clone(&cancel),
    };

    if app.dict_mgr.reload_if_changed(app.cfg_mgr.current()) {
        app.suggestions.prune_known(&app.dict_mgr.current());
    }
    let language = app.cfg_mgr.current().language.clone();
    let hotword_score = app.cfg_mgr.current().hotword_score;
    let trailing_ellipsis = app.cfg_mgr.current().trailing_ellipsis;
    let tx_preview = app.event_tx.clone();
    let tx_done = app.event_tx.clone();
    if let Some(worker) = app.worker.as_ref() {
        worker.submit(DictationJob {
            audio_rx,
            language,
            hotword_score,
            trailing_ellipsis,
            dictionary: app.dict_mgr.current(),
            cancel,
            on_preview: Box::new(move |text| {
                let h = HWND(h_raw as *mut _);
                post_event(h, &tx_preview, AppEvent::Preview { session_id, text });
            }),
            on_done: Box::new(move |result, duration_ms| {
                let h = HWND(h_raw as *mut _);
                post_event(
                    h,
                    &tx_done,
                    AppEvent::TranscriptDone {
                        session_id,
                        result,
                        duration_ms,
                    },
                );
            }),
        });
    }
}

fn finish_dictation(app: &mut AppState) {
    let old = std::mem::replace(&mut app.session, SessionState::Idle);
    let SessionState::Recording {
        id,
        mic_sub_id,
        audio_tx,
        cancel,
        ..
    } = old
    else {
        app.session = old;
        return;
    };

    let hold_ms = app.cfg_mgr.current().tail_hold_ms;
    if hold_ms == 0 {
        app.session = SessionState::TailHold {
            id,
            mic_sub_id,
            audio_tx,
            cancel,
        };
        finalize_session(app, id);
        return;
    }

    // Keep `audio_tx` alive and mic open during tail hold so trailing syllables arrive before finish().
    app.session = SessionState::TailHold {
        id,
        mic_sub_id,
        audio_tx,
        cancel,
    };
    app.tray.set_state(TrayState::Transcribing, "TinyQuill — Finishing...");
    app.overlay.update(PillState::Transcribing, "Finishing...");

    let h_raw = app.hwnd.0 as isize;
    let tx = app.event_tx.clone();
    let spawn_res = thread::Builder::new()
        .name("tinyquill-tail-hold".into())
        .spawn(move || {
            thread::sleep(Duration::from_millis(hold_ms as u64));
            let h = HWND(h_raw as *mut _);
            post_event(h, &tx, AppEvent::TailHoldElapsed { session_id: id });
        });
    if spawn_res.is_err() {
        finalize_session(app, id);
    }
}

fn finalize_session(app: &mut AppState, session_id: u64) {
    let mic_sub_id = match app.session {
        SessionState::TailHold { id, mic_sub_id, .. } if id == session_id => mic_sub_id,
        _ => return,
    };
    app.mic.unsubscribe(mic_sub_id);
    // Moving to Transcribing drops `audio_tx`, closing the channel so ASR runs `session.finish()`.
    app.session = SessionState::Transcribing { id: session_id };
    app.tray.set_state(TrayState::Transcribing, "TinyQuill — Finalizing...");
    app.overlay.update(PillState::Transcribing, "Finalizing...");
}

fn cancel_dictation(app: &mut AppState, silent: bool) {
    let old = std::mem::replace(&mut app.session, SessionState::Idle);
    match old {
        SessionState::Recording {
            mic_sub_id, cancel, ..
        }
        | SessionState::TailHold {
            mic_sub_id, cancel, ..
        } => {
            cancel.store(true, Ordering::Relaxed);
            app.mic.unsubscribe(mic_sub_id);
            app.overlay.hide();
            refresh_idle_tray_state(app);
            if !silent {
                app.earcons.play(Earcon::Cancel);
            }
        }
        other => {
            app.session = other;
        }
    }
}

fn refresh_idle_tray_state(app: &AppState) {
    if let Some(m) = app.meeting.as_ref() {
        let tip = format!("TinyQuill — Recording Meeting ({})", m.target_label());
        app.tray.set_state(TrayState::Meeting, &tip);
    } else {
        let tip = format!(
            "TinyQuill — Ready ({})",
            app.cfg_mgr.current().hotkey.chord.display_label()
        );
        app.tray.set_state(TrayState::Idle, &tip);
    }
}

fn show_meeting_toast(app: &mut AppState, text: String) {
    if !matches!(app.session, SessionState::Idle) {
        return;
    }
    app.toast_gen = app.toast_gen.wrapping_add(1);
    let generation = app.toast_gen;
    app.overlay.update(PillState::MeetingToast, text);
    let h_raw = app.hwnd.0 as isize;
    let tx = app.event_tx.clone();
    let _ = thread::Builder::new()
        .name("tinyquill-toast".into())
        .spawn(move || {
            thread::sleep(Duration::from_millis(2500));
            let h = HWND(h_raw as *mut _);
            post_event(h, &tx, AppEvent::MeetingToastExpired { generation });
        });
}

fn toggle_meeting_hotkey(app: &mut AppState) {
    if app.meeting.is_some() {
        stop_meeting(app, true);
        return;
    }
    reload_config_if_changed(app);
    let apps = loopback::list_audio_apps().unwrap_or_default();
    let saved = app.cfg_mgr.current().meetings.default_target.as_deref();
    let target = loopback::select_default_target(&apps, saved);
    start_meeting(app, target);
}

fn check_and_apply_speaker_labels(app: &mut AppState) {
    let mut store = SpeakerStore::open(config::speakers_path());
    match app
        .label_watcher
        .check_and_apply(&mut store, &config::last_meeting_speakers_path())
    {
        Ok(applied) => {
            for (from, to, lines) in applied {
                tracing::info!(
                    "speaker label applied: \"{from}\" -> \"{to}\" ({lines} line(s) rewritten)"
                );
            }
        }
        Err(e) => {
            tracing::warn!("failed to apply label_speakers.txt: {e}");
        }
    }
}

fn start_meeting(app: &mut AppState, target: LoopbackTarget) {
    reload_config_if_changed(app);
    check_and_apply_speaker_labels(app);
    if app.meeting.is_some() || app.speaker_model_loading {
        return;
    }
    if app.models.is_none() {
        tracing::info!("meeting start requested before models finished loading");
        return;
    }
    if !app.cfg_mgr.current().meetings.diarization {
        start_meeting_with_embedder(app, target, None);
        return;
    }
    if let Some(emb) = app.speaker_embedder.as_ref().map(Arc::clone) {
        start_meeting_with_embedder(app, target, Some(emb));
        return;
    }

    // Lazily download/load the Apache-2.0 speaker model on a background thread so UI stays responsive.
    app.speaker_model_loading = true;
    let mdir = app.models_dir.clone();
    let h_raw = app.hwnd.0 as isize;
    let tx_done = app.event_tx.clone();
    let tx_prog = app.event_tx.clone();
    app.overlay
        .update(PillState::Downloading, "Loading speaker model...");
    let spawn_res = thread::Builder::new()
        .name("tinyquill-speaker-boot".into())
        .spawn(move || {
            let h = HWND(h_raw as *mut _);
            let res = (|| -> Result<Arc<SpeakerEmbedder>, String> {
                let path = models::ensure_speaker_model(&mdir, |p| {
                    let msg = if let Some(total) = p.total_bytes {
                        let pct = (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                        format!("Downloading speaker model ({pct:.0}%)")
                    } else {
                        "Downloading speaker model...".to_string()
                    };
                    post_event(h, &tx_prog, AppEvent::DownloadProgress(msg));
                })?;
                SpeakerEmbedder::load(&path)
            })();
            post_event(
                h,
                &tx_done,
                AppEvent::SpeakerModelReady {
                    pending_target: target,
                    result: res,
                },
            );
        });
    if spawn_res.is_err() {
        app.speaker_model_loading = false;
        app.overlay.hide();
    }
}

fn start_meeting_with_embedder(
    app: &mut AppState,
    target: LoopbackTarget,
    embedder: Option<Arc<SpeakerEmbedder>>,
) {
    if app.meeting.is_some() {
        return;
    }
    let Some(models) = app.models.as_ref().map(Arc::clone) else {
        return;
    };
    if app.dict_mgr.reload_if_changed(app.cfg_mgr.current()) {
        app.suggestions.prune_known(&app.dict_mgr.current());
    }

    let diarization = embedder.map(|emb| {
        let store = SpeakerStore::open(config::speakers_path());
        let cfg = &app.cfg_mgr.current().meetings;
        MeetingDiarizationConfig {
            embedder: emb,
            saved_speakers: store.speakers().to_vec(),
            threshold: cfg.diarization_threshold,
            min_diarization_ms: cfg.min_diarization_ms as u64,
            last_speakers_path: config::last_meeting_speakers_path(),
            label_file_path: config::label_speakers_path(),
        }
    });

    let output_dir = config::meetings_output_dir(app.cfg_mgr.current());
    let params = MeetingStartParams {
        models,
        language: app.cfg_mgr.current().language.clone(),
        hotword_score: app.cfg_mgr.current().hotword_score,
        dictionary: app.dict_mgr.current(),
        output_dir,
        idle_stop_minutes: app.cfg_mgr.current().meetings.idle_stop_minutes,
        target: target.clone(),
        diarization,
    };

    let h_raw = app.hwnd.0 as isize;
    let tx_idle = app.event_tx.clone();
    let tx_err = app.event_tx.clone();

    match MeetingRecorder::start(
        params,
        &app.mic,
        move || {
            let h = HWND(h_raw as *mut _);
            post_event(h, &tx_idle, AppEvent::MeetingIdleStop);
        },
        move |err| {
            let h = HWND(h_raw as *mut _);
            post_event(h, &tx_err, AppEvent::MeetingError(err));
        },
    ) {
        Ok(recorder) => {
            let label = recorder.target_label().to_string();
            app.meeting = Some(recorder);

            let key = target.config_key();
            if app.cfg_mgr.current().meetings.default_target.as_deref() != Some(key.as_str()) {
                app.cfg_mgr.current_mut().meetings.default_target = Some(key);
                if let Err(e) = app.cfg_mgr.save() {
                    tracing::warn!("failed to save default meeting target: {e}");
                }
            }

            if matches!(app.session, SessionState::Idle) {
                refresh_idle_tray_state(app);
            }
            app.earcons.play(Earcon::Ready);
            show_meeting_toast(app, format!("Recording: {label}"));
        }
        Err(err) => {
            tracing::error!("failed to start meeting recording: {err}");
            app.earcons.play(Earcon::Cancel);
            show_meeting_toast(app, format!("Meeting error: {err}"));
        }
    }
}

fn stop_meeting(app: &mut AppState, show_toast: bool) {
    let Some(recorder) = app.meeting.take() else {
        return;
    };
    let result = recorder.stop(&app.mic);
    if matches!(app.session, SessionState::Idle) {
        refresh_idle_tray_state(app);
    }
    match result {
        Ok(path) => {
            app.label_watcher.mark_current();
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("meeting.md")
                .to_string();
            if show_toast {
                app.earcons.play(Earcon::Done);
                show_meeting_toast(app, format!("Saved: {fname}"));
            }
        }
        Err(err) => {
            tracing::error!("failed to finalize meeting transcript: {err}");
            if show_toast {
                app.earcons.play(Earcon::Cancel);
                show_meeting_toast(app, format!("Save error: {err}"));
            }
        }
    }
}

fn show_tray_menu() {
    APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(app) = borrow.as_mut() else {
            return;
        };
        reload_config_if_changed(app);
        check_and_apply_speaker_labels(app);
        let is_recording = matches!(
            app.session,
            SessionState::Recording { .. } | SessionState::TailHold { .. }
        );
        let meeting_label = app.meeting.as_ref().map(|m| m.target_label().to_string());
        let status_owned = if app.worker.is_none() {
            "TinyQuill — Loading models...".to_string()
        } else if is_recording {
            "TinyQuill — Listening".to_string()
        } else if let Some(ref lbl) = meeting_label {
            format!("TinyQuill — Recording Meeting ({lbl})")
        } else {
            format!(
                "TinyQuill — Ready ({})",
                app.cfg_mgr.current().hotkey.chord.display_label()
            )
        };
        if app.dict_mgr.reload_if_changed(app.cfg_mgr.current()) {
            app.suggestions.prune_known(&app.dict_mgr.current());
        }
        if meeting_label.is_none() {
            app.cached_audio_apps = loopback::list_audio_apps().unwrap_or_default();
        }
        let meetings_dir = config::meetings_output_dir(app.cfg_mgr.current());
        app.cached_recent_meetings = meeting::list_recent_meetings(&meetings_dir, 10);
        let has_last_speakers = LastMeetingSpeakers::load(&config::last_meeting_speakers_path())
            .is_some_and(|l| !l.speakers.is_empty());

        let startup_enabled = startup::is_enabled();
        let recent = app.history.recent(10);
        let cmd = app.tray.show_menu(
            &status_owned,
            is_recording,
            app.models.is_some(),
            meeting_label.as_deref(),
            &app.cached_audio_apps,
            &app.cached_recent_meetings,
            has_last_speakers,
            app.cfg_mgr.current().mic_mode == MicMode::WarmPreRoll,
            app.cfg_mgr.current().earcons.enabled,
            startup_enabled,
            app.cfg_mgr.current().overlay.position,
            &recent,
            app.suggestions.items(),
            app.last_autofix.as_ref(),
        );
        let Some(cmd) = cmd else {
            return;
        };
        match cmd {
            CMD_TOGGLE_DICTATION => {
                if is_recording {
                    app.hotkey.notify_manual_stop();
                    finish_dictation(app);
                } else {
                    app.hotkey.notify_manual_start();
                    start_dictation(app, true);
                }
            }
            CMD_TOGGLE_PRE_ROLL => {
                let new_mode = match app.cfg_mgr.current().mic_mode {
                    MicMode::OpenOnPress => MicMode::WarmPreRoll,
                    MicMode::WarmPreRoll => MicMode::OpenOnPress,
                };
                app.cfg_mgr.current_mut().mic_mode = new_mode;
                let pre_roll_ms = app.cfg_mgr.current().pre_roll_ms;
                app.mic.set_mode(new_mode, pre_roll_ms);
                if let Err(e) = app.cfg_mgr.save() {
                    tracing::warn!("failed to save config: {e}");
                }
            }
            CMD_TOGGLE_EARCONS => {
                let new_enabled = !app.cfg_mgr.current().earcons.enabled;
                app.cfg_mgr.current_mut().earcons.enabled = new_enabled;
                app.earcons.set_enabled(new_enabled);
                if let Err(e) = app.cfg_mgr.save() {
                    tracing::warn!("failed to save config: {e}");
                }
            }
            CMD_TOGGLE_STARTUP => {
                if let Err(e) = startup::set_enabled(!startup_enabled) {
                    tracing::warn!("failed to toggle Start with Windows: {e}");
                }
            }
            CMD_COPY_LAST => {
                if let Some(entry) = app.history.latest() {
                    let _ = paste::copy_to_clipboard(&entry.text);
                }
            }
            CMD_OPEN_DICTIONARY => {
                open_with_shell(app.dict_mgr.path());
            }
            CMD_IGNORE_LAST_AUTOFIX => {
                if let Some(af) = app.last_autofix.take() {
                    if let Err(e) = dictionary::append_ignore(app.dict_mgr.path(), &af.heard) {
                        tracing::warn!("failed to append ignore rule: {e}");
                    } else if let Err(e) = app.dict_mgr.force_reload(app.cfg_mgr.current()) {
                        tracing::warn!("failed to reload dictionary: {e}");
                    } else {
                        app.suggestions.prune_known(&app.dict_mgr.current());
                        tracing::info!("ignored auto-fix phrase \"{}\"", af.heard);
                    }
                }
            }
            CMD_SCAN_HISTORY => {
                let entries = HistoryStore::load_all(&config::history_path());
                let (_, suggs) = dictionary::scan_history(&app.dict_mgr.current(), &entries);
                app.suggestions.prune_known(&app.dict_mgr.current());
                app.suggestions.record_from_scan(&suggs);
                tracing::info!(
                    "history scan complete: {} entries, {} pending suggestion(s)",
                    entries.len(),
                    app.suggestions.items().len()
                );
            }
            CMD_DISMISS_SUGGESTIONS => {
                app.suggestions.clear();
            }
            CMD_OPEN_CONFIG => {
                open_with_shell(app.cfg_mgr.path());
            }
            CMD_OPEN_LOG => {
                open_with_shell(&config::log_path());
            }
            CMD_STOP_MEETING => {
                stop_meeting(app, true);
            }
            CMD_MEETING_SYSTEM_AUDIO => {
                start_meeting(app, LoopbackTarget::SystemAudio);
            }
            CMD_OPEN_MEETINGS_DIR => {
                let dir = config::meetings_output_dir(app.cfg_mgr.current());
                let _ = fs::create_dir_all(&dir);
                open_with_shell(&dir);
            }
            CMD_LABEL_LAST_SPEAKERS => {
                let label_path = app.label_watcher.path().to_path_buf();
                if let Some(last) = LastMeetingSpeakers::load(&config::last_meeting_speakers_path())
                    && !last.speakers.is_empty()
                {
                    let _ = speakers::write_label_template(&label_path, &last);
                    app.label_watcher.mark_current();
                    open_with_shell(&label_path);
                }
            }
            CMD_OPEN_MODELS => {
                open_with_shell(&app.models_dir);
            }
            CMD_QUIT => {
                stop_meeting(app, false);
                unsafe {
                    PostQuitMessage(0);
                }
            }
            c if c >= CMD_MEETING_APP_BASE && c < CMD_MEETING_APP_BASE + 30 => {
                if let Some(target_app) = app.cached_audio_apps.get(c - CMD_MEETING_APP_BASE).cloned()
                {
                    start_meeting(app, LoopbackTarget::Process(target_app));
                }
            }
            c if c >= CMD_RECENT_MEETING_BASE && c < CMD_RECENT_MEETING_BASE + 10 => {
                if let Some(path) = app
                    .cached_recent_meetings
                    .get(c - CMD_RECENT_MEETING_BASE)
                    .cloned()
                {
                    open_with_shell(&path);
                }
            }
            c if c >= CMD_SUGGESTION_BASE && c < CMD_SUGGESTION_BASE + 10 => {
                if let Some(item) = app.suggestions.remove(c - CMD_SUGGESTION_BASE) {
                    let write_res = if item.heard.eq_ignore_ascii_case(&item.suggested) {
                        dictionary::append_canonical(app.dict_mgr.path(), &item.suggested)
                    } else {
                        dictionary::append_mapping(
                            app.dict_mgr.path(),
                            &item.heard,
                            &item.suggested,
                        )
                    };
                    if let Err(e) = write_res {
                        tracing::warn!("failed to update dictionary: {e}");
                    } else if let Err(e) = app.dict_mgr.force_reload(app.cfg_mgr.current()) {
                        tracing::warn!("failed to reload dictionary: {e}");
                    } else {
                        app.suggestions.prune_known(&app.dict_mgr.current());
                        tracing::info!(
                            "approved suggestion \"{}\" => \"{}\"",
                            item.heard,
                            item.suggested
                        );
                    }
                }
            }
            c if c >= CMD_PILL_POS_BASE && c < CMD_PILL_POS_BASE + PillPosition::ALL.len() => {
                let pos = PillPosition::ALL[c - CMD_PILL_POS_BASE];
                app.cfg_mgr.current_mut().overlay.position = pos;
                app.overlay.set_layout(&app.cfg_mgr.current().overlay);
                if let Err(e) = app.cfg_mgr.save() {
                    tracing::warn!("failed to save config: {e}");
                }
            }
            c if c >= CMD_RECENT_BASE && c < CMD_RECENT_BASE + 10 => {
                if let Some(entry) = app.history.get(c - CMD_RECENT_BASE) {
                    let _ = paste::copy_to_clipboard(&entry.text);
                }
            }
            _ => {}
        }
    });
}

fn open_with_shell(path: &Path) {
    let op = wide("open");
    let target = wide(&path.to_string_lossy());
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}
