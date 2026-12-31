use crate::diarization::l2_normalize;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSpeaker {
    pub name: String,
    pub embedding: Vec<f32>,
    pub sample_count: usize,
}

/// Persistent store of frozen L2-normalized speaker voiceprints (zero audio stored on disk).
pub struct SpeakerStore {
    path: PathBuf,
    speakers: Vec<SavedSpeaker>,
}

impl SpeakerStore {
    pub fn open(path: PathBuf) -> Self {
        let speakers = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<SavedSpeaker>>(&raw).ok())
            .unwrap_or_default();
        Self { path, speakers }
    }

    pub fn speakers(&self) -> &[SavedSpeaker] {
        &self.speakers
    }

    /// Add or explicitly update a saved voiceprint (weighted L2-normalized centroid).
    /// Never called automatically during meetings so saved voiceprints stay frozen.
    pub fn upsert(
        &mut self,
        name: &str,
        mut embedding: Vec<f32>,
        sample_count: usize,
    ) -> Result<(), String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("speaker name cannot be empty".to_string());
        }
        if !l2_normalize(&mut embedding) {
            return Err("invalid speaker embedding (zero or non-finite)".to_string());
        }
        let weight = sample_count.max(1);
        if let Some(existing) = self
            .speakers
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(trimmed))
        {
            if existing.embedding.len() == embedding.len() {
                let old_w = existing.sample_count.max(1) as f32;
                let new_w = weight as f32;
                for (dst, &src) in existing.embedding.iter_mut().zip(embedding.iter()) {
                    *dst = *dst * old_w + src * new_w;
                }
                let _ = l2_normalize(&mut existing.embedding);
                existing.sample_count = existing.sample_count.saturating_add(weight);
            } else {
                existing.embedding = embedding;
                existing.sample_count = weight;
            }
            existing.name = trimmed.to_string();
        } else {
            self.speakers.push(SavedSpeaker {
                name: trimmed.to_string(),
                embedding,
                sample_count: weight,
            });
        }
        self.speakers
            .sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        self.save()
    }

    pub fn forget(&mut self, name: &str) -> Result<bool, String> {
        let trimmed = name.trim();
        let before = self.speakers.len();
        self.speakers
            .retain(|s| !s.name.eq_ignore_ascii_case(trimmed));
        let removed = self.speakers.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    fn save(&self) -> Result<(), String> {
        write_json_atomic(&self.path, &self.speakers)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LastMeetingSpeaker {
    pub label: String,
    pub embedding: Vec<f32>,
    pub turn_count: usize,
    pub sample_quotes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LastMeetingSpeakers {
    pub transcript_path: PathBuf,
    pub speakers: Vec<LastMeetingSpeaker>,
}

impl LastMeetingSpeakers {
    pub fn load(path: &Path) -> Option<Self> {
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_json_atomic(path, self)
    }
}

fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(value)
        .map_err(|e| format!("failed to serialize JSON: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("failed to replace {}: {e}", path.display()))?;
    Ok(())
}

/// Write an editable `label_speakers.txt` file listing each detected speaker with sample quotes.
pub fn write_label_template(path: &Path, last: &LastMeetingSpeakers) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let mut out = String::new();
    out.push_str("# TinyQuill — Label Last Meeting Speakers\n");
    out.push_str(&format!("# Transcript: {}\n", last.transcript_path.display()));
    out.push_str("#\n");
    out.push_str("# Type a name after `=>` and save this file.\n");
    out.push_str("# TinyQuill will save the voiceprint to speakers.json and rewrite the .md file.\n");
    out.push_str("# Leave a line blank after `=>` to keep its current label unchanged.\n\n");

    for spk in &last.speakers {
        out.push_str(&format!(
            "# {} ({} turn{})\n",
            spk.label,
            spk.turn_count,
            if spk.turn_count == 1 { "" } else { "s" }
        ));
        for q in &spk.sample_quotes {
            out.push_str(&format!("#   \"{q}\"\n"));
        }
        out.push_str(&format!("{} => \n\n", spk.label));
    }

    let tmp = path.with_extension("txt.tmp");
    fs::write(&tmp, out).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("failed to replace {}: {e}", path.display()))?;
    Ok(())
}

/// Parse non-comment `old_label => new_name` pairs from `label_speakers.txt`.
pub fn parse_label_file(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((left, right)) = trimmed.split_once("=>") {
            let old_label = left.trim();
            let new_name = right.trim();
            if !old_label.is_empty() && !new_name.is_empty() && new_name != old_label {
                out.push((old_label.to_string(), new_name.to_string()));
            }
        }
    }
    out
}

/// Atomically replace `**{old_label}:**` markers with `**{new_name}:**` in a meeting Markdown file.
pub fn rewrite_transcript_speaker_labels(
    transcript_path: &Path,
    mappings: &[(String, String)],
) -> Result<usize, String> {
    if mappings.is_empty() || !transcript_path.is_file() {
        return Ok(0);
    }
    let raw = fs::read_to_string(transcript_path)
        .map_err(|e| format!("failed to read {}: {e}", transcript_path.display()))?;
    let mut updated_lines = 0usize;
    let mut out = String::with_capacity(raw.len());
    for line in raw.split_inclusive('\n') {
        let mut replaced = line.to_string();
        for (old_label, new_name) in mappings {
            let needle = format!("**{old_label}:**");
            let replacement = format!("**{new_name}:**");
            if replaced.contains(&needle) {
                replaced = replaced.replace(&needle, &replacement);
                updated_lines += 1;
            }
        }
        out.push_str(&replaced);
    }
    if updated_lines == 0 {
        return Ok(0);
    }
    let tmp = transcript_path.with_extension("md.tmp");
    fs::write(&tmp, out).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, transcript_path)
        .map_err(|e| format!("failed to replace {}: {e}", transcript_path.display()))?;
    Ok(updated_lines)
}

