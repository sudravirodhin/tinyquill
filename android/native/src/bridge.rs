use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tinyquill_core::asr::{StreamingAsrSession, TranscriptOutcome};
use tinyquill_core::config_types::TrailingEllipsis;
use tinyquill_core::dictionary::{
    self, AutoFix, CandidateSuggestion, Dictionary, MAX_DECODER_HOTWORDS,
};
use tinyquill_core::history::{HistoryEntry, HistoryStore};
use tinyquill_core::teach::{self, CandidateRisk, TakeDisplay, TeachCandidate, TeachSummary};

pub const DEFAULT_LANG: &str = "en";
pub const DEFAULT_HISTORY_LIMIT: usize = 200;

/// Heap-allocated engine handle owning loaded TinyASR + Silero VAD models.
pub struct EngineHandle {
    models: Arc<tinyasr::Models>,
}

impl EngineHandle {
    pub fn load(asr_path: &str, vad_path: &str, threads: i32) -> Result<Self, String> {
        let asr = Path::new(asr_path);
        let vad = Path::new(vad_path);
        if !asr.is_file() {
            return Err(format!("ASR model file not found: {asr_path}"));
        }
        if !vad.is_file() {
            return Err(format!("VAD model file not found: {vad_path}"));
        }
        let mut models = tinyasr::Models::load_file(asr, vad)
            .map_err(|e| format!("tinyasr Models::load_file failed: {e}"))?;
        let clamped_threads = (threads.max(1) as usize).clamp(1, 16);
        models.set_threads(clamped_threads);
        Ok(Self {
            models: Arc::new(models),
        })
    }

    pub fn models(&self) -> &Arc<tinyasr::Models> {
        &self.models
    }
}

/// Heap-allocated streaming session handle.
///
/// SAFETY INVARIANT: `session` holds a `'static` reference pointing to the heap allocation
/// owned by `_models` (`Arc<tinyasr::Models>`). Because Rust drops struct fields strictly in
/// declaration order, `session` MUST remain declared BEFORE `_models` so `session` is always
/// dropped before `_models` is released.
pub struct SessionHandle {
    session: StreamingAsrSession<'static>,
    dict: Dictionary,
    trailing_ellipsis: TrailingEllipsis,
    started_at: Instant,
    _models: Arc<tinyasr::Models>,
}

impl SessionHandle {
    pub fn start(
        engine: &EngineHandle,
        dict_text: &str,
        hotword_score: f32,
        trailing_ellipsis: &str,
    ) -> Result<Self, String> {
        let dict = Dictionary::from_text(dict_text);
        let hotwords = dict.decoder_hotwords();
        let ellipsis = TrailingEllipsis::from_str_lossy(trailing_ellipsis);
        let models_arc = Arc::clone(engine.models());
        let models_ptr: *const tinyasr::Models = Arc::as_ptr(&models_arc);
        // SAFETY: `models_arc` keeps the heap-allocated `tinyasr::Models` alive at a stable
        // address for the entire lifetime of `SessionHandle`, and `_models` is dropped strictly
        // after `session` in both `finish()` and `Drop`.
        let models_static: &'static tinyasr::Models = unsafe { &*models_ptr };
        let session =
            StreamingAsrSession::new(models_static, DEFAULT_LANG, &hotwords, hotword_score)?;
        Ok(Self {
            session,
            dict,
            trailing_ellipsis: ellipsis,
            started_at: Instant::now(),
            _models: models_arc,
        })
    }

    pub fn push_pcm16(&mut self, pcm16: &[i16]) -> Option<String> {
        if pcm16.is_empty() {
            return None;
        }
        let samples = pcm16_to_f32(pcm16);
        self.session.push_f32(&samples, self.trailing_ellipsis)
    }

    pub fn finish(self) -> SessionFinishDto {
        let SessionHandle {
            session,
            dict,
            trailing_ellipsis,
            started_at,
            _models,
        } = self;
        let outcome = session.finish(&dict, trailing_ellipsis);
        let duration_ms = started_at.elapsed().as_millis() as u64;
        // Explicitly drop `_models` AFTER `session` has been consumed.
        drop(_models);
        SessionFinishDto::from_outcome(outcome, duration_ms)
    }
}

