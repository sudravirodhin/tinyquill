use crate::config_types::{apply_replacements, ReplacementRule};
use crate::history::HistoryEntry;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

pub const MAX_DECODER_HOTWORDS: usize = 64;

const DEFAULT_DICTIONARY_TEMPLATE: &str = "\
# TinyQuill custom dictionary
# Auto-reloads on save (no restart required).
#
# Plain line = canonical word/phrase (biased in TinyASR + fuzzy/phonetic matching):
#   TinyQuill
#   PostgreSQL
#
# Explicit mapping (case-insensitive word-boundary replacement):
#   tiny quilt => TinyQuill
#
# Ignore rule (never auto-fix or suggest this phrase):
#   !tiny quilt
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplicitRule {
    pub from_tokens: Vec<String>,
    pub from_raw: String,
    pub to: String,
    pub from_compact: String,
    pub from_phonetic: String,
}

#[derive(Debug, Clone)]
struct CanonicalEntry {
    text: String,
    compact: String,
    phonetic: String,
    word_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoFix {
    pub heard: String,
    pub replaced_with: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateSuggestion {
    pub heard: String,
    pub suggested: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessResult {
    pub text: String,
    pub auto_fixes: Vec<AutoFix>,
    pub suggestions: Vec<CandidateSuggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryStats {
    pub canonical_count: usize,
    pub hotword_count: usize,
    pub explicit_rule_count: usize,
    pub ignored_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Dictionary {
    canonical: Vec<CanonicalEntry>,
    explicit_rules: Vec<ExplicitRule>,
    config_replacements: Vec<ReplacementRule>,
    ignored: HashSet<String>,
    ignored_rule_count: usize,
}

impl Dictionary {
    pub fn from_text(raw: &str) -> Self {
        Self::from_text_with_extras(raw, &[], &[])
    }

    pub fn from_text_with_extras(
        raw: &str,
        extra_hotwords: &[String],
        config_replacements: &[ReplacementRule],
    ) -> Self {
        let mut dict = parse_dictionary(raw);
        for hw in extra_hotwords {
            dict.add_canonical(hw);
        }
        dict.config_replacements = config_replacements.to_vec();
        dict.explicit_rules.sort_by(|a, b| {
            b.from_tokens
                .len()
                .cmp(&a.from_tokens.len())
                .then_with(|| b.from_raw.len().cmp(&a.from_raw.len()))
        });
        dict
    }

    pub fn stats(&self) -> DictionaryStats {
        DictionaryStats {
            canonical_count: self.canonical.len(),
            hotword_count: self.canonical.len().min(MAX_DECODER_HOTWORDS),
            explicit_rule_count: self.explicit_rules.len(),
            ignored_count: self.ignored_rule_count,
        }
    }

    fn add_canonical(&mut self, term: &str) {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.canonical.iter().any(|c| c.text == trimmed) {
            return;
        }
        let compact = compact_alpha(trimmed);
        let phonetic = phonetic_key(trimmed);
        let word_count = trimmed.split_whitespace().count().max(1);
        self.canonical.push(CanonicalEntry {
            text: trimmed.to_string(),
            compact,
            phonetic,
            word_count,
        });
    }

    /// Up to 64 unique canonical terms matching TinyASR's `ContextGraph` limit.
    pub fn decoder_hotwords(&self) -> Vec<String> {
        self.canonical
            .iter()
            .take(MAX_DECODER_HOTWORDS)
            .map(|c| c.text.clone())
            .collect()
    }

    /// Up to 64 unique hotwords, placing `extra_first` at slot 0 (if provided) and excluding `exclude`.
    pub fn decoder_hotwords_with_priority(
        &self,
        extra_first: Option<&str>,
        exclude: Option<&str>,
    ) -> Vec<String> {
        let mut out = Vec::with_capacity(MAX_DECODER_HOTWORDS);
        let mut seen: HashSet<String> = HashSet::new();
        let excl_lower = exclude
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        if let Some(extra) = extra_first.map(str::trim).filter(|s| !s.is_empty()) {
            let key = extra.to_lowercase();
            if excl_lower.as_deref() != Some(key.as_str()) {
                seen.insert(key);
                out.push(extra.to_string());
            }
        }

        for canon in &self.canonical {
            if out.len() >= MAX_DECODER_HOTWORDS {
                break;
            }
            let key = canon.text.to_lowercase();
            if excl_lower.as_deref() == Some(key.as_str()) || !seen.insert(key) {
                continue;
            }
            out.push(canon.text.clone());
        }
        out
    }

    pub fn is_ignored(&self, phrase: &str) -> bool {
        let lower = phrase.trim().to_lowercase();
        let compact = compact_alpha(&lower);
        self.ignored.contains(&lower) || (!compact.is_empty() && self.ignored.contains(&compact))
    }

    pub fn has_explicit_rule_for(&self, heard: &str) -> bool {
        let heard_tokens = split_lower_words(heard);
        self.explicit_rules.iter().any(|r| r.from_tokens == heard_tokens)
    }

    pub fn has_canonical(&self, term: &str) -> bool {
        let compact = compact_alpha(term);
        self.canonical
            .iter()
            .any(|c| c.text.eq_ignore_ascii_case(term.trim()) || (!compact.is_empty() && c.compact == compact))
    }

    pub fn process(&self, text: &str) -> ProcessResult {
        if self.canonical.is_empty() && self.explicit_rules.is_empty() && self.config_replacements.is_empty() {
            return ProcessResult {
                text: text.to_string(),
                auto_fixes: Vec::new(),
                suggestions: Vec::new(),
            };
        }

        let mut tokens = tokenize(text);
        let mut auto_fixes = Vec::new();
        let mut suggestions = Vec::new();

        // Step A: Explicit `from => to` rules (longest span first, never crossing clause punctuation).
        let mut out_a = String::with_capacity(text.len());
        let mut i = 0;
        while i < tokens.len() {
            if let Some((rule, span_len)) = self.match_explicit(&tokens, i) {
                let first = &tokens[i];
                let last = &tokens[i + span_len - 1];
                let heard = tokens[i..i + span_len]
                    .iter()
                    .map(|t| t.core.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                out_a.push_str(&first.leading_ws);
                out_a.push_str(&first.leading_punct);
                out_a.push_str(&rule.to);
                out_a.push_str(&last.trailing_punct);
                if !heard.eq(&rule.to) {
                    auto_fixes.push(AutoFix {
                        heard,
                        replaced_with: rule.to.clone(),
                    });
                }
                i += span_len;
            } else {
                let t = &tokens[i];
                out_a.push_str(&t.leading_ws);
                out_a.push_str(&t.leading_punct);
                out_a.push_str(&t.core);
                out_a.push_str(&t.trailing_punct);
                i += 1;
            }
        }
        let trailing_ws_a = tokens.last().map(|_| extract_trailing_ws(text)).unwrap_or("");
        if !out_a.ends_with(trailing_ws_a) {
            out_a.push_str(trailing_ws_a);
        }

        let after_cfg = if self.config_replacements.is_empty() {
            out_a
        } else {
            apply_replacements(&out_a, &self.config_replacements)
        };

        // Step B: Conservative fuzzy/phonetic scan over 1-to-3 word spans.
        tokens = tokenize(&after_cfg);
        let mut out_b = String::with_capacity(after_cfg.len());
        let mut idx = 0;
        while idx < tokens.len() {
            let mut matched: Option<(usize, &str, bool)> = None;
            let max_span = (tokens.len() - idx).min(3);
            for span in (1..=max_span).rev() {
                if span > 1 && has_internal_barrier(&tokens[idx..idx + span]) {
                    continue;
                }
                let heard_display = tokens[idx..idx + span]
                    .iter()
                    .map(|t| t.core.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let heard_compact = compact_alpha(&heard_display);
                if heard_compact.len() < 4 || self.is_ignored(&heard_display) {
                    continue;
                }
                // Skip exact canonical matches (including exact case) and multi-word spans that swallow canonical terms.
                if self.canonical.iter().any(|c| c.text == heard_display) {
                    if span == 1 {
                        break;
                    }
                    continue;
                }
                if span > 1
                    && !self
                        .canonical
                        .iter()
                        .any(|c| c.text.eq_ignore_ascii_case(&heard_display))
                    && tokens[idx..idx + span].iter().any(|t| {
                        !t.core.is_empty()
                            && self
                                .canonical
                                .iter()
                                .any(|c| c.text.eq_ignore_ascii_case(&t.core))
                    })
                {
                    continue;
                }
                if let Some((target_text, is_autofix)) = self.find_fuzzy_match(&heard_display, &heard_compact, span) {
                    matched = Some((span, target_text, is_autofix));
                    break;
                }
            }

            if let Some((span, target_text, is_autofix)) = matched {
                let first = &tokens[idx];
                let last = &tokens[idx + span - 1];
                let heard = tokens[idx..idx + span]
                    .iter()
                    .map(|t| t.core.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                if is_autofix {
                    out_b.push_str(&first.leading_ws);
                    out_b.push_str(&first.leading_punct);
                    out_b.push_str(target_text);
                    out_b.push_str(&last.trailing_punct);
                    auto_fixes.push(AutoFix {
                        heard,
                        replaced_with: target_text.to_string(),
                    });
                    idx += span;
                    continue;
                } else {
                    suggestions.push(CandidateSuggestion {
                        heard,
                        suggested: target_text.to_string(),
                    });
                }
            }

            let t = &tokens[idx];
            out_b.push_str(&t.leading_ws);
            out_b.push_str(&t.leading_punct);
            out_b.push_str(&t.core);
            out_b.push_str(&t.trailing_punct);
            idx += 1;
        }
        let trailing_ws_b = extract_trailing_ws(&after_cfg);
        if !trailing_ws_b.is_empty() && !out_b.ends_with(trailing_ws_b) {
            out_b.push_str(trailing_ws_b);
        }

        ProcessResult {
            text: out_b,
            auto_fixes,
            suggestions,
        }
    }

    fn match_explicit(&self, tokens: &[Token], start: usize) -> Option<(&ExplicitRule, usize)> {
        for rule in &self.explicit_rules {
            let n = rule.from_tokens.len();
            if n == 0 || start + n > tokens.len() {
                continue;
            }
            if n > 1 && has_internal_barrier(&tokens[start..start + n]) {
                continue;
            }
            let ok = rule
                .from_tokens
                .iter()
                .zip(&tokens[start..start + n])
                .all(|(r, t)| t.core.eq_ignore_ascii_case(r));
            if ok {
                return Some((rule, n));
            }
        }
        None
    }

    fn find_fuzzy_match(
        &self,
        heard_display: &str,
        heard_compact: &str,
        span: usize,
    ) -> Option<(&str, bool)> {
        let heard_phon = phonetic_key(heard_display);
        let heard_first = heard_phon.chars().next();
        let mut best_auto: Option<((usize, usize), &str)> = None;
        let mut best_sugg: Option<((usize, usize), &str)> = None;

        for canon in &self.canonical {
            Self::consider_fuzzy_candidate(
                heard_compact,
                &heard_phon,
                heard_first,
                span,
                &canon.compact,
                &canon.phonetic,
                canon.word_count,
                &canon.text,
                &mut best_auto,
                &mut best_sugg,
            );
        }

        // Also match unseen ASR spelling variants against taught explicit aliases (len >= 5).
        for rule in &self.explicit_rules {
            if rule.from_compact.len() < 5 {
                continue;
            }
            if heard_display.eq_ignore_ascii_case(&rule.to)
                || heard_compact == compact_alpha(&rule.to)
            {
                continue;
            }
            Self::consider_fuzzy_candidate(
                heard_compact,
                &heard_phon,
                heard_first,
                span,
                &rule.from_compact,
                &rule.from_phonetic,
                rule.from_tokens.len().max(1),
                &rule.to,
                &mut best_auto,
                &mut best_sugg,
            );
        }

        if let Some((_, target)) = best_auto {
            Some((target, true))
        } else if let Some((_, target)) = best_sugg {
            Some((target, false))
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn consider_fuzzy_candidate<'a>(
        heard_compact: &str,
        heard_phon: &str,
        heard_first: Option<char>,
        span: usize,
        cand_compact: &str,
        cand_phonetic: &str,
        cand_word_count: usize,
        target: &'a str,
        best_auto: &mut Option<((usize, usize), &'a str)>,
        best_sugg: &mut Option<((usize, usize), &'a str)>,
    ) {
        let clen = cand_compact.len();
        if clen < 5 {
            return;
        }
        // Don't let unrelated multi-word spans match a single short word wildly.
        if span > cand_word_count + 2 {
            return;
        }
        if heard_compact == cand_compact {
            let score = (0usize, 0usize);
            if best_auto.is_none_or(|(b, _)| score < b) {
                *best_auto = Some((score, target));
            }
            return;
        }
        let cand_first = cand_phonetic.chars().next();
        let same_onset = heard_first.is_some() && heard_first == cand_first;
        let th_t_onset = matches!(
            (heard_first, cand_first),
            (Some('T'), Some('t')) | (Some('t'), Some('T'))
        );
        if !same_onset && !(th_t_onset && clen >= 6) {
            return;
        }
        let len_diff = (heard_compact.len() as isize - clen as isize).unsigned_abs();
        if len_diff > 3 {
            return;
        }
        let raw_dist = levenshtein(heard_compact, cand_compact);
        let phon_dist = levenshtein(heard_phon, cand_phonetic);
        let score = (raw_dist, phon_dist);

        if same_onset && clen >= 7 && len_diff <= 1 && raw_dist == 1 && phon_dist <= 1 {
            if best_auto.is_none_or(|(b, _)| score < b) {
                *best_auto = Some((score, target));
            }
        } else if (same_onset && (5..=6).contains(&clen) && raw_dist == 1 && phon_dist <= 1)
            || (same_onset && clen >= 7 && raw_dist == 2 && phon_dist <= 1 && len_diff <= 2)
            || (clen >= 6 && raw_dist <= 3 && phon_dist <= 1 && len_diff <= 3)
        {
            if best_sugg.is_none_or(|(b, _)| score < b) {
                *best_sugg = Some((score, target));
            }
        }
    }
}

pub fn parse_dictionary(text: &str) -> Dictionary {
    let mut dict = Dictionary::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('!') {
            let phrase = rest.trim();
            if !phrase.is_empty() {
                if dict.ignored.insert(phrase.to_lowercase()) {
                    dict.ignored_rule_count += 1;
                }
                let compact = compact_alpha(phrase);
                if !compact.is_empty() {
                    dict.ignored.insert(compact);
                }
            }
            continue;
        }
        if let Some((left, right)) = trimmed.split_once("=>") {
            let from = left.trim();
            let to = right.trim();
            if !from.is_empty() && !to.is_empty() {
                let from_tokens = split_lower_words(from);
                if !from_tokens.is_empty() {
                    dict.explicit_rules.push(ExplicitRule {
                        from_tokens,
                        from_raw: from.to_string(),
                        to: to.to_string(),
                        from_compact: compact_alpha(from),
                        from_phonetic: phonetic_key(from),
                    });
                }
                dict.add_canonical(to);
            }
            continue;
        }
        dict.add_canonical(trimmed);
    }
    dict
}

fn ensure_dictionary_file(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::write(path, DEFAULT_DICTIONARY_TEMPLATE)
        .map_err(|e| format!("failed to create {}: {e}", path.display()))?;
    Ok(())
}

pub fn append_canonical(path: &Path, term: &str) -> Result<(), String> {
    ensure_dictionary_file(path)?;
    let _ = append_unique_line(path, term.trim())?;
    Ok(())
}

pub fn append_mapping(path: &Path, heard: &str, canonical: &str) -> Result<(), String> {
    ensure_dictionary_file(path)?;
    let line = format!("{} => {}", heard.trim(), canonical.trim());
    let _ = append_unique_line(path, &line)?;
    Ok(())
}

pub fn append_ignore(path: &Path, phrase: &str) -> Result<(), String> {
    ensure_dictionary_file(path)?;
    let line = format!("!{}", phrase.trim());
    let _ = append_unique_line(path, &line)?;
    Ok(())
}

/// Append a canonical term and any deduplicated `heard => canonical` mappings, returning how many new lines were written.
pub fn append_teach_entries(
    path: &Path,
    canonical: &str,
    mappings: &[String],
) -> Result<usize, String> {
    let target = canonical.trim();
    if target.is_empty() {
        return Err("target word cannot be empty".to_string());
    }
    ensure_dictionary_file(path)?;
    let mut added = 0usize;
    if append_unique_line(path, target)? {
        added += 1;
    }
    for raw_heard in mappings {
        let heard = raw_heard.trim();
        if heard.is_empty() || heard.eq_ignore_ascii_case(target) {
            continue;
        }
        let line = format!("{heard} => {target}");
        if append_unique_line(path, &line)? {
            added += 1;
        }
    }
    Ok(added)
}

fn append_unique_line(path: &Path, new_line: &str) -> Result<bool, String> {
    let existing = fs::read_to_string(path).unwrap_or_default();
    if existing
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case(new_line.trim()))
    {
        return Ok(false);
    }
    let needs_leading_newline = !existing.is_empty() && !existing.ends_with('\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    if needs_leading_newline {
        writeln!(file).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    }
    writeln!(file, "{new_line}").map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(true)
}

pub struct DictionaryManager {
    path: PathBuf,
    last_modified: Option<SystemTime>,
    current: Arc<Dictionary>,
}

impl DictionaryManager {
    pub fn load_or_create(
        path: PathBuf,
        extra_hotwords: &[String],
        config_replacements: &[ReplacementRule],
    ) -> Result<Self, String> {
        ensure_dictionary_file(&path)?;
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        let last_modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        let current = Arc::new(Dictionary::from_text_with_extras(
            &raw,
            extra_hotwords,
            config_replacements,
        ));
        Ok(Self {
            path,
            last_modified,
            current,
        })
    }

    pub fn reload_if_changed(
        &mut self,
        extra_hotwords: &[String],
        config_replacements: &[ReplacementRule],
    ) -> bool {
        let modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if modified == self.last_modified {
            return false;
        }
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return false;
        };
        self.last_modified = modified;
        self.current = Arc::new(Dictionary::from_text_with_extras(
            &raw,
            extra_hotwords,
            config_replacements,
        ));
        true
    }

    pub fn force_reload(
        &mut self,
        extra_hotwords: &[String],
        config_replacements: &[ReplacementRule],
    ) -> Result<(), String> {
        ensure_dictionary_file(&self.path)?;
        let raw = fs::read_to_string(&self.path)
            .map_err(|e| format!("failed to read {}: {e}", self.path.display()))?;
        self.last_modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        self.current = Arc::new(Dictionary::from_text_with_extras(
            &raw,
            extra_hotwords,
            config_replacements,
        ));
        Ok(())
    }

    pub fn current(&self) -> Arc<Dictionary> {
        Arc::clone(&self.current)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSuggestion {
    pub heard: String,
    pub suggested: String,
    pub count: usize,
    pub last_seen: DateTime<Utc>,
}

pub struct SuggestionStore {
    path: PathBuf,
    items: Vec<PendingSuggestion>,
}

impl SuggestionStore {
    pub fn open(path: PathBuf) -> Self {
        let items = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<PendingSuggestion>>(&raw).ok())
            .unwrap_or_default();
        Self { path, items }
    }

    pub fn items(&self) -> &[PendingSuggestion] {
        &self.items
    }

    pub fn record_many(&mut self, candidates: &[CandidateSuggestion]) -> bool {
        if candidates.is_empty() {
            return false;
        }
        let now = Utc::now();
        let mut changed = false;
        for c in candidates {
            if let Some(existing) = self.items.iter_mut().find(|it| {
                it.heard.eq_ignore_ascii_case(&c.heard)
                    && it.suggested.eq_ignore_ascii_case(&c.suggested)
            }) {
                existing.count += 1;
                existing.last_seen = now;
            } else {
                self.items.push(PendingSuggestion {
                    heard: c.heard.clone(),
                    suggested: c.suggested.clone(),
                    count: 1,
                    last_seen: now,
                });
            }
            changed = true;
        }
        if changed {
            self.sort_and_save();
        }
        changed
    }

    /// Idempotent merge for repeated history scans (keeps `max(existing, scanned)` count).
    pub fn record_from_scan(&mut self, scanned: &[CandidateSuggestion]) -> bool {
        if scanned.is_empty() {
            return false;
        }
        let mut counts: Vec<(String, String, usize)> = Vec::new();
        for c in scanned {
            if let Some(slot) = counts.iter_mut().find(|(h, s, _)| {
                h.eq_ignore_ascii_case(&c.heard) && s.eq_ignore_ascii_case(&c.suggested)
            }) {
                slot.2 += 1;
            } else {
                counts.push((c.heard.clone(), c.suggested.clone(), 1));
            }
        }
        let now = Utc::now();
        let mut changed = false;
        for (heard, suggested, count) in counts {
            if let Some(existing) = self.items.iter_mut().find(|it| {
                it.heard.eq_ignore_ascii_case(&heard)
                    && it.suggested.eq_ignore_ascii_case(&suggested)
            }) {
                if count > existing.count {
                    existing.count = count;
                    existing.last_seen = now;
                    changed = true;
                }
            } else {
                self.items.push(PendingSuggestion {
                    heard,
                    suggested,
                    count,
                    last_seen: now,
                });
                changed = true;
            }
        }
        if changed {
            self.sort_and_save();
        }
        changed
    }

    pub fn remove(&mut self, idx: usize) -> Option<PendingSuggestion> {
        if idx >= self.items.len() {
            return None;
        }
        let item = self.items.remove(idx);
        let _ = self.save();
        Some(item)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        let _ = self.save();
    }

    pub fn prune_known(&mut self, dict: &Dictionary) -> bool {
        let before = self.items.len();
        self.items.retain(|it| {
            if dict.is_ignored(&it.heard) {
                return false;
            }
            if it.heard.eq_ignore_ascii_case(&it.suggested) {
                return !dict.has_canonical(&it.suggested);
            }
            !dict.has_explicit_rule_for(&it.heard)
        });
        let changed = self.items.len() != before;
        if changed {
            let _ = self.save();
        }
        changed
    }

    fn sort_and_save(&mut self) {
        self.items
            .sort_by(|a, b| b.count.cmp(&a.count).then_with(|| b.last_seen.cmp(&a.last_seen)));
        let _ = self.save();
    }

    fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        let body = serde_json::to_string_pretty(&self.items)
            .map_err(|e| format!("failed to serialize suggestions: {e}"))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, body).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
        fs::rename(&tmp, &self.path)
            .map_err(|e| format!("failed to replace {}: {e}", self.path.display()))?;
        Ok(())
    }
}

pub fn scan_history(
    dict: &Dictionary,
    entries: &[HistoryEntry],
) -> (Vec<AutoFix>, Vec<CandidateSuggestion>) {
    let mut fixes = Vec::new();
    let mut suggs = Vec::new();
    let mut acronym_counts: std::collections::HashMap<String, (String, usize)> =
        std::collections::HashMap::new();

    for entry in entries {
        let res = dict.process(&entry.text);
        fixes.extend(res.auto_fixes);
        suggs.extend(res.suggestions);

        let tokens = tokenize(&entry.text);
        let mut i = 0;
        while i < tokens.len() {
            // Check 2-token adjacent ALL-CAPS acronym pairs first (e.g., "XYZ API").
            if i + 1 < tokens.len()
                && !has_internal_barrier(&tokens[i..i + 2])
                && is_caps_acronym(&tokens[i].core, 2, 6)
                && is_caps_acronym(&tokens[i + 1].core, 2, 6)
            {
                let pair = format!("{} {}", tokens[i].core, tokens[i + 1].core);
                let compact = compact_alpha(&pair);
                if (4..=10).contains(&compact.len())
                    && !dict.has_canonical(&pair)
                    && !dict.has_explicit_rule_for(&pair)
                    && !dict.is_ignored(&pair)
                {
                    let slot = acronym_counts
                        .entry(compact)
                        .or_insert_with(|| (pair, 0));
                    slot.1 += 1;
                    i += 2;
                    continue;
                }
            }
            if is_caps_acronym(&tokens[i].core, 3, 8) {
                let term = tokens[i].core.clone();
                let compact = compact_alpha(&term);
                if !dict.has_canonical(&term)
                    && !dict.has_explicit_rule_for(&term)
                    && !dict.is_ignored(&term)
                {
                    let slot = acronym_counts
                        .entry(compact)
                        .or_insert_with(|| (term, 0));
                    slot.1 += 1;
                }
            }
            i += 1;
        }
    }

    for (_compact, (term, count)) in acronym_counts {
        if count >= 3 {
            for _ in 0..count {
                suggs.push(CandidateSuggestion {
                    heard: term.clone(),
                    suggested: term.clone(),
                });
            }
        }
    }

    (fixes, suggs)
}

fn is_caps_acronym(core: &str, min_len: usize, max_len: usize) -> bool {
    let len = core.len();
    len >= min_len && len <= max_len && core.bytes().all(|b| b.is_ascii_uppercase())
}

#[derive(Debug, Clone)]
struct Token {
    leading_ws: String,
    leading_punct: String,
    core: String,
    trailing_punct: String,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut iter = text.char_indices().peekable();
    while let Some(&(start, _)) = iter.peek() {
        let mut ws_end = start;
        while let Some(&(i, ch)) = iter.peek() {
            if ch.is_whitespace() {
                ws_end = i + ch.len_utf8();
                iter.next();
            } else {
                break;
            }
        }
        let leading_ws = text[start..ws_end].to_string();
        if iter.peek().is_none() {
            break;
        }
        let word_start = ws_end;
        let mut word_end = word_start;
        while let Some(&(i, ch)) = iter.peek() {
            if ch.is_whitespace() {
                break;
            }
            word_end = i + ch.len_utf8();
            iter.next();
        }
        let raw = &text[word_start..word_end];
        let (lp, core, tp) = split_affixes(raw);
        tokens.push(Token {
            leading_ws,
            leading_punct: lp.to_string(),
            core: core.to_string(),
            trailing_punct: tp.to_string(),
        });
    }
    tokens
}

fn split_affixes(raw: &str) -> (&str, &str, &str) {
    let first_alnum = raw.find(|c: char| c.is_alphanumeric());
    let Some(start) = first_alnum else {
        return (raw, "", "");
    };
    let last_alnum_end = raw
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(raw.len());
    (&raw[..start], &raw[start..last_alnum_end], &raw[last_alnum_end..])
}

fn extract_trailing_ws(text: &str) -> &str {
    let trimmed_end = text.trim_end().len();
    &text[trimmed_end..]
}

fn has_internal_barrier(span: &[Token]) -> bool {
    // Do not fuse words across sentence/clause punctuation or newlines.
    for (i, t) in span.iter().enumerate() {
        if i > 0
            && (t.leading_ws.contains('\n')
                || t.leading_punct.chars().any(is_barrier_char))
        {
            return true;
        }
        if i + 1 < span.len() && t.trailing_punct.chars().any(is_barrier_char) {
            return true;
        }
    }
    false
}

fn is_barrier_char(c: char) -> bool {
    matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '(' | ')' | '[' | ']' | '"')
}

fn split_lower_words(s: &str) -> Vec<String> {
    tokenize(s)
        .into_iter()
        .map(|t| t.core.to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

pub fn compact_alpha(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Lightweight English phonetic skeleton for conservative ASR mishearing matching.
pub fn phonetic_key(s: &str) -> String {
    let letters: Vec<char> = s
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if letters.is_empty() {
        return String::new();
    }

    let mut norm = String::with_capacity(letters.len());
    let mut i = 0;
    if letters.len() >= 2 {
        match (letters[0], letters[1]) {
            ('k', 'n') | ('g', 'n') => i = 1,
            ('w', 'r') => i = 1,
            _ => {}
        }
    }
    while i < letters.len() {
        let c = letters[i];
        let next = letters.get(i + 1).copied();
        match (c, next) {
            ('p', Some('h')) => {
                norm.push('f');
                i += 2;
            }
            ('c', Some('k')) => {
                norm.push('k');
                i += 2;
            }
            ('q', Some('u')) => {
                norm.push_str("kw");
                i += 2;
            }
            ('d', Some('g')) => {
                norm.push('j');
                i += 2;
            }
            ('w', Some('h')) => {
                norm.push('w');
                i += 2;
            }
            ('s', Some('h')) => {
                norm.push('S');
                i += 2;
            }
            ('c', Some('h')) => {
                norm.push('C');
                i += 2;
            }
            ('t', Some('h')) => {
                norm.push('T');
                i += 2;
            }
            ('c', Some(n)) if matches!(n, 'e' | 'i' | 'y') => {
                norm.push('s');
                i += 1;
            }
            ('c', _) | ('q', _) => {
                norm.push('k');
                i += 1;
            }
            ('x', _) => {
                norm.push_str("ks");
                i += 1;
            }
            ('z', _) => {
                norm.push('s');
                i += 1;
            }
            _ => {
                norm.push(c);
                i += 1;
            }
        }
    }

    let mut out = String::with_capacity(norm.len());
    let mut prev: Option<char> = None;
    for (idx, ch) in norm.chars().enumerate() {
        let is_vowel = matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
        if idx > 0 && is_vowel {
            continue;
        }
        if prev != Some(ch) {
            out.push(ch);
            prev = Some(ch);
        }
    }
    out
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.is_empty() {
        return bc.len();
    }
    if bc.is_empty() {
        return ac.len();
    }
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0usize; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bc.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict_with(lines: &str) -> Dictionary {
        Dictionary::from_text(lines)
    }

    #[test]
    fn parses_plain_mappings_ignores_and_merges_config() {
        let extra_hw = vec!["PostgreSQL".to_string()];
        let d = Dictionary::from_text_with_extras(
            "# comment\nTinyQuill\ntiny quilt => TinyQuill\n!ignore me\n\nCaldera\n",
            &extra_hw,
            &[],
        );
        let hws = d.decoder_hotwords();
        assert!(hws.contains(&"TinyQuill".to_string()));
        assert!(hws.contains(&"Caldera".to_string()));
        assert!(hws.contains(&"PostgreSQL".to_string()));
        assert!(d.is_ignored("Ignore Me"));
        assert!(d.has_explicit_rule_for("tiny quilt"));
        let stats = d.stats();
        assert_eq!(stats.canonical_count, 3);
        assert_eq!(stats.hotword_count, 3);
        assert_eq!(stats.explicit_rule_count, 1);
        assert_eq!(stats.ignored_count, 1);
    }

    #[test]
    fn autofixes_zero_edit_and_preserves_punctuation() {
        let d = dict_with("TinyQuill\nCaldera\n");
        let res = d.process("Testing \"tiny quill.\" And cal dera!");
        assert_eq!(res.text, "Testing \"TinyQuill.\" And Caldera!");
        assert_eq!(res.auto_fixes.len(), 2);
    }

    #[test]
    fn autofixes_one_edit_phonetic_on_long_terms() {
        let d = dict_with("TinyQuill\n");
        let r1 = d.process("I love tiny quilt.");
        assert_eq!(r1.text, "I love TinyQuill.");
        assert_eq!(r1.auto_fixes.len(), 1);
        let r2 = d.process("I love tiny quell.");
        assert_eq!(r2.text, "I love TinyQuill.");
    }

    #[test]
    fn borderline_near_misses_become_suggestions_not_autofixes() {
        let d = dict_with("Caldera\n");
        let r1 = d.process("Checking cal terra today.");
        assert_eq!(r1.text, "Checking cal terra today.");
        assert!(r1.auto_fixes.is_empty());
        assert_eq!(
            r1.suggestions,
            vec![CandidateSuggestion {
                heard: "cal terra".to_string(),
                suggested: "Caldera".to_string(),
            }]
        );

        let r2 = d.process("Working on calda again.");
        assert_eq!(r2.text, "Working on calda again.");
        assert!(r2.auto_fixes.is_empty());
        assert_eq!(
            r2.suggestions,
            vec![CandidateSuggestion {
                heard: "calda".to_string(),
                suggested: "Caldera".to_string(),
            }]
        );
    }

    #[test]
    fn short_terms_never_fuzzy_autofix_without_explicit_rule() {
        let d = dict_with("Nyx\n");
        let r = d.process("Hey nicks how are you?");
        assert_eq!(r.text, "Hey nicks how are you?");
        assert!(r.auto_fixes.is_empty());

        let d2 = dict_with("nicks => Nyx\n");
        let r2 = d2.process("Hey nicks, how are you?");
        assert_eq!(r2.text, "Hey Nyx, how are you?");
    }

    #[test]
    fn ignore_rule_and_sentence_boundary_prevent_false_positives() {
        let d = dict_with("TinyQuill\n!tiny quilt\n");
        let r1 = d.process("Sew a tiny quilt today.");
        assert_eq!(r1.text, "Sew a tiny quilt today.");
        assert!(r1.auto_fixes.is_empty());
        assert!(r1.suggestions.is_empty());

        let r2 = d.process("It is very tiny. Quilt is warm.");
        assert_eq!(r2.text, "It is very tiny. Quilt is warm.");
        assert!(r2.auto_fixes.is_empty());
    }

    #[test]
    fn suggestion_store_aggregates_persists_and_prunes() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_sugg_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let sugg_path = dir.join("suggestions.json");
        let dict_path = dir.join("dictionary.txt");

        let mut store = SuggestionStore::open(sugg_path.clone());
        store.record_many(&[
            CandidateSuggestion { heard: "cal terra".into(), suggested: "Caldera".into() },
            CandidateSuggestion { heard: "cal terra".into(), suggested: "Caldera".into() },
            CandidateSuggestion { heard: "calda".into(), suggested: "Caldera".into() },
        ]);
        assert_eq!(store.items()[0].heard, "cal terra");
        assert_eq!(store.items()[0].count, 2);

        let mut reloaded = SuggestionStore::open(sugg_path.clone());
        assert_eq!(reloaded.items().len(), 2);

        append_mapping(&dict_path, "cal terra", "Caldera").unwrap();
        append_ignore(&dict_path, "calda").unwrap();
        let mgr = DictionaryManager::load_or_create(dict_path, &[], &[]).unwrap();
        assert!(reloaded.prune_known(&mgr.current()));
        assert!(reloaded.items().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn six_letter_acronym_phonetic_near_miss_becomes_suggestion() {
        let d = dict_with("ABCCRM\n");
        let res = d.process("Open ABC serum please.");
        assert_eq!(res.text, "Open ABC serum please.");
        assert!(res.auto_fixes.is_empty());
        assert_eq!(
            res.suggestions,
            vec![CandidateSuggestion {
                heard: "ABC serum".to_string(),
                suggested: "ABCCRM".to_string(),
            }]
        );
    }

    #[test]
    fn scan_history_discovers_repeated_unlisted_acronyms_idempotently() {
        let d = Dictionary::default();
        let now = Utc::now();
        let entries = vec![
            HistoryEntry { timestamp: now, text: "Check XYZ API logs.".into(), duration_ms: 100 },
            HistoryEntry { timestamp: now, text: "Fix XYZ API timeout.".into(), duration_ms: 100 },
            HistoryEntry { timestamp: now, text: "Ship XYZ API patch.".into(), duration_ms: 100 },
            HistoryEntry { timestamp: now, text: "Only once FOO.".into(), duration_ms: 100 },
        ];
        let (_fixes, suggs) = scan_history(&d, &entries);
        assert_eq!(suggs.len(), 3);
        assert!(suggs.iter().all(|s| s.heard == "XYZ API" && s.suggested == "XYZ API"));

        let dir = std::env::temp_dir().join(format!(
            "tinyquill_scan_idem_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mut store = SuggestionStore::open(dir.join("suggestions.json"));
        store.record_from_scan(&suggs);
        assert_eq!(store.items().len(), 1);
        assert_eq!(store.items()[0].count, 3);
        // Second identical scan does not double count
        store.record_from_scan(&suggs);
        assert_eq!(store.items()[0].count, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_word_span_never_swallows_exact_canonical_token() {
        let d = dict_with("ABCCRM\n");
        let r1 = d.process("Use ABCCRM as our tool.");
        assert_eq!(r1.text, "Use ABCCRM as our tool.");
        assert!(r1.auto_fixes.is_empty());
        assert!(r1.suggestions.is_empty());

        let r2 = d.process("Use abccrm as our tool.");
        assert_eq!(r2.text, "Use ABCCRM as our tool.");
        assert_eq!(r2.auto_fixes.len(), 1);
        assert!(r2.suggestions.is_empty());
    }

    #[test]
    fn th_t_onset_equivalence_suggests_without_autofix_on_six_plus_char_terms() {
        let d1 = dict_with("TBCCRM\n");
        let r1 = d1.process("Check the BCCRM today.");
        assert_eq!(r1.text, "Check the BCCRM today.");
        assert!(r1.auto_fixes.is_empty());
        assert_eq!(
            r1.suggestions,
            vec![CandidateSuggestion {
                heard: "the BCCRM".to_string(),
                suggested: "TBCCRM".to_string(),
            }]
        );

        let d2 = dict_with("Thalorion\n");
        let r2 = d2.process("Visit talorion soon.");
        assert_eq!(r2.text, "Visit talorion soon.");
        assert!(r2.auto_fixes.is_empty());
        assert_eq!(
            r2.suggestions,
            vec![CandidateSuggestion {
                heard: "talorion".to_string(),
                suggested: "Thalorion".to_string(),
            }]
        );

        let d3 = dict_with("Taxis\n");
        let r3 = d3.process("Check the axis now.");
        assert_eq!(r3.text, "Check the axis now.");
        assert!(r3.auto_fixes.is_empty());
        assert!(r3.suggestions.is_empty());
    }

    #[test]
    fn explicit_alias_phonetic_matching_catches_unseen_variants() {
        let d = dict_with("shavonne => Siobhan\nnyks => Nyx\n");

        // Exact alias -> autofix via Step A.
        let r1 = d.process("Ask shavonne later.");
        assert_eq!(r1.text, "Ask Siobhan later.");
        assert_eq!(r1.auto_fixes.len(), 1);

        // 1-edit phonetic match on 8-char alias -> autofix to canonical target.
        let r2 = d.process("Ask shavonn later.");
        assert_eq!(r2.text, "Ask Siobhan later.");
        assert_eq!(r2.auto_fixes.len(), 1);

        // 2-edit phonetic match on 8-char alias -> suggestion pointing to canonical target.
        let r3 = d.process("Ask shavon later.");
        assert_eq!(r3.text, "Ask shavon later.");
        assert!(r3.auto_fixes.is_empty());
        assert_eq!(
            r3.suggestions,
            vec![CandidateSuggestion {
                heard: "shavon".to_string(),
                suggested: "Siobhan".to_string(),
            }]
        );

        // Short alias (< 5 chars) stays exact-only and never fuzzy-matches.
        let r4 = d.process("Hey nyk, how are you?");
        assert_eq!(r4.text, "Hey nyk, how are you?");
        assert!(r4.auto_fixes.is_empty());
        assert!(r4.suggestions.is_empty());
    }

    #[test]
    fn decoder_hotwords_with_priority_respects_order_cap_and_exclusion() {
        let mut lines = String::new();
        for i in 0..70 {
            lines.push_str(&format!("Term{i:02}\n"));
        }
        let d = dict_with(&lines);

        let with_extra = d.decoder_hotwords_with_priority(Some("kubectl"), None);
        assert_eq!(with_extra.len(), MAX_DECODER_HOTWORDS);
        assert_eq!(with_extra[0], "kubectl");
        assert!(with_extra.contains(&"Term00".to_string()));
        assert!(!with_extra.contains(&"Term63".to_string()));

        let without_term = d.decoder_hotwords_with_priority(None, Some("term00"));
        assert_eq!(without_term.len(), MAX_DECODER_HOTWORDS);
        assert!(!without_term.iter().any(|w| w.eq_ignore_ascii_case("Term00")));
        assert!(without_term.contains(&"Term64".to_string()));
    }

    #[test]
    fn append_teach_entries_deduplicates_and_reloads_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_teach_dict_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let dict_path = dir.join("dictionary.txt");
        let mappings = vec![
            "cube cuddle".to_string(),
            "kubectl".to_string(),
            "  ".to_string(),
            "Cube Cuddle".to_string(),
        ];
        let added1 = append_teach_entries(&dict_path, "kubectl", &mappings).unwrap();
        assert_eq!(added1, 2);
        let added2 = append_teach_entries(&dict_path, "kubectl", &mappings).unwrap();
        assert_eq!(added2, 0);

        let mgr = DictionaryManager::load_or_create(dict_path, &[], &[]).unwrap();
        let res = mgr.current().process("Run cube cuddle apply.");
        assert_eq!(res.text, "Run kubectl apply.");
        let _ = fs::remove_dir_all(&dir);
    }
}
