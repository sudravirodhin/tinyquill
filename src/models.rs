use crate::config::Config;
use crate::diarization::{SPEAKER_MODEL_NAME, SPEAKER_MODEL_URL};
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const HF_MODELS_BASE: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/";
pub const VAD_ARCHIVE: &str = "silero_vad.onnx.gz";
pub const PARA_ARCHIVE: &str = "tinypar.tpar.gz";

#[derive(Debug, Clone)]
pub struct ModelPaths {
    pub asr: PathBuf,
    pub vad: PathBuf,
    pub para: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub file_name: String,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub done: bool,
}

fn uncompressed_name(archive: &str) -> &str {
    archive.strip_suffix(".gz").unwrap_or(archive)
}

pub fn model_paths(models_dir: &Path, cfg: &Config) -> ModelPaths {
    let asr = models_dir.join(uncompressed_name(&cfg.model_pack));
    let vad = models_dir.join(uncompressed_name(VAD_ARCHIVE));
    let para = cfg
        .enable_paragraphing
        .then(|| models_dir.join(uncompressed_name(PARA_ARCHIVE)));
    ModelPaths { asr, vad, para }
}

pub fn ensure_models<F>(
    models_dir: &Path,
    cfg: &Config,
    mut on_progress: F,
) -> Result<ModelPaths, String>
where
    F: FnMut(DownloadProgress),
{
    fs::create_dir_all(models_dir)
        .map_err(|e| format!("failed to create {}: {e}", models_dir.display()))?;

    let mut targets = vec![cfg.model_pack.as_str(), VAD_ARCHIVE];
    if cfg.enable_paragraphing {
        targets.push(PARA_ARCHIVE);
    }

    for archive in targets {
        let dest = models_dir.join(uncompressed_name(archive));
        if dest.is_file() && fs::metadata(&dest).map(|m| m.len() > 0).unwrap_or(false) {
            continue;
        }
        download_and_gunzip(archive, &dest, &mut on_progress)?;
    }

    Ok(model_paths(models_dir, cfg))
}

pub fn speaker_model_path(models_dir: &Path) -> PathBuf {
    models_dir.join(SPEAKER_MODEL_NAME)
}

/// Download the raw Apache-2.0 ONNX speaker-embedding model if absent (lazy-loaded on Meeting Mode).
pub fn ensure_speaker_model<F>(models_dir: &Path, mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(DownloadProgress),
{
    fs::create_dir_all(models_dir)
        .map_err(|e| format!("failed to create {}: {e}", models_dir.display()))?;
    let dest = speaker_model_path(models_dir);
    if dest.is_file() && fs::metadata(&dest).map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(dest);
    }

    tracing::info!("downloading {SPEAKER_MODEL_URL} -> {}", dest.display());
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(120))
        .build();
    let resp = agent
        .get(SPEAKER_MODEL_URL)
        .call()
        .map_err(|e| format!("download failed for {SPEAKER_MODEL_URL}: {e}"))?;
    let total = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok());

    on_progress(DownloadProgress {
        file_name: SPEAKER_MODEL_NAME.to_string(),
        bytes_downloaded: 0,
        total_bytes: total,
        done: false,
    });

    let tmp_path = dest.with_extension("onnx.tmp");
    let result = (|| -> Result<(), String> {
        let mut reader = CountingReader {
            inner: resp.into_reader(),
            downloaded: 0,
            total,
            last_reported: 0,
            file_name: SPEAKER_MODEL_NAME.to_string(),
            on_progress: |p| on_progress(p),
        };
        let out_file = File::create(&tmp_path)
            .map_err(|e| format!("failed to create {}: {e}", tmp_path.display()))?;
        let mut writer = BufWriter::new(out_file);
        io::copy(&mut reader, &mut writer)
            .map_err(|e| format!("failed to write {SPEAKER_MODEL_NAME}: {e}"))?;
        writer
            .flush()
            .map_err(|e| format!("failed to flush {}: {e}", tmp_path.display()))?;
        drop(writer);
        if dest.exists() {
            let _ = fs::remove_file(&dest);
        }
        fs::rename(&tmp_path, &dest)
            .map_err(|e| format!("failed to move {} -> {}: {e}", tmp_path.display(), dest.display()))?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result?;
    Ok(dest)
}

struct CountingReader<R, F> {
    inner: R,
    downloaded: u64,
    total: Option<u64>,
    last_reported: u64,
    file_name: String,
    on_progress: F,
}

impl<R: Read, F: FnMut(DownloadProgress)> Read for CountingReader<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.downloaded += n as u64;
        if self.downloaded - self.last_reported >= 256 * 1024 || n == 0 {
            self.last_reported = self.downloaded;
            (self.on_progress)(DownloadProgress {
                file_name: self.file_name.clone(),
                bytes_downloaded: self.downloaded,
                total_bytes: self.total,
                done: n == 0,
            });
        }
        Ok(n)
    }
}

fn download_and_gunzip<F>(archive: &str, dest: &Path, on_progress: &mut F) -> Result<(), String>
where
    F: FnMut(DownloadProgress),
{
    let url = format!("{HF_MODELS_BASE}{archive}");
    tracing::info!("downloading {url} -> {}", dest.display());

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(120))
        .build();

    let resp = agent
        .get(&url)
        .call()
        .map_err(|e| format!("download failed for {url}: {e}"))?;

    let total = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok());

    on_progress(DownloadProgress {
        file_name: archive.to_string(),
        bytes_downloaded: 0,
        total_bytes: total,
        done: false,
    });

    let tmp_path = dest.with_extension("tmp");
    let result = (|| -> Result<(), String> {
        let reader = CountingReader {
            inner: resp.into_reader(),
            downloaded: 0,
            total,
            last_reported: 0,
            file_name: archive.to_string(),
            on_progress: |p| on_progress(p),
        };
        let mut decoder = GzDecoder::new(reader);
        let out_file = File::create(&tmp_path)
            .map_err(|e| format!("failed to create {}: {e}", tmp_path.display()))?;
        let mut writer = BufWriter::new(out_file);
        io::copy(&mut decoder, &mut writer)
            .map_err(|e| format!("failed to decompress {archive}: {e}"))?;
        writer
            .flush()
            .map_err(|e| format!("failed to flush {}: {e}", tmp_path.display()))?;
        drop(writer);
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
        fs::rename(&tmp_path, dest)
            .map_err(|e| format!("failed to move {} -> {}: {e}", tmp_path.display(), dest.display()))?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

pub fn load_models(
    paths: &ModelPaths,
    threads: usize,
    enable_paragraphing: bool,
) -> Result<Arc<tinyasr::Models>, String> {
    let mut models = tinyasr::Models::load_file(&paths.asr, &paths.vad)
        .map_err(|e| format!("tinyasr Models::load_file failed: {e}"))?;
    models.set_threads(threads.clamp(1, 16));
    if enable_paragraphing {
        if let Some(para_path) = &paths.para {
            if para_path.is_file() {
                models
                    .set_para_file(Some(para_path.as_path()))
                    .map_err(|e| format!("tinyasr set_para_file failed: {e}"))?;
            }
        }
    }
    Ok(Arc::new(models))
}