pub fn pcm16_to_f32(pcm16: &[i16]) -> Vec<f32> {
    pcm16.iter().map(|&s| f32::from(s) / 32768.0_f32).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoFixDto {
    pub heard: String,
    pub replaced_with: String,
}

impl From<AutoFix> for AutoFixDto {
    fn from(v: AutoFix) -> Self {
        Self {
            heard: v.heard,
            replaced_with: v.replaced_with,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionDto {
    pub heard: String,
    pub suggested: String,
}

impl From<CandidateSuggestion> for SuggestionDto {
    fn from(v: CandidateSuggestion) -> Self {
        Self {
            heard: v.heard,
            suggested: v.suggested,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFinishDto {
    pub text: String,
    pub auto_fixes: Vec<AutoFixDto>,
    pub suggestions: Vec<SuggestionDto>,
    pub duration_ms: u64,
}

impl SessionFinishDto {
    pub fn from_outcome(outcome: TranscriptOutcome, duration_ms: u64) -> Self {
        Self {
            text: outcome.text,
            auto_fixes: outcome.auto_fixes.into_iter().map(Into::into).collect(),
            suggestions: outcome.suggestions.into_iter().map(Into::into).collect(),
            duration_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryStatsDto {
    pub canonical_count: usize,
    pub hotword_count: usize,
    pub max_hotwords: usize,
    pub explicit_rule_count: usize,
    pub ignored_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeDisplayDto {
    pub heard_with_hotword: String,
    pub heard_without_hotword: String,
    pub used_carrier: bool,
}

impl From<TakeDisplay> for TakeDisplayDto {
    fn from(v: TakeDisplay) -> Self {
        Self {
            heard_with_hotword: v.heard_with_hotword,
            heard_without_hotword: v.heard_without_hotword,
            used_carrier: v.used_carrier,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeachCandidateDto {
    pub heard: String,
    pub target: String,
    pub seen_with_hotword: usize,
    pub seen_without_hotword: usize,
    pub risk_kind: String,
    pub risk_reason: Option<String>,
    pub selected_by_default: bool,
}

impl From<TeachCandidate> for TeachCandidateDto {
    fn from(c: TeachCandidate) -> Self {
        let (risk_kind, risk_reason) = match c.risk {
            CandidateRisk::Safe => ("safe".to_string(), None),
            CandidateRisk::AlreadyMatchesTarget => ("already_matches_target".to_string(), None),
            CandidateRisk::AlreadyInDictionary => ("already_in_dictionary".to_string(), None),
            CandidateRisk::ShortOrCommonWord { reason } => {
                ("short_or_common_word".to_string(), Some(reason))
            }
        };
        Self {
            heard: c.heard,
            target: c.target,
            seen_with_hotword: c.seen_with_hotword,
            seen_without_hotword: c.seen_without_hotword,
            risk_kind,
            risk_reason,
            selected_by_default: c.selected_by_default,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeachEvaluateDto {
    pub target: String,
    pub takes_completed: usize,
    pub hotword_exact_matches: usize,
    pub takes: Vec<Option<TakeDisplayDto>>,
    pub candidates: Vec<TeachCandidateDto>,
    pub proposed_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntryDto {
    pub timestamp: String,
    pub text: String,
    pub duration_ms: u64,
}

impl From<HistoryEntry> for HistoryEntryDto {
    fn from(e: HistoryEntry) -> Self {
        Self {
            timestamp: e.timestamp.to_rfc3339(),
            text: e.text,
            duration_ms: e.duration_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSuggestionsDto {
    pub auto_fixes: Vec<AutoFixDto>,
    pub suggestions: Vec<SuggestionDto>,
}

pub fn validate_dictionary(dict_text: &str) -> Result<String, String> {
    let dict = Dictionary::from_text(dict_text);
    let stats = dict.stats();
    let dto = DictionaryStatsDto {
        canonical_count: stats.canonical_count,
        hotword_count: stats.hotword_count,
        max_hotwords: MAX_DECODER_HOTWORDS,
        explicit_rule_count: stats.explicit_rule_count,
        ignored_count: stats.ignored_count,
    };
    serde_json::to_string(&dto).map_err(|e| format!("failed to serialize dictionary stats: {e}"))
}

pub fn build_teach_evaluate_dto(
    displays: Vec<Option<TakeDisplay>>,
    summary: TeachSummary,
    existing_dict: &Dictionary,
) -> TeachEvaluateDto {
    let mut proposed_lines = Vec::new();
    if !summary.target.is_empty() && !existing_dict.has_canonical(&summary.target) {
        proposed_lines.push(summary.target.clone());
    }
    for cand in &summary.candidates {
        if cand.selected_by_default && !existing_dict.has_explicit_rule_for(&cand.heard) {
            proposed_lines.push(format!("{} => {}", cand.heard, cand.target));
        }
    }
    TeachEvaluateDto {
        target: summary.target,
        takes_completed: summary.takes_completed,
        hotword_exact_matches: summary.hotword_exact_matches,
        takes: displays.into_iter().map(|d| d.map(Into::into)).collect(),
        candidates: summary.candidates.into_iter().map(Into::into).collect(),
        proposed_lines,
    }
}

pub fn teach_evaluate(
    engine: &EngineHandle,
    target_word: &str,
    dict_text: &str,
    hotword_score: f32,
    takes_pcm16: &[Option<&[i16]>],
) -> Result<String, String> {
    let dict = Dictionary::from_text(dict_text);
    let converted: Vec<Option<Vec<f32>>> = takes_pcm16
        .iter()
        .map(|opt| opt.filter(|s| !s.is_empty()).map(pcm16_to_f32))
        .collect();
    let slices: Vec<Option<&[f32]>> = converted.iter().map(|opt| opt.as_deref()).collect();
    let (displays, summary) = teach::evaluate_takes_from_samples(
        engine.models(),
        DEFAULT_LANG,
        target_word,
        &dict,
        hotword_score,
        &slices,
    )?;
    let dto = build_teach_evaluate_dto(displays, summary, &dict);
    serde_json::to_string(&dto).map_err(|e| format!("failed to serialize teach evaluation: {e}"))
}

pub fn history_append(history_path: &str, text: &str, duration_ms: i64) -> Result<String, String> {
    let mut store = HistoryStore::open(PathBuf::from(history_path), DEFAULT_HISTORY_LIMIT);
    let entry = store.record(text, duration_ms.max(0) as u64)?;
    let dto = HistoryEntryDto::from(entry);
    serde_json::to_string(&dto).map_err(|e| format!("failed to serialize history entry: {e}"))
}

pub fn history_list(history_path: &str, limit: i32) -> Result<String, String> {
    let clamped = (limit.max(1) as usize).clamp(1, 10_000);
    let store = HistoryStore::open(PathBuf::from(history_path), clamped);
    let entries: Vec<HistoryEntryDto> = store
        .recent(clamped)
        .into_iter()
        .cloned()
        .map(HistoryEntryDto::from)
        .collect();
    serde_json::to_string(&entries).map_err(|e| format!("failed to serialize history list: {e}"))
}

pub fn scan_suggestions(history_path: &str, dict_text: &str) -> Result<String, String> {
    let dict = Dictionary::from_text(dict_text);
    let entries = HistoryStore::load_all(Path::new(history_path));
    let (auto_fixes, suggestions) = dictionary::scan_history(&dict, &entries);
    let dto = ScanSuggestionsDto {
        auto_fixes: auto_fixes.into_iter().map(Into::into).collect(),
        suggestions: suggestions.into_iter().map(Into::into).collect(),
    };
    serde_json::to_string(&dto).map_err(|e| format!("failed to serialize scan suggestions: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "tinyquill_android_bridge_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    #[test]
    fn pcm16_to_f32_scales_extremes_and_zero() {
        let out = pcm16_to_f32(&[0, 16384, -32768, 32767]);
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[1] - 0.5).abs() < 1e-6);
        assert!((out[2] + 1.0).abs() < 1e-6);
        assert!((out[3] - (32767.0 / 32768.0)).abs() < 1e-6);
    }

    #[test]
    fn validate_dictionary_reports_counts_and_hotword_cap() {
        let mut lines = Vec::new();
        for i in 0..70 {
            lines.push(format!("CustomWord{i}"));
        }
        lines.push("tiny quilt => TinyQuill".to_string());
        lines.push("!ignore phrase".to_string());
        let json = validate_dictionary(&lines.join("\n")).expect("validate_dictionary");
        let parsed: DictionaryStatsDto = serde_json::from_str(&json).expect("valid json");
        assert_eq!(parsed.canonical_count, 71);
        assert_eq!(parsed.hotword_count, MAX_DECODER_HOTWORDS);
        assert_eq!(parsed.max_hotwords, 64);
        assert_eq!(parsed.explicit_rule_count, 1);
        assert_eq!(parsed.ignored_count, 1);
    }

    #[test]
    fn history_append_list_and_scan_suggestions_roundtrip() {
        let path = unique_temp_file("history.jsonl");
        let path_str = path.to_string_lossy().to_string();

        let first = history_append(&path_str, "Opening tiny quill now.", 1200).expect("append 1");
        let first_dto: HistoryEntryDto = serde_json::from_str(&first).expect("entry json");
        assert_eq!(first_dto.text, "Opening tiny quill now.");
        assert_eq!(first_dto.duration_ms, 1200);

        let _second = history_append(&path_str, "Testing tiny quilt today.", 850).expect("append 2");

        let list_json = history_list(&path_str, 10).expect("list");
        let list: Vec<HistoryEntryDto> = serde_json::from_str(&list_json).expect("list json");
        assert_eq!(list.len(), 2);
        // Most recent first
        assert_eq!(list[0].text, "Testing tiny quilt today.");
        assert_eq!(list[1].text, "Opening tiny quill now.");

        let scan_json =
            scan_suggestions(&path_str, "TinyQuill\ntiny quilt => TinyQuill\n").expect("scan");
        let scan: ScanSuggestionsDto = serde_json::from_str(&scan_json).expect("scan json");
        assert!(
            scan.auto_fixes
                .iter()
                .any(|f| f.replaced_with == "TinyQuill"),
            "expected explicit auto-fix for TinyQuill, got: {:?}",
            scan
        );

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn build_teach_evaluate_dto_generates_deduplicated_proposed_lines() {
        let dict = Dictionary::from_text("cube cuddle => kubectl\n");
        let summary = TeachSummary {
            target: "kubectl".to_string(),
            takes_completed: 3,
            hotword_exact_matches: 1,
            candidates: vec![
                TeachCandidate {
                    heard: "cube control".to_string(),
                    target: "kubectl".to_string(),
                    seen_with_hotword: 1,
                    seen_without_hotword: 2,
                    risk: CandidateRisk::Safe,
                    selected_by_default: true,
                },
                TeachCandidate {
                    heard: "next".to_string(),
                    target: "kubectl".to_string(),
                    seen_with_hotword: 0,
                    seen_without_hotword: 1,
                    risk: CandidateRisk::ShortOrCommonWord {
                        reason: "common English word".to_string(),
                    },
                    selected_by_default: false,
                },
            ],
        };
        let dto = build_teach_evaluate_dto(
            vec![
                Some(TakeDisplay {
                    heard_with_hotword: "kubectl".to_string(),
                    heard_without_hotword: "cube control".to_string(),
                    used_carrier: false,
                }),
                None,
                None,
            ],
            summary,
            &dict,
        );
        assert_eq!(dto.target, "kubectl");
        assert_eq!(dto.takes.len(), 3);
        assert_eq!(dto.candidates.len(), 2);
        assert_eq!(dto.candidates[0].risk_kind, "safe");
        assert_eq!(dto.candidates[1].risk_kind, "short_or_common_word");
        assert_eq!(
            dto.candidates[1].risk_reason.as_deref(),
            Some("common English word")
        );
        // `kubectl` is already canonical from `cube cuddle => kubectl`, so only the new mapping is proposed
        assert_eq!(dto.proposed_lines, vec!["cube control => kubectl"]);
    }

    #[test]
    fn engine_load_rejects_missing_model_files() {
        let err = EngineHandle::load("nonexistent_asr.tzf", "nonexistent_vad.onnx", 4)
            .err()
            .expect("should fail on missing files");
        assert!(err.contains("ASR model file not found"));
    }

    #[test]
    fn session_finish_dto_serializes_camel_case_fields() {
        let dto = SessionFinishDto::from_outcome(
            TranscriptOutcome {
                text: "Hello TinyQuill.".to_string(),
                auto_fixes: vec![AutoFix {
                    heard: "tiny quilt".to_string(),
                    replaced_with: "TinyQuill".to_string(),
                }],
                suggestions: vec![CandidateSuggestion {
                    heard: "tiny quill".to_string(),
                    suggested: "TinyQuill".to_string(),
                }],
            },
            420,
        );
        let json = serde_json::to_string(&dto).expect("serialize");
        assert!(json.contains("\"autoFixes\""));
        assert!(json.contains("\"replacedWith\""));
        assert!(json.contains("\"durationMs\":420"));
    }
}
