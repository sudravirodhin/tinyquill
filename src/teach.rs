use crate::asr;
use crate::audio::earcon::{Earcon, EarconPlayer};
use crate::audio::mic::MicCapture;
use crate::audio::AudioChunk;
use crate::config;
use crate::dictionary::{self, DictionaryManager, SuggestionStore};
use crate::models;
use std::io::{self, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[allow(unused_imports)]
pub use tinyquill_core::teach::{
    assess_candidate_risk, build_teach_summary, evaluate_takes_from_samples, extract_take_display,
    is_common_english_word, normalize_heard_phrase, parse_review_command, strip_carrier_phrase,
    take_prompt, CandidateRisk, ReviewCommand, TakeDisplay, TakeOutcome, TeachCandidate,
    TeachSummary, COMMON_WORDS, MAX_TAKE_SAMPLES, NUM_TAKES,
};

fn read_prompt_line(prompt: &str) -> Option<String> {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

fn format_cli_counts(c: &TeachCandidate) -> String {
    match (c.seen_with_hotword, c.seen_without_hotword) {
        (a, 0) => format!("with hotword {a}x"),
        (0, b) => format!("without hotword {b}x"),
        (a, b) => format!("with {a}x / without {b}x"),
    }
}

fn record_cli_take(
    mic: &MicCapture,
    models: &tinyasr::Models,
    language: &str,
    hotword_score: f32,
    earcons: &EarconPlayer,
    hw_with: &[String],
    hw_without: &[String],
    allow_carrier: bool,
) -> Result<TakeOutcome, String> {
    let mut session = tinyasr::Session::new(models, language, tinyasr::Options::default())
        .map_err(|e| format!("tinyasr Session::new failed: {e}"))?;
    if !hw_with.is_empty() {
        let refs: Vec<&str> = hw_with.iter().map(String::as_str).collect();
        session.set_context_phrases(&refs, hotword_score);
    }

    let (audio_tx, audio_rx) = mpsc::channel::<AudioChunk>();
    let started = Instant::now();
    let sub_id = mic.subscribe(
        audio_tx,
        false,
        || {
            eprint!("\rListening... (auto-stops when you pause){:24}", "");
            let _ = io::stderr().flush();
        },
        |info| {
            tracing::error!("teach mic error: {}", info.raw);
            eprintln!("\nmic error: {}", info.pill_message());
        },
    );
    earcons.play(Earcon::Ready);

    let mut committed: Vec<tinyasr::Word> = Vec::new();
    let mut open: Vec<tinyasr::Word> = Vec::new();
    let mut tail: Vec<tinyasr::Word> = Vec::new();
    let mut captured: Vec<f32> = Vec::new();
    let mut auto_stopped = false;

    loop {
        match audio_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(chunk) => {
                if chunk.samples_16k.is_empty() {
                    continue;
                }
                let remaining = MAX_TAKE_SAMPLES.saturating_sub(captured.len());
                if remaining == 0 {
                    break;
                }
                let slice = &chunk.samples_16k[..chunk.samples_16k.len().min(remaining)];
                captured.extend_from_slice(slice);

                let events = session.push(slice);
                let got_commit_speech = events.iter().any(|ev| match ev {
                    tinyasr::Event::Commit(ws) => ws
                        .iter()
                        .any(|w| w.text.chars().any(|c| c.is_alphanumeric())),
                    _ => false,
                });
                if asr::apply_events(events, &mut committed, &mut open, &mut tail) {
                    let mut preview = committed.clone();
                    preview.extend(open.iter().cloned());
                    preview.extend(tail.iter().cloned());
                    let text = asr::join_words(&preview);
                    if !text.trim().is_empty() {
                        let shown: String = text
                            .chars()
                            .rev()
                            .take(56)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .collect();
                        eprint!("\rHearing: {shown:<56}");
                        let _ = io::stderr().flush();
                    }
                }
                if got_commit_speech {
                    auto_stopped = true;
                    break;
                }
                if captured.len() >= MAX_TAKE_SAMPLES {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if started.elapsed() >= Duration::from_secs(12) {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    mic.unsubscribe(sub_id);
    eprint!("\r{:72}\r", "");
    let _ = io::stderr().flush();

    let duration_ms = started.elapsed().as_millis() as u64;
    if captured.is_empty() {
        return Ok(TakeOutcome {
            raw_with_hotword: String::new(),
            raw_without_hotword: String::new(),
            duration_ms,
            allow_carrier,
        });
    }

    if !auto_stopped {
        let silence = [0.0f32; 5120];
        let sil_events = session.push(&silence);
        asr::apply_events(sil_events, &mut committed, &mut open, &mut tail);
    }
    let finish_events = session.finish();
    asr::apply_events(finish_events, &mut committed, &mut open, &mut tail);
    let raw_with_hotword = asr::join_words(&committed).trim().to_string();
    let raw_without_hotword =
        asr::transcribe_samples_raw(models, language, &captured, hw_without, hotword_score)?;

    Ok(TakeOutcome {
        raw_with_hotword,
        raw_without_hotword,
        duration_ms,
        allow_carrier,
    })
}

/// Interactive cross-platform CLI pronunciation trainer (`tinyquill --teach [word]`).
pub fn run_cli_teach(initial_word: Option<&str>) -> Result<(), String> {
    let (cfg, _) = config::load_or_create()?;
    let mut dict_mgr = DictionaryManager::load_or_create(config::dictionary_path(), &cfg)?;
    let mut suggestions = SuggestionStore::open(config::suggestions_path());
    let earcons = Arc::new(EarconPlayer::new(cfg.earcons.enabled, cfg.earcons.volume));

    let target = match initial_word.map(str::trim).filter(|s| !s.is_empty()) {
        Some(w) => w.to_string(),
        None => {
            let Some(line) = read_prompt_line("Target spelling (exact text to insert): ") else {
                return Ok(());
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                println!("Cancelled (empty target spelling).");
                return Ok(());
            }
            trimmed.to_string()
        }
    };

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
    let mic = MicCapture::new(cfg.mic_mode, cfg.pre_roll_ms);
    let existing_dict = dict_mgr.current();
    let hw_with = existing_dict.decoder_hotwords_with_priority(Some(&target), None);
    let hw_without = existing_dict.decoder_hotwords_with_priority(None, Some(&target));

    println!("TinyQuill — Teach Word: \"{target}\"");
    println!("Record up to {NUM_TAKES} takes (each auto-stops when you pause, 10s max).");

    let mut takes: [Option<TakeOutcome>; NUM_TAKES] = [None, None, None];
    let mut idx = 0usize;
    while idx < NUM_TAKES {
        println!();
        println!("Take {}/{NUM_TAKES} — {}", idx + 1, take_prompt(idx, &target));
        let Some(input) =
            read_prompt_line("Press Enter to record (or 's' to skip to review, 'q' to quit): ")
        else {
            println!("Cancelled (dictionary unchanged).");
            return Ok(());
        };
        match input.trim().to_ascii_lowercase().as_str() {
            "q" | "quit" | "cancel" => {
                println!("Cancelled (dictionary unchanged).");
                return Ok(());
            }
            "s" | "skip" => break,
            _ => {}
        }

        let outcome = record_cli_take(
            &mic,
            &loaded,
            &cfg.language,
            cfg.hotword_score,
            &earcons,
            &hw_with,
            &hw_without,
            idx == 2,
        )?;
        let has_speech = !outcome.raw_with_hotword.trim().is_empty()
            || !outcome.raw_without_hotword.trim().is_empty();
        if !has_speech {
            earcons.play(Earcon::Cancel);
            println!("No speech detected — press Enter to retry or 's' to skip.");
            continue;
        }
        earcons.play(Earcon::Done);
        let disp = extract_take_display(&outcome, &target);
        let with_lbl = if disp.heard_with_hotword.is_empty() {
            "(none)"
        } else {
            &disp.heard_with_hotword
        };
        let without_lbl = if disp.heard_without_hotword.is_empty() {
            "(none)"
        } else {
            &disp.heard_without_hotword
        };
        let carrier_note = if disp.used_carrier {
            " [carrier stripped]"
        } else {
            ""
        };
        println!(
            "  With hotword:    \"{with_lbl}\"\n  Without hotword: \"{without_lbl}\"{carrier_note}  ({:.1}s)",
            outcome.duration_ms as f64 / 1000.0
        );
        takes[idx] = Some(outcome);
        idx += 1;
    }

    let summary = build_teach_summary(&target, &takes, &existing_dict);
    let mut selected: Vec<bool> = summary
        .candidates
        .iter()
        .map(|c| c.selected_by_default)
        .collect();
    let has_toggleable = summary
        .candidates
        .iter()
        .any(|c| !matches!(c.risk, CandidateRisk::AlreadyInDictionary));

    loop {
        println!();
        println!(
            "Summary for \"{}\" ({} take(s), {} exact hotword match(es)):",
            summary.target, summary.takes_completed, summary.hotword_exact_matches
        );
        if summary.candidates.is_empty() {
            println!("  (no new alias mappings needed — saves canonical word only)");
        } else {
            for (i, c) in summary.candidates.iter().enumerate() {
                match &c.risk {
                    CandidateRisk::Safe => {
                        let mark = if selected[i] { "x" } else { " " };
                        println!(
                            "  {:>2}. [{mark}] {} => {}  ({})",
                            i + 1,
                            c.heard,
                            c.target,
                            format_cli_counts(c)
                        );
                    }
                    CandidateRisk::ShortOrCommonWord { reason } => {
                        let mark = if selected[i] { "x" } else { " " };
                        println!(
                            "  {:>2}. [{mark}] {} => {}  [!] {reason}",
                            i + 1,
                            c.heard,
                            c.target
                        );
                    }
                    CandidateRisk::AlreadyInDictionary => {
                        println!(
                            "  {:>2}. [-] {} => {}  (already in dictionary.txt)",
                            i + 1,
                            c.heard,
                            c.target
                        );
                    }
                    CandidateRisk::AlreadyMatchesTarget => {}
                }
            }
        }

        let prompt = if has_toggleable {
            "Toggle numbers (e.g. '2'), 'a' all, 'n' none, Enter to save, 'q' to cancel: "
                .to_string()
        } else {
            format!(
                "Press Enter to save \"{}\" as canonical hotword, or 'q' to cancel: ",
                summary.target
            )
        };
        let Some(input) = read_prompt_line(&prompt) else {
            println!("Cancelled (dictionary unchanged).");
            return Ok(());
        };
        match parse_review_command(&input, summary.candidates.len()) {
            ReviewCommand::Cancel => {
                println!("Cancelled (dictionary unchanged).");
                return Ok(());
            }
            ReviewCommand::Save => break,
            ReviewCommand::SelectAll => {
                for (i, c) in summary.candidates.iter().enumerate() {
                    if !matches!(c.risk, CandidateRisk::AlreadyInDictionary) {
                        selected[i] = true;
                    }
                }
            }
            ReviewCommand::SelectNone => {
                for flag in &mut selected {
                    *flag = false;
                }
            }
            ReviewCommand::Toggle(indices) => {
                for i in indices {
                    if matches!(
                        summary.candidates[i].risk,
                        CandidateRisk::AlreadyInDictionary
                    ) {
                        println!("  #{}: already in dictionary.txt (skipped).", i + 1);
                    } else {
                        selected[i] = !selected[i];
                    }
                }
            }
            ReviewCommand::Invalid => {
                println!("  Unrecognized input — enter candidate number(s), 'a', 'n', Enter, or 'q'.");
            }
        }
    }

    let chosen: Vec<String> = summary
        .candidates
        .iter()
        .zip(selected.iter())
        .filter(|(c, is_on)| **is_on && !matches!(c.risk, CandidateRisk::AlreadyInDictionary))
        .map(|(c, _)| c.heard.clone())
        .collect();
    let added = dictionary::append_teach_entries(dict_mgr.path(), &summary.target, &chosen)?;
    dict_mgr.force_reload(&cfg)?;
    suggestions.prune_known(&dict_mgr.current());
    if added > 0 {
        println!(
            "Saved \"{}\" (+{added} new line(s)) to {}",
            summary.target,
            dict_mgr.path().display()
        );
    } else {
        println!(
            "\"{}\" and selected rules were already in {}",
            summary.target,
            dict_mgr.path().display()
        );
    }
    Ok(())
}
