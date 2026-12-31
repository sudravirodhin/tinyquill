use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub timestamp: DateTime<Utc>,
    pub text: String,
    pub duration_ms: u64,
}

pub struct HistoryStore {
    path: PathBuf,
    limit: usize,
    entries: VecDeque<HistoryEntry>,
}

impl HistoryStore {
    pub fn open(path: PathBuf, limit: usize) -> Self {
        let limit = limit.max(1);
        let entries = load_entries(&path, limit);
        Self {
            path,
            limit,
            entries,
        }
    }

    pub fn record(&mut self, text: impl Into<String>, duration_ms: u64) -> Result<HistoryEntry, String> {
        let entry = HistoryEntry {
            timestamp: Utc::now(),
            text: text.into(),
            duration_ms,
        };
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        let line = serde_json::to_string(&entry)
            .map_err(|e| format!("failed to serialize history entry: {e}"))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("failed to open {}: {e}", self.path.display()))?;
        writeln!(file, "{line}")
            .map_err(|e| format!("failed to append history: {e}"))?;

        self.entries.push_front(entry.clone());
        while self.entries.len() > self.limit {
            self.entries.pop_back();
        }
        Ok(entry)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn latest(&self) -> Option<&HistoryEntry> {
        self.entries.front()
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn recent(&self, count: usize) -> Vec<&HistoryEntry> {
        self.entries.iter().take(count).collect()
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn get(&self, index: usize) -> Option<&HistoryEntry> {
        self.entries.get(index)
    }

    pub fn load_all(path: &Path) -> Vec<HistoryEntry> {
        let Ok(file) = fs::File::open(path) else {
            return Vec::new();
        };
        let reader = BufReader::new(file);
        let mut out = Vec::new();
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<HistoryEntry>(trimmed) {
                out.push(entry);
            }
        }
        out
    }
}

fn load_entries(path: &Path, limit: usize) -> VecDeque<HistoryEntry> {
    let Ok(file) = fs::File::open(path) else {
        return VecDeque::new();
    };
    let reader = BufReader::new(file);
    let mut ring = VecDeque::with_capacity(limit);
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<HistoryEntry>(trimmed) {
            ring.push_front(entry);
            while ring.len() > limit {
                ring.pop_back();
            }
        }
    }
    ring
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_persists_and_trims_to_limit() {
        let dir = std::env::temp_dir().join(format!(
            "tinyquill_history_test_{}_{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let path = dir.join("history.jsonl");
        {
            let mut store = HistoryStore::open(path.clone(), 2);
            store.record("first", 100).unwrap();
            store.record("second", 200).unwrap();
            store.record("third", 300).unwrap();
            assert_eq!(store.latest().unwrap().text, "third");
            assert_eq!(store.recent(10).len(), 2);
            assert_eq!(store.get(1).unwrap().text, "second");
        }
        let reloaded = HistoryStore::open(path.clone(), 2);
        assert_eq!(reloaded.recent(10).len(), 2);
        assert_eq!(reloaded.latest().unwrap().text, "third");
        assert_eq!(reloaded.get(1).unwrap().text, "second");
        let _ = fs::remove_dir_all(&dir);
    }
}
