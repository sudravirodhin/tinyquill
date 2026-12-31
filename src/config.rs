use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const APP_DIR_NAME: &str = "tinyquill";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MicMode {
    OpenOnPress,
    #[default]
    WarmPreRoll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyChord {
    #[default]
    CtrlWin,
    RightAlt,
    CtrlShiftSpace,
}

impl HotkeyChord {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn display_label(self) -> &'static str {
        match self {
            HotkeyChord::CtrlWin => "Ctrl+Win",
            HotkeyChord::RightAlt => "Right Alt",
            HotkeyChord::CtrlShiftSpace => "Ctrl+Shift+Space",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub chord: HotkeyChord,
    pub short_tap_ms: u64,
    pub double_tap_window_ms: u64,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            chord: HotkeyChord::CtrlWin,
            short_tap_ms: 300,
            double_tap_window_ms: 550,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EarconConfig {
    pub enabled: bool,
    pub volume: f32,
}

impl Default for EarconConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: 0.20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PasteMethod {
    #[default]
    Clipboard,
    TypeUnicode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PasteConfig {
    #[serde(default)]
    pub method: PasteMethod,
    pub restore_clipboard: bool,
    pub restore_delay_ms: u64,
    pub trailing_space: bool,
}

impl Default for PasteConfig {
    fn default() -> Self {
        Self {
            method: PasteMethod::Clipboard,
            restore_clipboard: true,
            restore_delay_ms: 250,
            trailing_space: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PillPosition {
    #[default]
    BottomCenter,
    TopCenter,
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

impl PillPosition {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub const ALL: [PillPosition; 6] = [
        PillPosition::BottomCenter,
        PillPosition::TopCenter,
        PillPosition::BottomRight,
        PillPosition::BottomLeft,
        PillPosition::TopRight,
        PillPosition::TopLeft,
    ];

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn display_label(self) -> &'static str {
        match self {
            PillPosition::BottomCenter => "Bottom Center",
            PillPosition::TopCenter => "Top Center",
            PillPosition::BottomRight => "Bottom Right",
            PillPosition::BottomLeft => "Bottom Left",
            PillPosition::TopRight => "Top Right",
            PillPosition::TopLeft => "Top Left",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub enabled: bool,
    pub show_live_preview: bool,
    pub position: PillPosition,
    pub margin_x: i32,
    pub margin_y: i32,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_live_preview: true,
            position: PillPosition::BottomCenter,
            margin_x: 18,
            margin_y: 18,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrailingEllipsis {
    #[default]
    Period,
    Strip,
    Keep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeetingsConfig {
    pub output_dir: Option<String>,
    pub default_target: Option<String>,
    pub idle_stop_minutes: u32,
    pub hotkey_enabled: bool,
    pub diarization: bool,
    pub diarization_threshold: f32,
    pub min_diarization_ms: u32,
}

impl Default for MeetingsConfig {
    fn default() -> Self {
        Self {
            output_dir: None,
            default_target: None,
            idle_stop_minutes: 15,
            hotkey_enabled: true,
            diarization: true,
            diarization_threshold: 0.55,
            min_diarization_ms: 1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementRule {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub case_sensitive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language: String,
    pub model_pack: String,
    pub threads: usize,
    pub enable_paragraphing: bool,
    pub mic_mode: MicMode,
    pub pre_roll_ms: u32,
    pub tail_hold_ms: u32,
    pub trailing_ellipsis: TrailingEllipsis,
    pub hotkey: HotkeyConfig,
    pub earcons: EarconConfig,
    pub paste: PasteConfig,
    pub overlay: OverlayConfig,
    pub meetings: MeetingsConfig,
    pub hotwords: Vec<String>,
    pub hotword_score: f32,
    pub replacements: Vec<ReplacementRule>,
    pub history_limit: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "en".to_string(),
            model_pack: "en-ru-uk.tzf.gz".to_string(),
            threads: 4,
            enable_paragraphing: true,
            mic_mode: MicMode::WarmPreRoll,
            pre_roll_ms: 300,
            tail_hold_ms: 350,
            trailing_ellipsis: TrailingEllipsis::Period,
            hotkey: HotkeyConfig::default(),
            earcons: EarconConfig::default(),
            paste: PasteConfig::default(),
            overlay: OverlayConfig::default(),
            meetings: MeetingsConfig::default(),
            hotwords: Vec::new(),
            hotword_score: tinyasr::DEFAULT_CONTEXT_SCORE,
            replacements: Vec::new(),
            history_limit: 50,
        }
    }
}

impl Config {
    pub fn sanitize(&mut self) {
        self.threads = self.threads.clamp(1, 16);
        self.earcons.volume = self.earcons.volume.clamp(0.0, 1.0);
        self.hotword_score = if self.hotword_score.is_finite() {
            self.hotword_score.clamp(0.1, 5.0)
        } else {
            tinyasr::DEFAULT_CONTEXT_SCORE
        };
        self.pre_roll_ms = self.pre_roll_ms.clamp(50, 2000);
        self.tail_hold_ms = self.tail_hold_ms.clamp(0, 2000);
        self.overlay.margin_x = self.overlay.margin_x.clamp(0, 400);
        self.overlay.margin_y = self.overlay.margin_y.clamp(0, 400);
        self.meetings.diarization_threshold = if self.meetings.diarization_threshold.is_finite() {
            self.meetings.diarization_threshold.clamp(0.2, 0.95)
        } else {
            0.58
        };
        self.meetings.min_diarization_ms = self.meetings.min_diarization_ms.clamp(300, 5000);
        if self.language.trim().is_empty() {
            self.language = "en".to_string();
        }
        if self.model_pack.trim().is_empty() {
            self.model_pack = "en-ru-uk.tzf.gz".to_string();
        }
        if self.history_limit == 0 {
            self.history_limit = 50;
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
        .join("config.toml")
}

pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

pub fn history_path() -> PathBuf {
    data_dir().join("history.jsonl")
}

pub fn dictionary_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
        .join("dictionary.txt")
}

pub fn suggestions_path() -> PathBuf {
    data_dir().join("suggestions.json")
}

pub fn log_path() -> PathBuf {
    data_dir().join("tinyquill.log")
}

pub fn speakers_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
        .join("speakers.json")
}

pub fn label_speakers_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
        .join("label_speakers.txt")
}

pub fn last_meeting_speakers_path() -> PathBuf {
    data_dir().join("last_meeting_speakers.json")
}

pub fn meetings_output_dir(cfg: &Config) -> PathBuf {
    if let Some(ref custom) = cfg.meetings.output_dir {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::document_dir()
        .unwrap_or_else(data_dir)
        .join("TinyQuill")
        .join("Meetings")
}

pub fn load_or_create() -> Result<(Config, PathBuf), String> {
    let path = config_path();
    let cfg = load_or_create_at(&path)?;
    Ok((cfg, path))
}

pub fn load_or_create_at(path: &Path) -> Result<Config, String> {
    if !path.exists() {
        let cfg = Config::default();
        save_at(path, &cfg)?;
        return Ok(cfg);
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let mut cfg: Config =
        toml::from_str(&raw).map_err(|e| format!("failed to parse {}: {e}", path.display()))?;
    cfg.sanitize();
    Ok(cfg)
}

#[allow(dead_code)]
pub fn save(cfg: &Config) -> Result<(), String> {
    save_at(&config_path(), cfg)
}

pub struct ConfigManager {
    path: PathBuf,
    last_modified: Option<SystemTime>,
    current: Config,
}

impl ConfigManager {
    pub fn load_or_create() -> Result<Self, String> {
        Self::load_or_create_at(config_path())
    }

    pub fn load_or_create_at(path: PathBuf) -> Result<Self, String> {
        let current = load_or_create_at(&path)?;
        let last_modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        Ok(Self {
            path,
            last_modified,
            current,
        })
    }

    pub fn reload_if_changed(&mut self) -> Result<bool, String> {
        let modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if modified == self.last_modified {
            return Ok(false);
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|e| format!("failed to read {}: {e}", self.path.display()))?;
        let mut cfg: Config = toml::from_str(&raw)
            .map_err(|e| format!("failed to parse {}: {e}", self.path.display()))?;
        cfg.sanitize();
        self.current = cfg;
        self.last_modified = modified;
        Ok(true)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn save(&mut self) -> Result<(), String> {
        self.current.sanitize();
        save_at(&self.path, &self.current)?;
        self.last_modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        Ok(())
    }

    pub fn current(&self) -> &Config {
        &self.current
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn current_mut(&mut self) -> &mut Config {
        &mut self.current
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub fn save_at(path: &Path, cfg: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let body = toml::to_string_pretty(cfg)
        .map_err(|e| format!("failed to serialize config: {e}"))?;
    let header = "\
# TinyQuill configuration\n\
# mic_mode: \"warm_pre_roll\" (default) or \"open_on_press\" (no persistent mic icon)\n\
# tail_hold_ms: keep capturing after hotkey release before finalizing (0..=2000)\n\
# trailing_ellipsis: \"period\" (default), \"strip\", or \"keep\"\n\
# hotkey.chord: \"ctrl_win\" (default), \"right_alt\", or \"ctrl_shift_space\"\n\
# meetings.diarization: offline pure-Rust speaker clustering (lazy-downloads ~25 MB model)\n\
# hotwords: custom vocabulary phrases biased in full-context re-decodes\n\
# [[replacements]] rules apply verbatim substitutions after transcription\n\n";
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, format!("{header}{body}"))
        .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path)
        .map_err(|e| format!("failed to replace {}: {e}", path.display()))?;
    Ok(())
}

/// Apply deterministic verbatim replacement rules sequentially.
pub fn apply_replacements(text: &str, rules: &[ReplacementRule]) -> String {
    let mut out = text.to_string();
    for rule in rules {
        if rule.from.is_empty() {
            continue;
        }
        if rule.case_sensitive {
            out = out.replace(&rule.from, &rule.to);
        } else {
            out = replace_case_insensitive(&out, &rule.from, &rule.to);
        }
    }
    out
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let needle_lower = needle.to_lowercase();
    if needle_lower.is_empty() {
        return haystack.to_string();
    }
    let mut result = String::with_capacity(haystack.len());
    let mut rest = haystack;
    while !rest.is_empty() {
        // Match on character boundaries using lowercase folding slice checks.
        if let Some(byte_len) = starts_with_ignore_case(rest, &needle_lower) {
            result.push_str(replacement);
            rest = &rest[byte_len..];
        } else {
            let ch = rest.chars().next().unwrap();
            result.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    result
}

fn starts_with_ignore_case(s: &str, needle_lower: &str) -> Option<usize> {
    let mut s_chars = s.char_indices();
    let mut n_iter = needle_lower.chars();
    let mut consumed = 0usize;
    while let Some(nc) = n_iter.next() {
        let (idx, sc) = s_chars.next()?;
        let mut sc_lower = sc.to_lowercase();
        let first = sc_lower.next()?;
        if first != nc {
            return None;
        }
        // Handle multi-char lowercase expansions conservatively.
        for extra in sc_lower {
            if n_iter.next()? != extra {
                return None;
            }
        }
        consumed = idx + sc.len_utf8();
    }
    Some(consumed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrip() {
        let cfg = Config::default();
        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.language, "en");
        assert_eq!(parsed.model_pack, "en-ru-uk.tzf.gz");
        assert_eq!(parsed.mic_mode, MicMode::WarmPreRoll);
        assert_eq!(parsed.tail_hold_ms, 350);
        assert_eq!(parsed.trailing_ellipsis, TrailingEllipsis::Period);
        assert_eq!(parsed.hotkey.chord, HotkeyChord::CtrlWin);
        assert_eq!(parsed.hotkey.double_tap_window_ms, 550);
        assert_eq!(parsed.paste.method, PasteMethod::Clipboard);
        assert!(parsed.paste.trailing_space);
        assert_eq!(parsed.overlay.position, PillPosition::BottomCenter);
        assert_eq!(parsed.overlay.margin_x, 18);
        assert_eq!(parsed.overlay.margin_y, 18);
        assert_eq!(parsed.threads, 4);
        assert!((parsed.hotword_score - tinyasr::DEFAULT_CONTEXT_SCORE).abs() < 1e-4);
    }

    #[test]
    fn apply_replacements_case_modes() {
        let rules = vec![
            ReplacementRule {
                from: "tiny quill".to_string(),
                to: "TinyQuill".to_string(),
                case_sensitive: false,
            },
            ReplacementRule {
                from: "API".to_string(),
                to: "REST API".to_string(),
                case_sensitive: true,
            },
        ];
        assert_eq!(
            apply_replacements("Tiny quill has an API and an api.", &rules),
            "TinyQuill has an REST API and an api."
        );
    }

    #[test]
    fn paste_method_serde_roundtrip_and_legacy_default() {
        let legacy: Config = toml::from_str(
            "[paste]\nrestore_clipboard = false\nrestore_delay_ms = 120\ntrailing_space = false\n",
        )
        .unwrap();
        assert_eq!(legacy.paste.method, PasteMethod::Clipboard);
        assert!(!legacy.paste.restore_clipboard);

        let mut cfg = Config::default();
        cfg.paste.method = PasteMethod::TypeUnicode;
        let encoded = toml::to_string_pretty(&cfg).unwrap();
        assert!(encoded.contains("method = \"type_unicode\""));
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.paste.method, PasteMethod::TypeUnicode);
    }

    #[test]
    fn config_manager_reloads_preserves_invalid_and_skips_self_save() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_cfg_mgr_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("config.toml");

        let mut mgr = ConfigManager::load_or_create_at(path.clone()).unwrap();
        assert_eq!(mgr.current().tail_hold_ms, 350);
        assert!(!mgr.reload_if_changed().unwrap());

        // Saving updates last_modified so immediate reload is a no-op.
        mgr.current_mut().tail_hold_ms = 420;
        mgr.save().unwrap();
        assert!(!mgr.reload_if_changed().unwrap());
        assert_eq!(mgr.current().tail_hold_ms, 420);

        // External valid edit triggers reload (bump mtime with a short sleep).
        std::thread::sleep(std::time::Duration::from_millis(25));
        let mut external = mgr.current().clone();
        external.tail_hold_ms = 600;
        save_at(&path, &external).unwrap();
        assert!(mgr.reload_if_changed().unwrap());
        assert_eq!(mgr.current().tail_hold_ms, 600);

        // Invalid TOML returns Err and preserves last valid config.
        std::thread::sleep(std::time::Duration::from_millis(25));
        fs::write(&path, "tail_hold_ms = [not valid toml").unwrap();
        assert!(mgr.reload_if_changed().is_err());
        assert_eq!(mgr.current().tail_hold_ms, 600);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn meetings_config_defaults_roundtrip_and_output_dir() {
        let mut cfg = Config::default();
        assert_eq!(cfg.meetings.output_dir, None);
        assert_eq!(cfg.meetings.default_target, None);
        assert_eq!(cfg.meetings.idle_stop_minutes, 15);
        assert!(cfg.meetings.hotkey_enabled);
        assert!(meetings_output_dir(&cfg).ends_with(Path::new("TinyQuill").join("Meetings")));

        cfg.meetings.output_dir = Some("C:\\Meetings\\Custom".to_string());
        cfg.meetings.default_target = Some("Discord.exe".to_string());
        cfg.meetings.idle_stop_minutes = 0;
        cfg.meetings.hotkey_enabled = false;
        assert_eq!(
            meetings_output_dir(&cfg),
            PathBuf::from("C:\\Meetings\\Custom")
        );

        let encoded = toml::to_string_pretty(&cfg).unwrap();
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.meetings, cfg.meetings);
    }

    #[test]
    fn trailing_ellipsis_and_diarization_config_roundtrip_and_sanitize() {
        let mut cfg = Config::default();
        assert_eq!(cfg.trailing_ellipsis, TrailingEllipsis::Period);
        assert!(cfg.meetings.diarization);
        assert!((cfg.meetings.diarization_threshold - 0.55).abs() < 1e-4);
        assert_eq!(cfg.meetings.min_diarization_ms, 1000);

        cfg.trailing_ellipsis = TrailingEllipsis::Strip;
        cfg.meetings.diarization_threshold = 9.0;
        cfg.meetings.min_diarization_ms = 50;
        cfg.sanitize();
        assert!((cfg.meetings.diarization_threshold - 0.95).abs() < 1e-4);
        assert_eq!(cfg.meetings.min_diarization_ms, 300);

        let encoded = toml::to_string_pretty(&cfg).unwrap();
        assert!(encoded.contains("trailing_ellipsis = \"strip\""));
        let decoded: Config = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.trailing_ellipsis, TrailingEllipsis::Strip);
        assert!((decoded.meetings.diarization_threshold - 0.95).abs() < 1e-4);
        assert_eq!(decoded.meetings.min_diarization_ms, 300);

        // Legacy TOML missing new fields keeps defaults.
        let legacy: Config = toml::from_str("[meetings]\nidle_stop_minutes = 10\n").unwrap();
        assert_eq!(legacy.trailing_ellipsis, TrailingEllipsis::Period);
        assert!(legacy.meetings.diarization);
        assert_eq!(legacy.meetings.min_diarization_ms, 1000);
    }
}
