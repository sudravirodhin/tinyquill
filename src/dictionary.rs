use crate::config::Config;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[allow(unused_imports)]
pub use tinyquill_core::dictionary::{
    append_canonical, append_ignore, append_mapping, append_teach_entries, compact_alpha,
    levenshtein, parse_dictionary, phonetic_key, scan_history, AutoFix, CandidateSuggestion,
    Dictionary, DictionaryStats, ExplicitRule, PendingSuggestion, ProcessResult, SuggestionStore,
    MAX_DECODER_HOTWORDS,
};

/// Desktop wrapper around `tinyquill_core::dictionary::DictionaryManager` that merges `Config`
/// hotwords/replacements and logs reloads via `tracing`.
pub struct DictionaryManager {
    inner: tinyquill_core::dictionary::DictionaryManager,
}

impl DictionaryManager {
    pub fn load_or_create(path: PathBuf, cfg: &Config) -> Result<Self, String> {
        let inner = tinyquill_core::dictionary::DictionaryManager::load_or_create(
            path,
            &cfg.hotwords,
            &cfg.replacements,
        )?;
        Ok(Self { inner })
    }

    pub fn reload_if_changed(&mut self, cfg: &Config) -> bool {
        let changed = self
            .inner
            .reload_if_changed(&cfg.hotwords, &cfg.replacements);
        if changed {
            tracing::info!("reloaded {}", self.inner.path().display());
        }
        changed
    }

    pub fn force_reload(&mut self, cfg: &Config) -> Result<(), String> {
        self.inner.force_reload(&cfg.hotwords, &cfg.replacements)
    }

    pub fn current(&self) -> Arc<Dictionary> {
        self.inner.current()
    }

    pub fn path(&self) -> &Path {
        self.inner.path()
    }
}
