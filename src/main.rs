#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod asr;
mod audio;
mod config;
mod diarization;
mod dictionary;
mod errors;
mod history;
#[cfg(windows)]
mod hotkey;
mod meeting;
mod models;
#[cfg(windows)]
mod overlay;
mod paste;
mod speakers;
#[cfg(windows)]
mod startup;
mod teach;
#[cfg(windows)]
mod teach_ui;
#[cfg(windows)]
mod tray;
#[cfg(unix)]
mod unix_app;
#[cfg(windows)]
mod win_app;

use audio::earcon::{Earcon, EarconPlayer};
#[cfg(not(target_os = "macos"))]
use audio::loopback;
use diarization::SpeakerEmbedder;
use dictionary::{DictionaryManager, SuggestionStore};
use history::HistoryStore;
use speakers::{LastMeetingSpeakers, SpeakerStore};
use std::fs::{self, OpenOptions};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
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

    #[cfg(windows)]
    if let Err(e) = win_app::run_windows_tray() {
        tracing::error!("fatal error: {e}");
        std::process::exit(1);
    }

    #[cfg(not(windows))]
    {
        print_unix_quickstart();
    }
}

fn init_cli_logging() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn".into()),
        )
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
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "info".into()),
            )
            .try_init();
    }
}

#[cfg(not(windows))]
fn print_unix_quickstart() {
    println!("TinyQuill (experimental macOS & Linux build)");
    println!("Native system tray is Windows-only for now. Available commands:");
    println!("  tinyquill --download-models [--with-diarization]");
    println!("  tinyquill --dictate              Interactive Enter-to-toggle dictation");
    println!("  tinyquill --daemon               Run background IPC dictation daemon");
    println!("  tinyquill --toggle               Toggle recording on running daemon");
    println!("  tinyquill --cancel               Cancel active recording on daemon");
    println!("  tinyquill --status               Print daemon state (idle|listening|transcribing)");
    println!("  tinyquill --stop-daemon          Stop running daemon");
    println!("  tinyquill --record-meeting --mic-only");
    println!("  tinyquill --list-audio-apps      List PipeWire/PulseAudio output apps (Linux)");
    println!("  tinyquill --list-speakers        List saved speaker voiceprints");
    println!("  tinyquill --teach [word]         Record 3 takes to teach pronunciation");
    println!("  tinyquill --smoke-check          Verify config, earcons, and model load");
    println!("See EXPERIMENTAL.md for OS permissions and global shortcut setup.");
}

#[cfg(unix)]
fn parse_socket_arg(args: &[String]) -> Option<PathBuf> {
    args.windows(2)
        .find(|w| w[0] == "--socket")
        .map(|w| PathBuf::from(&w[1]))
}

#[cfg(unix)]
fn parse_target_arg(args: &[String]) -> Option<&str> {
    args.windows(2)
        .find(|w| w[0] == "--target")
        .map(|w| w[1].as_str())
}

