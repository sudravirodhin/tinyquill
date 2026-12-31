use crate::meeting::MeetingUtterance;
use crate::speakers::{LastMeetingSpeaker, SavedSpeaker};
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::path::Path;
use std::sync::Arc;
use tract_onnx::prelude::*;

pub const SPEAKER_MODEL_NAME: &str = "wespeaker_en_voxceleb_resnet34_LM.onnx";
pub const SPEAKER_MODEL_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx";

const SAMPLE_RATE: f64 = 16_000.0;
const WIN_LEN: usize = 400; // 25 ms at 16 kHz
const WIN_SHIFT: usize = 160; // 10 ms at 16 kHz
const FFT_SIZE: usize = 512;
const MEL_BINS: usize = 80;
const MAX_EMBED_SAMPLES: usize = 12 * 16_000; // 12 s cap for bounded latency
const PRE_EMPHASIS: f32 = 0.97;

fn mel_scale(freq_hz: f64) -> f64 {
    1127.0 * (1.0 + freq_hz / 700.0).ln()
}

struct MelBank {
    first: usize,
    weights: Vec<f32>,
}

struct FbankState {
    window: [f32; WIN_LEN],
    mel_banks: Vec<MelBank>,
    twiddles: Vec<(f32, f32)>,
}

impl FbankState {
    fn new() -> Self {
        let mut window = [0.0f32; WIN_LEN];
        for (i, w) in window.iter_mut().enumerate() {
            // Hamming window matching WeSpeaker / Kaldi defaults
            *w = (0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (WIN_LEN - 1) as f64).cos())
                as f32;
        }
        let lo = mel_scale(20.0);
        let hi = mel_scale(7600.0);
        let delta = (hi - lo) / (MEL_BINS + 1) as f64;
        let num_fft_bins = FFT_SIZE / 2 + 1;
        let mut mel_banks = Vec::with_capacity(MEL_BINS);
        for b in 0..MEL_BINS {
            let l = lo + b as f64 * delta;
            let c = lo + (b + 1) as f64 * delta;
            let r = lo + (b + 2) as f64 * delta;
            let mut first = usize::MAX;
            let mut weights = Vec::new();
            for k in 0..num_fft_bins {
                let m = mel_scale(k as f64 * SAMPLE_RATE / FFT_SIZE as f64);
                if m > l && m < r {
                    if first == usize::MAX {
                        first = k;
                    }
                    let w = if m <= c {
                        (m - l) / (c - l)
                    } else {
                        (r - m) / (r - c)
                    };
                    weights.push(w as f32);
                }
            }
            if first == usize::MAX {
                first = 0;
            }
            mel_banks.push(MelBank { first, weights });
        }
        let mut twiddles = Vec::with_capacity(FFT_SIZE / 2);
        for k in 0..FFT_SIZE / 2 {
            let angle = -2.0 * PI * k as f32 / FFT_SIZE as f32;
            twiddles.push((angle.cos(), angle.sin()));
        }
        Self {
            window,
            mel_banks,
            twiddles,
        }
    }

    fn fft_512(&self, re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
        let mut j = 0usize;
        for i in 1..FFT_SIZE {
            let mut bit = FFT_SIZE >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2usize;
        while len <= FFT_SIZE {
            let half = len / 2;
            let step = FFT_SIZE / len;
            for start in (0..FFT_SIZE).step_by(len) {
                for k in 0..half {
                    let (tw_r, tw_i) = self.twiddles[k * step];
                    let a = start + k;
                    let b = a + half;
                    let tr = re[b] * tw_r - im[b] * tw_i;
                    let ti = re[b] * tw_i + im[b] * tw_r;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
    }
}

/// Compute Kaldi-compatible 80-bin log-mel filterbank features with per-utterance CMN.
/// Returns `(flattened_[T * 80], frame_count_T)`.
pub fn compute_kaldi_fbank_cmn(samples_16k: &[f32]) -> (Vec<f32>, usize) {
    if samples_16k.len() < WIN_LEN {
        return (Vec::new(), 0);
    }
    static STATE: std::sync::OnceLock<FbankState> = std::sync::OnceLock::new();
    let st = STATE.get_or_init(FbankState::new);

    let num_frames = (samples_16k.len() - WIN_LEN) / WIN_SHIFT + 1;
    let mut feats = vec![0.0f32; num_frames * MEL_BINS];
    let mut frame_buf = [0.0f32; WIN_LEN];
    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];
    let mut power = [0.0f32; FFT_SIZE / 2 + 1];

    for t in 0..num_frames {
        let start = t * WIN_SHIFT;
        let mut mean = 0.0f32;
        for (i, dst) in frame_buf.iter_mut().enumerate() {
            // Scale [-1, 1] float PCM to int16 amplitude range matching Kaldi/WeSpeaker defaults.
            let v = samples_16k[start + i] * 32768.0;
            *dst = v;
            mean += v;
        }
        mean /= WIN_LEN as f32;
        for v in &mut frame_buf {
            *v -= mean;
        }
        for i in (1..WIN_LEN).rev() {
            frame_buf[i] -= PRE_EMPHASIS * frame_buf[i - 1];
        }
        frame_buf[0] -= PRE_EMPHASIS * frame_buf[0];

        re.fill(0.0);
        im.fill(0.0);
        for i in 0..WIN_LEN {
            re[i] = frame_buf[i] * st.window[i];
        }
        st.fft_512(&mut re, &mut im);
        for k in 0..=FFT_SIZE / 2 {
            power[k] = re[k] * re[k] + im[k] * im[k];
        }

        let row = &mut feats[t * MEL_BINS..(t + 1) * MEL_BINS];
        for (b, bank) in st.mel_banks.iter().enumerate() {
            let energy: f32 = bank
                .weights
                .iter()
                .enumerate()
                .map(|(idx, &w)| w * power[bank.first + idx])
                .sum();
            row[b] = energy.max(1e-10).ln();
        }
    }

    // Per-utterance Cepstral Mean Normalization (CMN) across time axis per mel bin.
    if num_frames > 0 {
        let inv_t = 1.0 / num_frames as f32;
        for b in 0..MEL_BINS {
            let mut sum = 0.0f32;
            for t in 0..num_frames {
                sum += feats[t * MEL_BINS + b];
            }
            let mean = sum * inv_t;
            for t in 0..num_frames {
                feats[t * MEL_BINS + b] -= mean;
            }
        }
    }

    (feats, num_frames)
}

/// Normalize a vector to unit L2 length in place. Returns `false` if zero/non-finite.
pub fn l2_normalize(v: &mut [f32]) -> bool {
    let norm_sq: f32 = v.iter().map(|x| x * x).sum();
    if !norm_sq.is_finite() || norm_sq <= 1e-12 {
        return false;
    }
    let inv = 1.0 / norm_sq.sqrt();
    for x in v.iter_mut() {
        *x *= inv;
    }
    true
}

/// Cosine similarity between two vectors (assumes equal length; returns 0.0 on mismatch/zero).
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if !denom.is_finite() || denom <= 1e-12 {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

pub struct SpeakerEmbedder {
    plan: Arc<TypedRunnableModel>,
}

impl SpeakerEmbedder {
    pub fn load(path: &Path) -> Result<Arc<Self>, String> {
        let model = tract_onnx::onnx()
            .model_for_path(path)
            .map_err(|e| format!("failed to parse speaker ONNX {}: {e}", path.display()))?;

        // Check whether time axis is already symbolic; optimize first, falling back to typed runnable.
        let plan = model
            .clone()
            .into_optimized()
            .and_then(|m| m.into_runnable())
            .or_else(|e1| {
                tracing::debug!("tract optimize fallback ({e1}); trying typed runnable");
                model.into_typed().and_then(|m| m.into_runnable())
            })
            .map_err(|e| format!("failed to prepare speaker ONNX {}: {e}", path.display()))?;

        Ok(Arc::new(Self { plan }))
    }

    pub fn embed(&self, samples_16k: &[f32]) -> Result<Vec<f32>, String> {
        let slice = if samples_16k.len() > MAX_EMBED_SAMPLES {
            &samples_16k[..MAX_EMBED_SAMPLES]
        } else {
            samples_16k
        };
        let (feats, frames) = compute_kaldi_fbank_cmn(slice);
        if frames < 20 {
            return Err(format!("segment too short for speaker embedding ({frames} frames)"));
        }
        let tensor = Tensor::from_shape(&[1, frames, MEL_BINS], &feats)
            .map_err(|e| format!("failed to build fbank tensor: {e}"))?;
        let outputs = self
            .plan
            .run(tvec!(tensor.into()))
            .map_err(|e| format!("speaker embedding inference failed: {e}"))?;
        let first = outputs
            .first()
            .ok_or_else(|| "speaker model produced no outputs".to_string())?;
        let view = first
            .to_plain_array_view::<f32>()
            .map_err(|e| format!("failed to read speaker embedding output: {e}"))?;
        let mut emb: Vec<f32> = view.iter().copied().collect();
        if emb.is_empty() || !emb.iter().all(|v| v.is_finite()) {
            return Err("speaker embedding contained empty or non-finite values".to_string());
        }
        if !l2_normalize(&mut emb) {
            return Err("speaker embedding had near-zero norm".to_string());
        }
        Ok(emb)
    }
}

const SHORT_TURN_INHERIT_WINDOW_MS: u64 = 3_000;
const MAX_SAMPLE_QUOTES: usize = 2;
const MAX_QUOTE_CHARS: usize = 100;

struct OnlineCluster {
    label: String,
    sum: Vec<f32>,
    centroid: Vec<f32>,
    count: usize,
}

impl OnlineCluster {
    fn new(label: String, emb: &[f32]) -> Self {
        Self {
            label,
            sum: emb.to_vec(),
            centroid: emb.to_vec(),
            count: 1,
        }
    }

    fn push(&mut self, emb: &[f32]) {
        if self.sum.len() != emb.len() {
            return;
        }
        for (dst, &src) in self.sum.iter_mut().zip(emb.iter()) {
            *dst += src;
        }
        self.count += 1;
        let mut norm = self.sum.clone();
        if l2_normalize(&mut norm) {
            self.centroid = norm;
        }
    }
}

/// Live online speaker matcher for remote loopback audio turns.
/// Matches against frozen saved voiceprints first, then session clusters (`Speaker 1`, `Speaker 2`, ...).
pub struct OnlineDiarizer {
    saved: Vec<SavedSpeaker>,
    clusters: Vec<OnlineCluster>,
    threshold: f32,
    fallback_label: String,
    last_remote: Option<(String, u64)>,
    next_speaker_num: usize,
}

impl OnlineDiarizer {
    pub fn new(saved: Vec<SavedSpeaker>, threshold: f32, fallback_label: String) -> Self {
        Self {
            saved,
            clusters: Vec::new(),
            threshold,
            fallback_label,
            last_remote: None,
            next_speaker_num: 1,
        }
    }

    pub fn assign_live(&mut self, start_ms: u64, end_ms: u64, embedding: Option<&[f32]>) -> String {
        let Some(emb) = embedding else {
            return match &self.last_remote {
                Some((prev_label, prev_end))
                    if start_ms.saturating_sub(*prev_end) <= SHORT_TURN_INHERIT_WINDOW_MS =>
                {
                    let inherited = prev_label.clone();
                    self.last_remote = Some((inherited.clone(), end_ms));
                    inherited
                }
                _ => self.fallback_label.clone(),
            };
        };

        let best_saved = self
            .saved
            .iter()
            .map(|s| (&s.name, cosine_similarity(emb, &s.embedding)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((name, sim)) = best_saved
            && sim >= self.threshold
        {
            let label = name.clone();
            self.last_remote = Some((label.clone(), end_ms));
            return label;
        }

        let best_cluster = self
            .clusters
            .iter()
            .enumerate()
            .map(|(i, c)| (i, cosine_similarity(emb, &c.centroid)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let label = if let Some((idx, sim)) = best_cluster
            && sim >= self.threshold
        {
            self.clusters[idx].push(emb);
            self.clusters[idx].label.clone()
        } else {
            let label = self.alloc_speaker_label();
            self.clusters.push(OnlineCluster::new(label.clone(), emb));
            label
        };

        self.last_remote = Some((label.clone(), end_ms));
        label
    }

    fn alloc_speaker_label(&mut self) -> String {
        loop {
            let candidate = format!("Speaker {}", self.next_speaker_num);
            self.next_speaker_num += 1;
            let taken = self
                .saved
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&candidate));
            if !taken {
                return candidate;
            }
        }
    }
}

#[allow(dead_code)]
fn mean_normalized_embedding(embeddings: &[&[f32]]) -> Vec<f32> {
    let Some(first) = embeddings.first() else {
        return Vec::new();
    };
    let mut sum = vec![0.0f32; first.len()];
    for emb in embeddings {
        if emb.len() == sum.len() {
            for (dst, &src) in sum.iter_mut().zip(emb.iter()) {
                *dst += src;
            }
        }
    }
    let _ = l2_normalize(&mut sum);
    sum
}

fn truncate_quote(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_QUOTE_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(MAX_QUOTE_CHARS - 1).collect();
    out.push('…');
    out
}

fn dot_normalized(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| x * y)
        .sum::<f32>()
        .clamp(-1.0, 1.0)
}

/// Two-stage centroid-linkage agglomerative clustering run on meeting stop.
/// Stage 1 uses a maintained similarity matrix (O(N^2) merges) to group embedded remote turns
/// into tight Stage-1 clusters without recomputing pairwise cosines.
/// Stage 2 preserves saved voiceprints, selects major speakers adaptively, softly absorbs
/// nearby minor fragments into frozen Stage-1 centroids, routes unconfident orphans through
/// 3 s inheritance / app-label fallback, and returns `LastMeetingSpeaker` summaries.
pub fn refine_remote_utterances(
    utterances: &mut [MeetingUtterance],
    saved: &[SavedSpeaker],
    threshold: f32,
    fallback_label: &str,
) -> Vec<LastMeetingSpeaker> {
    // Collect indices of remote utterances ordered chronologically.
    let mut remote_indices: Vec<usize> = utterances
        .iter()
        .enumerate()
        .filter(|(_, u)| !u.is_local_mic)
        .map(|(i, _)| i)
        .collect();
    remote_indices.sort_by_key(|&i| (utterances[i].offset_ms, utterances[i].seq));

    let embedded_indices: Vec<usize> = remote_indices
        .iter()
        .copied()
        .filter(|&i| utterances[i].embedding.is_some())
        .collect();

    if embedded_indices.is_empty() {
        return Vec::new();
    }

    // Stage 1: Fast O(N^2) centroid-linkage AHC with a maintained similarity matrix.
    let n = embedded_indices.len();
    let mut sums: Vec<Vec<f32>> = Vec::with_capacity(n);
    let mut centroids: Vec<Vec<f32>> = Vec::with_capacity(n);
    let mut members: Vec<Vec<usize>> = Vec::with_capacity(n);
    for &ui in &embedded_indices {
        let mut norm_emb = utterances[ui].embedding.clone().unwrap_or_default();
        let _ = l2_normalize(&mut norm_emb);
        sums.push(norm_emb.clone());
        centroids.push(norm_emb);
        members.push(vec![ui]);
    }
    let mut active = vec![true; n];

    let mut sim = vec![-2.0f32; n * n];
    let mut best_j = vec![usize::MAX; n];
    let mut best_sim = vec![-2.0f32; n];
    for i in 0..n {
        for j in (i + 1)..n {
            let v = dot_normalized(&centroids[i], &centroids[j]);
            sim[i * n + j] = v;
            sim[j * n + i] = v;
            if v > best_sim[i] {
                best_sim[i] = v;
                best_j[i] = j;
            }
            if v > best_sim[j] {
                best_sim[j] = v;
                best_j[j] = i;
            }
        }
    }

    loop {
        let mut best_i = usize::MAX;
        let mut max_s = -2.0f32;
        for i in 0..n {
            if active[i] && best_j[i] != usize::MAX && best_sim[i] > max_s {
                max_s = best_sim[i];
                best_i = i;
            }
        }
        if best_i == usize::MAX || max_s < threshold {
            break;
        }
        let j = best_j[best_i];
        let (a, b) = (best_i.min(j), best_i.max(j));
        active[b] = false;

        if sums[a].len() == sums[b].len() {
            let sb = std::mem::take(&mut sums[b]);
            for (dst, src) in sums[a].iter_mut().zip(sb.iter()) {
                *dst += *src;
            }
            let mut new_centroid = sums[a].clone();
            if l2_normalize(&mut new_centroid) {
                centroids[a] = new_centroid;
            }
        }
        let mb = std::mem::take(&mut members[b]);
        members[a].extend(mb);

        let mut bj_a = usize::MAX;
        let mut bs_a = -2.0f32;
        for k in 0..n {
            if !active[k] || k == a {
                continue;
            }
            let v = dot_normalized(&centroids[a], &centroids[k]);
            sim[a * n + k] = v;
            sim[k * n + a] = v;
            if v > bs_a {
                bs_a = v;
                bj_a = k;
            }
            if best_j[k] == a || best_j[k] == b {
                let mut bk = usize::MAX;
                let mut bsk = -2.0f32;
                let row = k * n;
                for m in 0..n {
                    if !active[m] || m == k {
                        continue;
                    }
                    let val = sim[row + m];
                    if val > bsk {
                        bsk = val;
                        bk = m;
                    }
                }
                best_j[k] = bk;
                best_sim[k] = bsk;
            } else if v > best_sim[k] {
                best_j[k] = a;
                best_sim[k] = v;
            }
        }
        best_j[a] = bj_a;
        best_sim[a] = bs_a;
    }

    struct StageCluster {
        members: Vec<usize>,
        centroid: Vec<f32>,
        saved_name: Option<String>,
    }

    let mut stage1: Vec<StageCluster> = (0..n)
        .filter(|&i| active[i])
        .map(|i| StageCluster {
            members: std::mem::take(&mut members[i]),
            centroid: std::mem::take(&mut centroids[i]),
            saved_name: None,
        })
        .collect();

    // Stage 2: Greedy 1-to-1 best-first matching of Stage-1 centroids against frozen saved speakers.
    let mut candidate_matches: Vec<(usize, usize, f32)> = Vec::new();
    for (ci, cl) in stage1.iter().enumerate() {
        for (si, spk) in saved.iter().enumerate() {
            let s = cosine_similarity(&cl.centroid, &spk.embedding);
            if s >= threshold {
                candidate_matches.push((ci, si, s));
            }
        }
    }
    candidate_matches.sort_by(|a, b| b.2.total_cmp(&a.2));

    let mut used_saved = vec![false; saved.len()];
    for (ci, si, _) in candidate_matches {
        if stage1[ci].saved_name.is_none() && !used_saved[si] {
            stage1[ci].saved_name = Some(saved[si].name.clone());
            used_saved[si] = true;
        }
    }

    let min_major_turns = if n < 20 { 1 } else { (n / 100).clamp(3, 5) };
    let mut majors: Vec<StageCluster> = Vec::new();
    let mut minors: Vec<StageCluster> = Vec::new();
    for cl in stage1 {
        if cl.saved_name.is_some() || cl.members.len() >= min_major_turns {
            majors.push(cl);
        } else {
            minors.push(cl);
        }
    }
    if majors.is_empty() {
        majors = minors;
        minors = Vec::new();
    }

    // Soft absorption pass into frozen Stage-1 major centroids (no centroid drift from noisy clips).
    let soft_threshold = (threshold - 0.10).max(0.35);
    for minor in minors {
        let best_major = majors
            .iter()
            .enumerate()
            .map(|(mi, maj)| (mi, cosine_similarity(&minor.centroid, &maj.centroid)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((mi, s)) = best_major
            && s >= soft_threshold
        {
            majors[mi].members.extend(minor.members);
        }
    }

    // Order major clusters chronologically by earliest turn timestamp.
    majors.sort_by_key(|cl| {
        cl.members
            .iter()
            .map(|&i| (utterances[i].offset_ms, utterances[i].seq))
            .min()
            .unwrap_or((u64::MAX, u64::MAX))
    });

    // Assign `Speaker N` to unmatched clusters, avoiding collisions with saved speaker names.
    let mut next_num = 1usize;
    let labels: Vec<String> = majors
        .iter()
        .map(|cl| {
            if let Some(ref name) = cl.saved_name {
                name.clone()
            } else {
                loop {
                    let cand = format!("Speaker {next_num}");
                    next_num += 1;
                    if !saved.iter().any(|s| s.name.eq_ignore_ascii_case(&cand)) {
                        return cand;
                    }
                }
            }
        })
        .collect();

    // Write refined speaker names onto attributed embedded remote turns.
    let mut attributed = vec![false; utterances.len()];
    for (ci, cl) in majors.iter().enumerate() {
        for &ui in &cl.members {
            utterances[ui].speaker = labels[ci].clone();
            attributed[ui] = true;
        }
    }

    // Re-apply 3 s inheritance chronologically for short non-embedded and orphan remote turns.
    let mut last_remote: Option<(String, u64)> = None;
    for ui in remote_indices {
        let start_ms = utterances[ui].offset_ms;
        let end_ms = utterances[ui].end_offset_ms.max(start_ms);
        if attributed[ui] {
            last_remote = Some((utterances[ui].speaker.clone(), end_ms));
        } else {
            let assigned = match &last_remote {
                Some((prev_label, prev_end))
                    if start_ms.saturating_sub(*prev_end) <= SHORT_TURN_INHERIT_WINDOW_MS =>
                {
                    let inherited = prev_label.clone();
                    last_remote = Some((inherited.clone(), end_ms));
                    inherited
                }
                _ => fallback_label.to_string(),
            };
            utterances[ui].speaker = assigned;
        }
    }

    // Build summaries for `last_meeting_speakers.json` / `label_speakers.txt` from majors only.
    let mut summaries = Vec::with_capacity(majors.len());
    for (ci, cl) in majors.iter().enumerate() {
        let mut sorted_members = cl.members.clone();
        sorted_members.sort_by_key(|&i| (utterances[i].offset_ms, utterances[i].seq));
        let mut quotes: Vec<String> = Vec::new();
        for &ui in &sorted_members {
            if quotes.len() >= MAX_SAMPLE_QUOTES {
                break;
            }
            let q = truncate_quote(&utterances[ui].text);
            if !q.is_empty() {
                quotes.push(q);
            }
        }
        summaries.push(LastMeetingSpeaker {
            label: labels[ci].clone(),
            embedding: cl.centroid.clone(),
            turn_count: cl.members.len(),
            sample_quotes: quotes,
        });
    }
    summaries
}

#[derive(Default)]
pub struct AudioRingBuffer {
    samples: VecDeque<f32>,
    cap: usize,
    start_sample: u64,
}

impl AudioRingBuffer {
    pub fn new(duration_seconds: usize) -> Self {
        let cap = duration_seconds.max(1) * 16_000;
        Self {
            samples: VecDeque::with_capacity(cap),
            cap,
            start_sample: 0,
        }
    }

    pub fn push(&mut self, chunk: &[f32]) {
        if chunk.len() >= self.cap {
            let skip = chunk.len() - self.cap;
            self.start_sample += self.samples.len() as u64 + skip as u64;
            self.samples.clear();
            self.samples.extend(&chunk[skip..]);
            return;
        }
        let overflow = (self.samples.len() + chunk.len()).saturating_sub(self.cap);
        for _ in 0..overflow {
            self.samples.pop_front();
        }
        self.start_sample += overflow as u64;
        self.samples.extend(chunk);
    }

    pub fn slice_ms(&self, start_ms: u64, end_ms: u64) -> Option<Vec<f32>> {
        if end_ms <= start_ms {
            return None;
        }
        let abs_start = start_ms.saturating_mul(16);
        let abs_end = end_ms.saturating_mul(16);
        let buf_end = self.start_sample + self.samples.len() as u64;
        let clamped_start = abs_start.max(self.start_sample);
        let clamped_end = abs_end.min(buf_end);
        if clamped_end <= clamped_start {
            return None;
        }
        let lo = (clamped_start - self.start_sample) as usize;
        let hi = (clamped_end - self.start_sample) as usize;
        Some(self.samples.range(lo..hi).copied().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_voice(freq_hz: f32, formant_hz: f32, duration_s: f32, phase_offset: f32) -> Vec<f32> {
        let n = (duration_s * 16_000.0) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / 16_000.0 + phase_offset;
                let f0 = (2.0 * PI * freq_hz * t).sin();
                let h2 = 0.55 * (2.0 * PI * freq_hz * 2.0 * t).sin();
                let h3 = 0.30 * (2.0 * PI * freq_hz * 3.0 * t).sin();
                let fm = 0.35 * (2.0 * PI * formant_hz * t).sin();
                let env = 0.5 + 0.5 * (2.0 * PI * 3.2 * t).sin();
                (0.28 * env * (f0 + h2 + h3 + fm)).clamp(-1.0, 1.0)
            })
            .collect()
    }

    #[test]
    fn kaldi_fbank_cmn_produces_zero_mean_80_bins() {
        let wav = synth_voice(140.0, 520.0, 1.0, 0.0);
        let (feats, frames) = compute_kaldi_fbank_cmn(&wav);
        assert!(frames >= 95 && frames <= 102, "frames={frames}");
        assert_eq!(feats.len(), frames * MEL_BINS);
        assert!(feats.iter().all(|v| v.is_finite()));
        for b in 0..MEL_BINS {
            let mean: f32 = (0..frames).map(|t| feats[t * MEL_BINS + b]).sum::<f32>() / frames as f32;
            assert!(mean.abs() < 1e-4, "bin {b} mean={mean}");
        }
    }

    #[test]
    #[ignore = "requires local wespeaker_en_voxceleb_resnet34_LM.onnx model file"]
    fn probe_real_wespeaker_onnx() {
        let model_path = crate::config::models_dir().join(SPEAKER_MODEL_NAME);
        let t0 = std::time::Instant::now();
        let embedder = SpeakerEmbedder::load(&model_path).expect("load WeSpeaker ONNX");
        println!("loaded {} in {} ms", model_path.display(), t0.elapsed().as_millis());

        let a1 = synth_voice(125.0, 480.0, 2.0, 0.0);
        let a2 = synth_voice(126.0, 485.0, 2.0, 0.37);
        let b1 = synth_voice(235.0, 1180.0, 2.0, 0.11);

        let te = std::time::Instant::now();
        let ea1 = embedder.embed(&a1).expect("embed a1");
        let ms_a1 = te.elapsed().as_millis();
        let ea2 = embedder.embed(&a2).expect("embed a2");
        let eb1 = embedder.embed(&b1).expect("embed b1");

        let sim_same = cosine_similarity(&ea1, &ea2);
        let sim_diff = cosine_similarity(&ea1, &eb1);
        println!(
            "dim={} infer={}ms sim(A1,A2)={sim_same:.4} sim(A1,B1)={sim_diff:.4}",
            ea1.len(),
            ms_a1
        );
        assert!(!ea1.is_empty());
        assert!(sim_same > sim_diff, "expected same={sim_same} > diff={sim_diff}");
    }

    #[test]
    fn online_diarizer_inherits_short_turns_within_3s_and_falls_back_beyond() {
        let saved = vec![SavedSpeaker {
            name: "Alice".into(),
            embedding: vec![1.0, 0.0, 0.0],
            sample_count: 3,
        }];
        let mut d = OnlineDiarizer::new(saved, 0.6, "Discord".into());

        // Turn matches saved speaker.
        assert_eq!(d.assign_live(0, 2000, Some(&[0.98, 0.2, 0.0])), "Alice");
        // Short turn 1.5 s later inherits Alice.
        assert_eq!(d.assign_live(3500, 4000, None), "Alice");
        // Short turn 5 s later falls back to app label.
        assert_eq!(d.assign_live(9500, 10000, None), "Discord");
        // New speaker gets Speaker 1.
        assert_eq!(d.assign_live(12000, 14000, Some(&[0.0, 1.0, 0.0])), "Speaker 1");
    }

    #[test]
    fn global_ahc_merges_split_speakers_and_matches_frozen_saved_voiceprints() {
        let saved = vec![SavedSpeaker {
            name: "DM".into(),
            embedding: vec![1.0, 0.0, 0.0],
            sample_count: 2,
        }];
        let mut turns = vec![
            MeetingUtterance {
                offset_ms: 0,
                end_offset_ms: 2000,
                seq: 1,
                speaker: "You".into(),
                is_local_mic: true,
                text: "Hello everyone.".into(),
                embedding: None,
            },
            MeetingUtterance {
                offset_ms: 2100,
                end_offset_ms: 4100,
                seq: 2,
                speaker: "Speaker 9".into(),
                is_local_mic: false,
                text: "Welcome to the dungeon.".into(),
                embedding: Some(vec![0.99, 0.14, 0.0]),
            },
            MeetingUtterance {
                offset_ms: 4500,
                end_offset_ms: 4900,
                seq: 3,
                speaker: "Discord".into(),
                is_local_mic: false,
                text: "Yeah.".into(),
                embedding: None,
            },
            MeetingUtterance {
                offset_ms: 6000,
                end_offset_ms: 8500,
                seq: 4,
                speaker: "Speaker 2".into(),
                is_local_mic: false,
                text: "I inspect the door.".into(),
                embedding: Some(vec![0.0, 0.99, 0.14]),
            },
            MeetingUtterance {
                offset_ms: 10000,
                end_offset_ms: 12000,
                seq: 5,
                speaker: "Speaker 3".into(),
                is_local_mic: false,
                text: "Roll for perception.".into(),
                embedding: Some(vec![0.98, 0.18, 0.0]),
            },
        ];

        let summary = refine_remote_utterances(&mut turns, &saved, 0.70, "Discord");
        assert_eq!(turns[0].speaker, "You");
        assert_eq!(turns[1].speaker, "DM");
        assert_eq!(turns[2].speaker, "DM"); // inherited within 3 s
        assert_eq!(turns[3].speaker, "Speaker 1");
        assert_eq!(turns[4].speaker, "DM"); // merged back into DM cluster
        assert_eq!(summary.len(), 2);
        assert_eq!(summary[0].label, "DM");
        assert_eq!(summary[0].turn_count, 2);
        assert_eq!(summary[1].label, "Speaker 1");
        assert_eq!(summary[1].turn_count, 1);
    }

    fn xorshift64(state: &mut u64) -> f32 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        ((x >> 40) as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0
    }

    #[test]
    fn centroid_ahc_absorbs_soft_fragments_preserves_saved_and_falls_back_orphans() {
        let saved_vec = vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        let saved = vec![SavedSpeaker {
            name: "Cameo".into(),
            embedding: saved_vec.clone(),
            sample_count: 5,
        }];
        let mut turns = Vec::new();
        let mut seq = 1u64;
        let mut t_ms = 0u64;
        let mut push_turn = |emb: Vec<f32>, text: &str, gap_ms: u64| -> usize {
            t_ms += gap_ms;
            let idx = turns.len();
            turns.push(MeetingUtterance {
                offset_ms: t_ms,
                end_offset_ms: t_ms + 1500,
                seq,
                speaker: "Discord".into(),
                is_local_mic: false,
                text: text.into(),
                embedding: Some(emb),
            });
            seq += 1;
            t_ms += 1500;
            idx
        };

        // 3 recurring speakers x 12 turns each (36 turns -> min_major_turns = 3)
        for _ in 0..12 {
            push_turn(vec![0.99, 0.10, 0.0, 0.0, 0.0, 0.0, 0.0], "Alpha line", 4000);
            push_turn(vec![0.0, 0.99, 0.10, 0.0, 0.0, 0.0, 0.0], "Beta line", 4000);
            push_turn(vec![0.0, 0.10, 0.99, 0.0, 0.0, 0.0, 0.0], "Gamma line", 4000);
        }
        // Soft noisy fragment for Alpha (cosine ~0.49 >= 0.45 soft threshold, < 0.55 main threshold)
        // on its own orthogonal noise axis (dim 6) so it does not pre-merge with noise orphans.
        let soft_idx = push_turn(vec![0.49, 0.0, 0.0, 0.0, 0.0, 0.0, 0.87], "Alpha noisy", 5000);
        // Saved speaker appearing only once (must be preserved despite < min_major_turns)
        let cameo_idx = push_turn(saved_vec, "Cameo hello", 5000);
        // Two orthogonal 1-turn noise orphans > 3 s after prior turn
        let orphan1_idx = push_turn(vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0], "Noise one", 5000);
        let orphan2_idx = push_turn(vec![0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], "Noise two", 5000);

        assert_eq!(turns.len(), 40);
        let summary = refine_remote_utterances(&mut turns, &saved, 0.55, "Discord");

        assert_eq!(summary.len(), 4, "expected 3 majors + 1 saved cameo");
        assert_eq!(turns[cameo_idx].speaker, "Cameo");
        assert_eq!(turns[soft_idx].speaker, "Speaker 1");
        assert_eq!(turns[orphan1_idx].speaker, "Discord");
        assert_eq!(turns[orphan2_idx].speaker, "Discord");

        // Verify frozen Stage-1 centroid on Speaker 1 was NOT drifted by the soft fragment.
        let s1 = summary.iter().find(|s| s.label == "Speaker 1").unwrap();
        assert_eq!(s1.turn_count, 13);
        assert!(
            s1.embedding[6].abs() < 1e-4,
            "frozen centroid drifted: {}",
            s1.embedding[6]
        );
        assert!(summary.iter().any(|s| s.label == "Cameo" && s.turn_count == 1));
    }

    #[test]
    fn centroid_ahc_handles_1600_turns_quickly() {
        const DIM: usize = 256;
        const SPEAKERS: usize = 6;
        let mut bases = vec![vec![0.0f32; DIM]; SPEAKERS];
        for (s, base) in bases.iter_mut().enumerate() {
            let start = s * 32;
            for d in start..(start + 32) {
                base[d] = 1.0;
            }
            assert!(l2_normalize(base));
        }

        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut turns = Vec::with_capacity(1600);
        let mut t_ms = 0u64;

        // 1,550 turns across 6 speakers (~0.80 cosine to speaker base; ~0.64 pairwise).
        for i in 0..1550usize {
            let spk = i % SPEAKERS;
            let mut noise = vec![0.0f32; DIM];
            for d in 0..DIM {
                noise[d] = xorshift64(&mut rng);
            }
            assert!(l2_normalize(&mut noise));
            let mut emb = vec![0.0f32; DIM];
            for d in 0..DIM {
                emb[d] = 0.80 * bases[spk][d] + 0.60 * noise[d];
            }
            assert!(l2_normalize(&mut emb));
            turns.push(MeetingUtterance {
                offset_ms: t_ms,
                end_offset_ms: t_ms + 1500,
                seq: i as u64 + 1,
                speaker: "Discord".into(),
                is_local_mic: false,
                text: format!("Turn {i}"),
                embedding: Some(emb),
            });
            t_ms += 6000;
        }

        // 50 orthogonal 1-turn noise vectors in unused dims 192..256.
        for j in 0..50usize {
            let mut emb = vec![0.0f32; DIM];
            let d = 192 + (j % 64);
            emb[d] = if j < 64 { 1.0 } else { -1.0 };
            turns.push(MeetingUtterance {
                offset_ms: t_ms,
                end_offset_ms: t_ms + 1200,
                seq: 1551 + j as u64,
                speaker: "Discord".into(),
                is_local_mic: false,
                text: format!("Noise {j}"),
                embedding: Some(emb),
            });
            t_ms += 6000;
        }

        let start = std::time::Instant::now();
        let summary = refine_remote_utterances(&mut turns, &[], 0.55, "Discord");
        let elapsed_ms = start.elapsed().as_millis();
        println!("centroid_ahc_handles_1600_turns_quickly: {} clusters in {} ms", summary.len(), elapsed_ms);

        assert_eq!(summary.len(), SPEAKERS);
        let limit_ms = if cfg!(debug_assertions) { 30_000 } else { 5_000 };
        assert!(
            elapsed_ms < limit_ms,
            "expected < {limit_ms} ms for 1600 turns, got {elapsed_ms} ms"
        );
    }
}
