use crate::asr;
use crate::config_types::TrailingEllipsis;
use crate::dictionary::{self, Dictionary};
use serde::{Deserialize, Serialize};

pub const NUM_TAKES: usize = 3;
pub const MAX_TAKE_SAMPLES: usize = 10 * 16_000;

/// Strictly sorted lowercase high-frequency English single words used to warn against
/// creating mappings that would corrupt ordinary dictation.
pub const COMMON_WORDS: &[&str] = &[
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CandidateRisk {
    Safe,
    AlreadyMatchesTarget,
    AlreadyInDictionary,
    ShortOrCommonWord { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeOutcome {
    pub raw_with_hotword: String,
    pub raw_without_hotword: String,
    pub duration_ms: u64,
    pub allow_carrier: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeDisplay {
    pub heard_with_hotword: String,
    pub heard_without_hotword: String,
    pub used_carrier: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeachCandidate {
    pub heard: String,
    pub target: String,
    pub seen_with_hotword: usize,
    pub seen_without_hotword: usize,
    pub risk: CandidateRisk,
    pub selected_by_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Evaluate up to `NUM_TAKES` recorded 16 kHz mono takes with dual-pass hotword/raw decoding.
/// Useful for non-interactive callers (e.g., Android JNI `nativeTeachEvaluate`).
pub fn evaluate_takes_from_samples(
    models: &tinyasr::Models,
    lang: &str,
    target: &str,
    existing_dict: &Dictionary,
    hotword_score: f32,
    takes_16k: &[Option<&[f32]>],
) -> Result<(Vec<Option<TakeDisplay>>, TeachSummary), String> {
    let target_trimmed = target.trim();
    if target_trimmed.is_empty() {
        return Err("target word cannot be empty".to_string());
    }
    let hw_with = existing_dict.decoder_hotwords_with_priority(Some(target_trimmed), None);
    let hw_without = existing_dict.decoder_hotwords_with_priority(None, Some(target_trimmed));

    let mut outcomes: Vec<Option<TakeOutcome>> = Vec::with_capacity(takes_16k.len());
    let mut displays: Vec<Option<TakeDisplay>> = Vec::with_capacity(takes_16k.len());

    for (idx, maybe_samples) in takes_16k.iter().enumerate() {
        let Some(samples) = maybe_samples else {
            outcomes.push(None);
            displays.push(None);
            continue;
        };
        let clamped = &samples[..samples.len().min(MAX_TAKE_SAMPLES)];
        let allow_carrier = idx == 2;
        let duration_ms = ((clamped.len() as f64 / 16.0).round() as u64).max(0);
        if clamped.is_empty() {
            outcomes.push(None);
            displays.push(None);
            continue;
        }
        let raw_with_hotword =
            asr::transcribe_samples_raw(models, lang, clamped, &hw_with, hotword_score)?;
        let raw_without_hotword =
            asr::transcribe_samples_raw(models, lang, clamped, &hw_without, hotword_score)?;
        let outcome = TakeOutcome {
            raw_with_hotword,
            raw_without_hotword,
            duration_ms,
            allow_carrier,
        };
        let display = extract_take_display(&outcome, target_trimmed);
        outcomes.push(Some(outcome));
        displays.push(Some(display));
    }

    let summary = build_teach_summary(target_trimmed, &outcomes, existing_dict);
    Ok((displays, summary))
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let dict = Dictionary::from_text("cube cuddle => kubectl\n");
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
        let dict = Dictionary::from_text("cube cuddle => kubectl\n");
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