fn run_cli(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "--help" | "-h" => {
            println!("TinyQuill — offline dictation & meeting transcription powered by TinyASR");
            println!("Usage:");
            println!("  tinyquill                        Launch tray app (Windows) or print quick start (macOS/Linux)");
            println!("  tinyquill --download-models [--with-diarization]");
            println!("  tinyquill --transcribe-wav <path>");
            println!("  tinyquill --scan-suggestions     Scan history.jsonl for near-miss suggestions");
            println!("  tinyquill --teach [word]         Record 3 takes to teach pronunciation");
            println!("  tinyquill --list-audio-apps      List active render audio sessions");
            println!("  tinyquill --label-speaker <\"Speaker 1\"> <\"Name\">");
            println!("  tinyquill --enroll-speaker <\"Name\"> <path.wav>");
            println!("  tinyquill --list-speakers        List saved speaker voiceprints");
            println!("  tinyquill --forget-speaker <\"Name\">");
            println!("  tinyquill --smoke-check          Verify config, earcons, and model load");
            #[cfg(unix)]
            {
                println!("Experimental macOS/Linux commands:");
                println!("  tinyquill --dictate [--no-paste] Interactive Enter-to-toggle dictation");
                println!("  tinyquill --daemon [--no-paste] [--socket <path>]");
                println!("  tinyquill --toggle [--socket <path>]");
                println!("  tinyquill --cancel [--socket <path>]");
                println!("  tinyquill --status [--socket <path>]");
                println!("  tinyquill --stop-daemon [--socket <path>]");
                println!("  tinyquill --record-meeting [--mic-only | --target <app|system|mic-only>]");
            }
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
                    eprint!(
                        "\rDownloading {}: {:.2} MiB   ",
                        p.file_name,
                        p.bytes_downloaded as f64 / 1_048_576.0
                    );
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
                        let pct =
                            (p.bytes_downloaded as f64 / total.max(1) as f64 * 100.0).min(100.0);
                        eprint!("\rDownloading {}: {:.1}%   ", p.file_name, pct);
                    } else {
                        eprint!(
                            "\rDownloading {}: {:.2} MiB   ",
                            p.file_name,
                            p.bytes_downloaded as f64 / 1_048_576.0
                        );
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
                println!(
                    "Saved voiceprint \"{to}\" and updated {lines} line(s) (\"{from}\" -> \"{to}\")"
                );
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
            let bytes =
                fs::read(wav_path).map_err(|e| format!("failed to read {wav_path}: {e}"))?;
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
        "--teach" => {
            let joined = args[1..].join(" ");
            let initial = (!joined.trim().is_empty()).then_some(joined.as_str());
            teach::run_cli_teach(initial)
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
                println!(
                    "  \"{}\" -> \"{}\" ({}x)",
                    item.heard, item.suggested, item.count
                );
            }
            Ok(())
        }
        "--list-audio-apps" => {
            #[cfg(target_os = "macos")]
            {
                println!("macOS per-app loopback discovery is not yet implemented (planned via CoreAudio Process Taps).");
                println!("Use `tinyquill --record-meeting --mic-only` to transcribe from your microphone.");
                return Ok(());
            }
            #[cfg(not(target_os = "macos"))]
            {
                let apps = loopback::list_audio_apps()?;
                if apps.is_empty() {
                    println!("No active render audio sessions found.");
                } else {
                    println!("Audio apps ({}):", apps.len());
                    for app in apps {
                        let state = if app.active { "active" } else { "inactive" };
                        println!(
                            "  [{}] {} (exe={}, root_pid={})",
                            state, app.label, app.exe_name, app.pid
                        );
                    }
                }
                Ok(())
            }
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
        #[cfg(unix)]
        "--dictate" => {
            let no_paste = args.iter().any(|a| a == "--no-paste");
            unix_app::run_interactive_dictate(no_paste)
        }
        #[cfg(unix)]
        "--daemon" => {
            let no_paste = args.iter().any(|a| a == "--no-paste");
            let sock = parse_socket_arg(args);
            unix_app::run_daemon(no_paste, sock)
        }
        #[cfg(unix)]
        "--toggle" => {
            let reply = unix_app::send_ipc_command(
                unix_app::IpcCommand::Toggle,
                parse_socket_arg(args),
            )?;
            println!("{reply}");
            Ok(())
        }
        #[cfg(unix)]
        "--cancel" => {
            let reply = unix_app::send_ipc_command(
                unix_app::IpcCommand::Cancel,
                parse_socket_arg(args),
            )?;
            println!("{reply}");
            Ok(())
        }
        #[cfg(unix)]
        "--status" => {
            let reply = unix_app::send_ipc_command(
                unix_app::IpcCommand::Status,
                parse_socket_arg(args),
            )?;
            println!("{reply}");
            Ok(())
        }
        #[cfg(unix)]
        "--stop-daemon" => {
            let reply = unix_app::send_ipc_command(
                unix_app::IpcCommand::StopDaemon,
                parse_socket_arg(args),
            )?;
            println!("{reply}");
            Ok(())
        }
        #[cfg(unix)]
        "--record-meeting" => {
            let mic_only = args.iter().any(|a| a == "--mic-only");
            let target = parse_target_arg(args);
            unix_app::run_cli_meeting(target, mic_only)
        }
        other => Err(format!("unknown flag: {other} (try --help)")),
    }
}
