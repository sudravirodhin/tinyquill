use crate::asr;
use crate::audio::earcon::{Earcon, EarconPlayer};
use crate::audio::mic::MicCapture;
use crate::audio::AudioChunk;
use crate::config::{self, TrailingEllipsis};
use crate::dictionary::{self, Dictionary, DictionaryManager, SuggestionStore};
use crate::models;
use std::io::{self, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const NUM_TAKES: usize = 3;
pub const MAX_TAKE_SAMPLES: usize = 10 * 16_000;

/// Strictly sorted lowercase high-frequency English single words used to warn against
/// creating mappings that would corrupt ordinary dictation.
const COMMON_WORDS: &[&str] = &[
    "about", "above", "after", "again", "against", "all", "also", "always", "and", "another",
    "any", "are", "around", "ask", "away", "back", "bad", "be", "because", "been", "before",
    "being", "below", "best", "better", "between", "big", "both", "but", "buy", "call", "can",
    "car", "care", "case", "cat", "change", "check", "city", "clean", "clear", "close", "code",
    "come", "cool", "copy", "could", "cut", "data", "day", "did", "done", "down", "each", "end",
    "even", "ever", "every", "face", "fact", "far", "fast", "feel", "few", "file", "find", "fine",
    "first", "five", "for", "form", "four", "free", "from", "full", "game", "get", "give", "good",
    "great", "group", "had", "hand", "hard", "has", "have", "head", "help", "her", "here", "high",
    "him", "his", "home", "hope", "hour", "how", "idea", "into", "its", "job", "just", "keep",
    "key", "kind", "know", "land", "large", "last", "late", "later", "left", "less", "let", "life",
    "like", "line", "link", "list", "little", "live", "long", "look", "lose", "lot", "love", "low",
    "made", "mail", "main", "make", "man", "many", "mark", "may", "mean", "meet", "men", "might",
    "mind", "miss", "mode", "more", "most", "move", "much", "must", "name", "near", "need", "new",
    "news", "next", "nice", "night", "nine", "none", "not", "note", "now", "off", "old", "once",
    "one", "only", "open", "other", "our", "out", "over", "own", "page", "part", "pass", "past",
    "path", "pay", "people", "pick", "pie", "plan", "play", "point", "post", "put", "quick",
    "read", "real", "rest", "right", "room", "run", "said", "same", "save", "saw", "say", "see",
    "seem", "send", "set", "seven", "she", "short", "should", "show", "side", "sign", "since",
    "site", "six", "small", "some", "soon", "sort", "start", "state", "stay", "step", "still",
    "stop", "such", "sure", "take", "talk", "team", "tell", "ten", "test", "text", "than", "that",
    "the", "their", "them", "then", "there", "these", "they", "thing", "think", "this", "those",
    "three", "time", "today", "too", "top", "try", "turn", "two", "type", "under", "until", "use",
    "used", "user", "very", "view", "wait", "walk", "want", "was", "way", "week", "well", "went",
    "were", "what", "when", "where", "which", "while", "who", "why", "will", "with", "word",
    "work", "world", "would", "write", "year", "yes", "yet", "you", "your", "zero",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateRisk {
    Safe,
    AlreadyMatchesTarget,
    AlreadyInDictionary,
    ShortOrCommonWord { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeOutcome {
    pub raw_with_hotword: String,
    pub raw_without_hotword: String,
    pub duration_ms: u64,
    pub allow_carrier: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeDisplay {
    pub heard_with_hotword: String,
    pub heard_without_hotword: String,
    pub used_carrier: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeachCandidate {
    pub heard: String,
    pub target: String,
    pub seen_with_hotword: usize,
    pub seen_without_hotword: usize,
    pub risk: CandidateRisk,
    pub selected_by_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeachSummary {
    pub target: String,
    pub takes_completed: usize,
    pub hotword_exact_matches: usize,
    pub candidates: Vec<TeachCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewCommand {
    Save,
    Cancel,
    SelectAll,
    SelectNone,
    Toggle(Vec<usize>),
    Invalid,
}

pub fn parse_review_command(input: &str, count: usize) -> ReviewCommand {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return ReviewCommand::Save;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "q" | "quit" | "cancel" => return ReviewCommand::Cancel,
        "a" | "all" => return ReviewCommand::SelectAll,
        "n" | "none" => return ReviewCommand::SelectNone,
        _ => {}
    }
    if count == 0 {
        return ReviewCommand::Invalid;
    }
    let mut indices = Vec::new();
    for part in trimmed.split(|c: char| c.is_whitespace() || c == ',') {
        if part.is_empty() {
            continue;
        }
        let Ok(num) = part.parse::<usize>() else {
            return ReviewCommand::Invalid;
        };
        if num == 0 || num > count {
            return ReviewCommand::Invalid;
        }
        let idx = num - 1;
        if !indices.contains(&idx) {
            indices.push(idx);
        }
    }
    if indices.is_empty() {
        ReviewCommand::Invalid
    } else {
        ReviewCommand::Toggle(indices)
    }
}

fn target_uses_carrier_tokens(target: &str) -> bool {
    let words: Vec<String> = target
        .split_whitespace()
        .map(strip_outer_punct)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return false;
    }
    words[0] == "check" || words[words.len() - 1] == "later"
}

fn is_edge_punct(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | '!' | '?' | ';' | ':' | '"' | '\'' | '(' | ')' | '[' | ']' | '…' | '—' | '–' | '-'
    )
}

fn strip_outer_punct(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || is_edge_punct(c))
}

pub fn take_prompt(index: usize, target: &str) -> String {
    match index {
        0 => "Say the word naturally (auto-stops when you pause)".to_string(),
        1 => "Say it again at normal speed".to_string(),
        _ => {
            let trimmed = target.trim();
            if !trimmed.is_empty() && !target_uses_carrier_tokens(trimmed) {
                format!("Say it casually, or say: \"Check {trimmed} later\"")
            } else {
                "Say it one more time casually".to_string()
            }
        }
    }
}

/// Normalize a raw ASR phrase for use as the left-hand side of a `heard => Target` rule.
/// Lowercases only a sentence-start capitalized word (preserving ALL-CAPS acronyms and CamelCase).
pub fn normalize_heard_phrase(raw: &str) -> String {
    let no_ellipsis = asr::normalize_trailing_ellipsis(raw, TrailingEllipsis::Strip);
    let trimmed = strip_outer_punct(&no_ellipsis);
    if trimmed.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = trimmed
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if let Some(first) = parts.first_mut() {
        if should_lowercase_sentence_start(first) {
            *first = first.to_lowercase();
        }
    }
    parts.join(" ")
}

fn should_lowercase_sentence_start(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    let mut alpha_count = 1usize;
    let mut has_lower = false;
    let mut has_internal_upper = false;
    for ch in chars {
        if ch.is_alphabetic() {
            alpha_count += 1;
            if ch.is_lowercase() {
                has_lower = true;
            } else if ch.is_uppercase() {
                has_internal_upper = true;
            }
        }
    }
    alpha_count >= 2 && has_lower && !has_internal_upper
}

/// If the user said `"Check <phrase> later"` (and `target` itself doesn't start with `check` or end
/// with `later`), extract `<phrase>` and return `(normalized, true)`. Otherwise return normalized raw text.
pub fn strip_carrier_phrase(raw: &str, target: &str) -> (String, bool) {
    let no_ellipsis = asr::normalize_trailing_ellipsis(raw, TrailingEllipsis::Strip);
    let trimmed = strip_outer_punct(&no_ellipsis);
    if trimmed.is_empty() {
        return (String::new(), false);
    }
    if target_uses_carrier_tokens(target) {
        return (normalize_heard_phrase(raw), false);
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() >= 3
        && strip_outer_punct(tokens[0]).eq_ignore_ascii_case("check")
        && strip_outer_punct(tokens[tokens.len() - 1]).eq_ignore_ascii_case("later")
    {
        let middle = tokens[1..tokens.len() - 1].join(" ");
        let normalized = normalize_heard_phrase(&middle);
        if !normalized.is_empty() {
            return (normalized, true);
        }
    }
    (normalize_heard_phrase(raw), false)
}

pub fn is_common_english_word(phrase: &str) -> bool {
    let trimmed = phrase.trim();
    if trimmed.is_empty() || trimmed.split_whitespace().count() != 1 {
        return false;
    }
    let lower = trimmed.to_lowercase();
    COMMON_WORDS.binary_search(&lower.as_str()).is_ok()
}

pub fn extract_take_display(take: &TakeOutcome, target: &str) -> TakeDisplay {
    let (heard_with_hotword, used_a) = if take.allow_carrier {
        strip_carrier_phrase(&take.raw_with_hotword, target)
    } else {
        (normalize_heard_phrase(&take.raw_with_hotword), false)
    };
    let (heard_without_hotword, used_b) = if take.allow_carrier {
        strip_carrier_phrase(&take.raw_without_hotword, target)
    } else {
        (normalize_heard_phrase(&take.raw_without_hotword), false)
    };
    TakeDisplay {
        heard_with_hotword,
        heard_without_hotword,
        used_carrier: used_a || used_b,
    }
}

pub fn assess_candidate_risk(heard: &str, target: &str, existing_dict: &Dictionary) -> CandidateRisk {
    let trimmed = heard.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(target.trim()) {
        return CandidateRisk::AlreadyMatchesTarget;
    }
    if existing_dict.has_explicit_rule_for(trimmed) {
        return CandidateRisk::AlreadyInDictionary;
    }
    if trimmed.split_whitespace().count() == 1 {
        if is_common_english_word(trimmed) {
            return CandidateRisk::ShortOrCommonWord {
                reason: "common English word — may cause false replacements".to_string(),
            };
        }
        if dictionary::compact_alpha(trimmed).len() <= 3 {
            return CandidateRisk::ShortOrCommonWord {
                reason: "very short single word — may cause false replacements".to_string(),
            };
        }
    }
    CandidateRisk::Safe
}

pub fn build_teach_summary(
    target: &str,
    takes: &[Option<TakeOutcome>],
    existing_dict: &Dictionary,
) -> TeachSummary {
    let target_trimmed = target.trim().to_string();
    let mut takes_completed = 0usize;
    let mut hotword_exact_matches = 0usize;
    let mut agg: Vec<(String, usize, usize)> = Vec::new();

    for slot in takes.iter().flatten() {
        let disp = extract_take_display(slot, &target_trimmed);
        if !disp.heard_with_hotword.is_empty() || !disp.heard_without_hotword.is_empty() {
            takes_completed += 1;
        }
        if !target_trimmed.is_empty()
            && disp
                .heard_with_hotword
                .eq_ignore_ascii_case(&target_trimmed)
        {
            hotword_exact_matches += 1;
        }
        record_seen(&mut agg, &disp.heard_with_hotword, true);
        record_seen(&mut agg, &disp.heard_without_hotword, false);
    }

    let mut candidates = Vec::new();
    for (heard, seen_with_hotword, seen_without_hotword) in agg {
        let risk = assess_candidate_risk(&heard, &target_trimmed, existing_dict);
        if matches!(risk, CandidateRisk::AlreadyMatchesTarget) {
            continue;
        }
        let selected_by_default = matches!(risk, CandidateRisk::Safe);
        candidates.push(TeachCandidate {
            heard,
            target: target_trimmed.clone(),
            seen_with_hotword,
            seen_without_hotword,
            risk,
            selected_by_default,
        });
    }

    candidates.sort_by(|a, b| {
        risk_rank(&a.risk)
            .cmp(&risk_rank(&b.risk))
            .then_with(|| {
                let score_a = a.seen_with_hotword * 2 + a.seen_without_hotword;
                let score_b = b.seen_with_hotword * 2 + b.seen_without_hotword;
                score_b.cmp(&score_a)
            })
            .then_with(|| a.heard.to_lowercase().cmp(&b.heard.to_lowercase()))
    });

    TeachSummary {
        target: target_trimmed,
        takes_completed,
        hotword_exact_matches,
        candidates,
    }
}

fn record_seen(agg: &mut Vec<(String, usize, usize)>, heard: &str, with_hotword: bool) {
    let trimmed = heard.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Some(entry) = agg.iter_mut().find(|(h, _, _)| h.eq_ignore_ascii_case(trimmed)) {
        if with_hotword {
            entry.1 += 1;
        } else {
            entry.2 += 1;
        }
    } else if with_hotword {
        agg.push((trimmed.to_string(), 1, 0));
    } else {
        agg.push((trimmed.to_string(), 0, 1));
    }
}

fn risk_rank(risk: &CandidateRisk) -> u8 {
    match risk {
        CandidateRisk::Safe => 0,
        CandidateRisk::ShortOrCommonWord { .. } => 1,
        CandidateRisk::AlreadyInDictionary => 2,
        CandidateRisk::AlreadyMatchesTarget => 3,
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn common_words_table_is_strictly_sorted() {
        for pair in COMMON_WORDS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "COMMON_WORDS not strictly sorted: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
        assert!(is_common_english_word("Next"));
        assert!(is_common_english_word("pie"));
        assert!(!is_common_english_word("cube cuddle"));
        assert!(!is_common_english_word("shavonne"));
    }

    #[test]
    fn normalize_heard_phrase_cleans_punctuation_and_preserves_acronyms_and_camelcase() {
        assert_eq!(normalize_heard_phrase("  Cube cuddle... "), "cube cuddle");
        assert_eq!(normalize_heard_phrase("\"ABC serum!\""), "ABC serum");
        assert_eq!(normalize_heard_phrase("API logs."), "API logs");
        assert_eq!(normalize_heard_phrase("TinyQuill."), "TinyQuill");
        assert_eq!(normalize_heard_phrase("..."), "");
        assert_eq!(normalize_heard_phrase("Shavonne  here,"), "shavonne here");
    }

    #[test]
    fn strip_carrier_phrase_extracts_middle_and_respects_standalone_and_target_guard() {
        assert_eq!(
            strip_carrier_phrase("Check cube cuddle later.", "kubectl"),
            ("cube cuddle".to_string(), true)
        );
        assert_eq!(
            strip_carrier_phrase("Check, cube cuddle, later!", "kubectl"),
            ("cube cuddle".to_string(), true)
        );
        assert_eq!(
            strip_carrier_phrase("Cube cuddle.", "kubectl"),
            ("cube cuddle".to_string(), false)
        );
        assert_eq!(
            strip_carrier_phrase("Check in later.", "check in later"),
            ("check in later".to_string(), false)
        );
    }

    #[test]
    fn assess_candidate_risk_flags_common_short_existing_and_exact() {
        let dict = Dictionary::from_text_and_config("cube cuddle => kubectl\n", &Config::default());
        assert_eq!(
            assess_candidate_risk("kubectl", "kubectl", &dict),
            CandidateRisk::AlreadyMatchesTarget
        );
        assert_eq!(
            assess_candidate_risk("cube cuddle", "kubectl", &dict),
            CandidateRisk::AlreadyInDictionary
        );
        assert!(matches!(
            assess_candidate_risk("next", "Nyx", &dict),
            CandidateRisk::ShortOrCommonWord { .. }
        ));
        assert!(matches!(
            assess_candidate_risk("xy", "Xyzzy", &dict),
            CandidateRisk::ShortOrCommonWord { .. }
        ));
        assert_eq!(
            assess_candidate_risk("cube control", "kubectl", &dict),
            CandidateRisk::Safe
        );
    }

    #[test]
    fn build_teach_summary_aggregates_deduplicates_sorts_and_handles_target_edits() {
        let dict = Dictionary::from_text_and_config("cube cuddle => kubectl\n", &Config::default());
        let takes = vec![
            Some(TakeOutcome {
                raw_with_hotword: "kubectl.".into(),
                raw_without_hotword: "Cube control.".into(),
                duration_ms: 900,
                allow_carrier: false,
            }),
            Some(TakeOutcome {
                raw_with_hotword: "Cube control.".into(),
                raw_without_hotword: "Cube cuddle.".into(),
                duration_ms: 850,
                allow_carrier: false,
            }),
            Some(TakeOutcome {
                raw_with_hotword: "Check next later.".into(),
                raw_without_hotword: "Check cube control later.".into(),
                duration_ms: 1400,
                allow_carrier: true,
            }),
        ];
        let summary = build_teach_summary("kubectl", &takes, &dict);
        assert_eq!(summary.takes_completed, 3);
        assert_eq!(summary.hotword_exact_matches, 1);
        assert_eq!(summary.candidates.len(), 3);
        // Safe first, then ShortOrCommonWord, then AlreadyInDictionary.
        assert_eq!(summary.candidates[0].heard, "cube control");
        assert_eq!(summary.candidates[0].seen_with_hotword, 1);
        assert_eq!(summary.candidates[0].seen_without_hotword, 2);
        assert!(summary.candidates[0].selected_by_default);

        assert_eq!(summary.candidates[1].heard, "next");
        assert!(matches!(
            summary.candidates[1].risk,
            CandidateRisk::ShortOrCommonWord { .. }
        ));
        assert!(!summary.candidates[1].selected_by_default);

        assert_eq!(summary.candidates[2].heard, "cube cuddle");
        assert_eq!(summary.candidates[2].risk, CandidateRisk::AlreadyInDictionary);
        assert!(!summary.candidates[2].selected_by_default);

        // Editing target updates matches dynamically without re-recording.
        let retargeted = build_teach_summary("Cube control", &takes, &dict);
        assert_eq!(retargeted.hotword_exact_matches, 1);
        assert!(
            retargeted
                .candidates
                .iter()
                .all(|c| c.heard != "cube control")
        );
    }

    #[test]
    fn parse_review_command_handles_save_cancel_all_none_toggles_and_invalid() {
        assert_eq!(parse_review_command("", 3), ReviewCommand::Save);
        assert_eq!(parse_review_command("   \r\n", 3), ReviewCommand::Save);
        assert_eq!(parse_review_command("q", 3), ReviewCommand::Cancel);
        assert_eq!(parse_review_command("QUIT", 3), ReviewCommand::Cancel);
        assert_eq!(parse_review_command("a", 3), ReviewCommand::SelectAll);
        assert_eq!(parse_review_command("none", 3), ReviewCommand::SelectNone);
        assert_eq!(
            parse_review_command("1, 3 1", 3),
            ReviewCommand::Toggle(vec![0, 2])
        );
        assert_eq!(parse_review_command("0", 3), ReviewCommand::Invalid);
        assert_eq!(parse_review_command("4", 3), ReviewCommand::Invalid);
        assert_eq!(parse_review_command("abc", 3), ReviewCommand::Invalid);
        assert_eq!(parse_review_command("1", 0), ReviewCommand::Invalid);
    }
}