/// Apply speaker label mappings to `SpeakerStore`, `last_meeting_speakers.json`, and the Markdown file.
/// Updates labels in place inside `LastMeetingSpeakers` so repeated saves are idempotent.
pub fn apply_speaker_labels(
    store: &mut SpeakerStore,
    last_path: &Path,
    mappings: &[(String, String)],
) -> Result<Vec<(String, String, usize)>, String> {
    if mappings.is_empty() {
        return Ok(Vec::new());
    }
    let mut last = LastMeetingSpeakers::load(last_path)
        .ok_or_else(|| "no recent diarized meeting found to label".to_string())?;
    let mut applied = Vec::new();
    let mut effective_mappings = Vec::new();

    for (old_label, new_name) in mappings {
        let Some(spk) = last
            .speakers
            .iter_mut()
            .find(|s| s.label.eq_ignore_ascii_case(old_label.trim()))
        else {
            continue;
        };
        let prev_label = spk.label.clone();
        if prev_label == *new_name {
            continue;
        }
        store.upsert(new_name, spk.embedding.clone(), spk.turn_count.max(1))?;
        spk.label = new_name.clone();
        effective_mappings.push((prev_label.clone(), new_name.clone()));
        applied.push((prev_label, new_name.clone(), 0usize));
    }

    if effective_mappings.is_empty() {
        return Ok(Vec::new());
    }

    let total_lines = rewrite_transcript_speaker_labels(&last.transcript_path, &effective_mappings)?;
    for item in &mut applied {
        item.2 = total_lines;
    }
    last.save(last_path)?;
    Ok(applied)
}

