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

/// Global average-linkage agglomerative clustering pass run on meeting stop.
/// Merges early split speakers across all remote embedded turns, matches frozen saved voiceprints
/// 1-to-1 best-first, reassigns `< min_diarization_ms` turns via 3 s inheritance, and returns
/// `LastMeetingSpeaker` summaries (centroids + sample quotes only; zero audio stored).
pub fn refine_remote_utterances(
    utterances: &mut [MeetingUtterance],
    saved: &[SavedSpeaker],
    threshold: f32,
    fallback_label: &str,
) -> Vec<LastMeetingSpeaker> {
    // Collect indices of remote utterances carrying an embedding, ordered chronologically.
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

    // Start with one cluster per embedded turn.
    let mut clusters: Vec<Vec<usize>> = embedded_indices.iter().map(|&i| vec![i]).collect();

    // Average-linkage AHC: merge highest mean pairwise cosine pair while >= threshold.
    loop {
        if clusters.len() <= 1 {
            break;
        }
        let mut best_pair: Option<(usize, usize, f32)> = None;
        for a in 0..clusters.len() {
            for b in (a + 1)..clusters.len() {
                let mut sum_sim = 0.0f32;
                let mut pairs = 0usize;
                for &ia in &clusters[a] {
                    let Some(ea) = utterances[ia].embedding.as_deref() else {
                        continue;
                    };
                    for &ib in &clusters[b] {
                        let Some(eb) = utterances[ib].embedding.as_deref() else {
                            continue;
                        };
                        sum_sim += cosine_similarity(ea, eb);
                        pairs += 1;
                    }
                }
                if pairs == 0 {
                    continue;
                }
                let avg_sim = sum_sim / pairs as f32;
                if best_pair.is_none_or(|(_, _, prev)| avg_sim > prev) {
                    best_pair = Some((a, b, avg_sim));
                }
            }
        }
        let Some((a, b, sim)) = best_pair else {
            break;
        };
        if sim < threshold {
            break;
        }
        let merged = clusters.remove(b);
        clusters[a].extend(merged);
    }

    // Order clusters by earliest turn timestamp.
    clusters.sort_by_key(|members| {
        members
            .iter()
            .map(|&i| (utterances[i].offset_ms, utterances[i].seq))
            .min()
            .unwrap_or((u64::MAX, u64::MAX))
    });

    // Compute normalized centroids.
    let centroids: Vec<Vec<f32>> = clusters
        .iter()
        .map(|members| {
            let embs: Vec<&[f32]> = members
                .iter()
                .filter_map(|&i| utterances[i].embedding.as_deref())
                .collect();
            mean_normalized_embedding(&embs)
        })
        .collect();

    // Greedy 1-to-1 best-first matching of cluster centroids against frozen saved speakers.
    let mut candidate_matches: Vec<(usize, usize, f32)> = Vec::new();
    for (ci, centroid) in centroids.iter().enumerate() {
        for (si, spk) in saved.iter().enumerate() {
            let sim = cosine_similarity(centroid, &spk.embedding);
            if sim >= threshold {
                candidate_matches.push((ci, si, sim));
            }
        }
    }
    candidate_matches.sort_by(|a, b| b.2.total_cmp(&a.2));

    let mut cluster_labels: Vec<Option<String>> = vec![None; clusters.len()];
    let mut used_saved = vec![false; saved.len()];
    for (ci, si, _) in candidate_matches {
        if cluster_labels[ci].is_none() && !used_saved[si] {
            cluster_labels[ci] = Some(saved[si].name.clone());
            used_saved[si] = true;
        }
    }

    // Assign `Speaker N` to unmatched clusters, avoiding collisions with saved speaker names.
    let mut next_num = 1usize;
    let labels: Vec<String> = cluster_labels
        .into_iter()
        .map(|opt| {
            if let Some(name) = opt {
                name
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

    // Write refined speaker names onto embedded remote turns.
    for (ci, members) in clusters.iter().enumerate() {
        for &ui in members {
            utterances[ui].speaker = labels[ci].clone();
        }
    }

    // Re-apply 3 s inheritance chronologically for short non-embedded remote turns.
    let mut last_remote: Option<(String, u64)> = None;
    for ui in remote_indices {
        let start_ms = utterances[ui].offset_ms;
        let end_ms = utterances[ui].end_offset_ms.max(start_ms);
        if utterances[ui].embedding.is_some() {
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

    // Build summaries for `last_meeting_speakers.json` / `label_speakers.txt`.
    let mut summaries = Vec::with_capacity(clusters.len());
    for (ci, members) in clusters.iter().enumerate() {
        let mut sorted_members = members.clone();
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
            embedding: centroids[ci].clone(),
            turn_count: members.len(),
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
}