/// Tracks mtime changes to `label_speakers.txt` (mirroring `DictionaryManager`).
#[cfg_attr(not(windows), allow(dead_code))]
pub struct LabelFileWatcher {
    path: PathBuf,
    last_modified: Option<SystemTime>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl LabelFileWatcher {
    pub fn new(path: PathBuf) -> Self {
        let last_modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        Self {
            path,
            last_modified,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn mark_current(&mut self) {
        self.last_modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
    }

    pub fn check_and_apply(
        &mut self,
        store: &mut SpeakerStore,
        last_path: &Path,
    ) -> Result<Vec<(String, String, usize)>, String> {
        let modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if modified.is_none() || modified == self.last_modified {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&self.path)
            .map_err(|e| format!("failed to read {}: {e}", self.path.display()))?;
        self.last_modified = modified;
        let mappings = parse_label_file(&raw);
        if mappings.is_empty() {
            return Ok(Vec::new());
        }
        let applied = apply_speaker_labels(store, last_path, &mappings)?;
        if !applied.is_empty()
            && let Some(updated_last) = LastMeetingSpeakers::load(last_path)
        {
            let _ = write_label_template(&self.path, &updated_last);
            self.mark_current();
        }
        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "tinyquill_speakers_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn speaker_store_upsert_merge_forget_and_roundtrip() {
        let dir = temp_dir("store");
        let path = dir.join("speakers.json");
        let mut store = SpeakerStore::open(path.clone());
        store.upsert("Alice", vec![1.0, 0.0], 2).unwrap();
        store.upsert("alice", vec![0.0, 1.0], 2).unwrap();
        assert_eq!(store.speakers().len(), 1);
        assert_eq!(store.speakers()[0].sample_count, 4);
        assert!((store.speakers()[0].embedding[0] - store.speakers()[0].embedding[1]).abs() < 1e-5);

        let reloaded = SpeakerStore::open(path);
        assert_eq!(reloaded.speakers().len(), 1);
        assert_eq!(reloaded.speakers()[0].name, "alice");

        let mut mutable = reloaded;
        assert!(mutable.forget("ALICE").unwrap());
        assert!(!mutable.forget("ALICE").unwrap());
        assert!(mutable.speakers().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_label_file_ignores_comments_and_blanks() {
        let raw = "\
# comment
Speaker 1 => DM
Speaker 2 =>
Speaker 3 => Speaker 3
  Speaker 4  =>  Bard  
";
        assert_eq!(
            parse_label_file(raw),
            vec![
                ("Speaker 1".to_string(), "DM".to_string()),
                ("Speaker 4".to_string(), "Bard".to_string()),
            ]
        );
    }

    #[test]
    fn apply_speaker_labels_updates_store_rewrites_md_and_is_idempotent() {
        let dir = temp_dir("apply");
        let store_path = dir.join("speakers.json");
        let last_path = dir.join("last_meeting_speakers.json");
        let md_path = dir.join("call.md");

        fs::write(
            &md_path,
            "[10:00:01] **You:** Hi.\n[10:00:03] **Speaker 1:** Roll initiative.\n[10:00:06] **Speaker 1:** Go ahead.\n",
        )
        .unwrap();
        let last = LastMeetingSpeakers {
            transcript_path: md_path.clone(),
            speakers: vec![LastMeetingSpeaker {
                label: "Speaker 1".into(),
                embedding: vec![1.0, 0.0, 0.0],
                turn_count: 2,
                sample_quotes: vec!["Roll initiative.".into()],
            }],
        };
        last.save(&last_path).unwrap();

        let mut store = SpeakerStore::open(store_path);
        let mappings = vec![("Speaker 1".to_string(), "DM".to_string())];
        let applied = apply_speaker_labels(&mut store, &last_path, &mappings).unwrap();
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0].2, 2);
        assert_eq!(store.speakers().len(), 1);
        assert_eq!(store.speakers()[0].name, "DM");
        let md_after = fs::read_to_string(&md_path).unwrap();
        assert!(md_after.contains("**DM:** Roll initiative."));
        assert!(md_after.contains("**DM:** Go ahead."));
        assert!(!md_after.contains("**Speaker 1:**"));

        // Re-applying same stale mapping is a safe no-op.
        let second = apply_speaker_labels(&mut store, &last_path, &mappings).unwrap();
        assert!(second.is_empty());
        assert_eq!(store.speakers()[0].sample_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
