use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
#[cfg(windows)]
use windows::core::PCWSTR;
#[cfg(windows)]
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const EARCON_SAMPLE_RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Earcon {
    Ready,
    Locked,
    Done,
    Cancel,
}

#[derive(Clone)]
struct ToneSegment {
    freq_hz: f32,
    duration_ms: f32,
    gap_ms: f32,
    gain: f32,
}

struct EarconBuffers {
    volume: f32,
    ready_wav: Vec<u8>,
    locked_wav: Vec<u8>,
    done_wav: Vec<u8>,
    cancel_wav: Vec<u8>,
}

impl EarconBuffers {
    fn synthesize(volume: f32) -> Self {
        let vol = volume.clamp(0.0, 1.0);
        Self {
            volume: vol,
            ready_wav: build_earcon_wav(Earcon::Ready, vol),
            locked_wav: build_earcon_wav(Earcon::Locked, vol),
            done_wav: build_earcon_wav(Earcon::Done, vol),
            cancel_wav: build_earcon_wav(Earcon::Cancel, vol),
        }
    }

    fn get(&self, earcon: Earcon) -> &[u8] {
        match earcon {
            Earcon::Ready => &self.ready_wav,
            Earcon::Locked => &self.locked_wav,
            Earcon::Done => &self.done_wav,
            Earcon::Cancel => &self.cancel_wav,
        }
    }
}

/// Synthesizes and caches 44.1 kHz 16-bit mono WAV earcons in memory.
/// On Windows, in-flight `PlaySoundW` playback is halted under the buffer mutex before swapping
/// buffers on volume hot-reload so the OS mixer never reads freed memory.
/// On macOS/Linux, WAV files are cached under `$TMPDIR/tinyquill-earcons` and played on a single
/// background worker thread (`afplay` / `pw-play` / `paplay` / `aplay`) that reaps each child.
pub struct EarconPlayer {
    enabled: AtomicBool,
    buffers: Mutex<EarconBuffers>,
    #[cfg(not(windows))]
    player_tx: std::sync::mpsc::Sender<std::path::PathBuf>,
}

impl EarconPlayer {
    pub fn new(enabled: bool, volume: f32) -> Self {
        let buffers = EarconBuffers::synthesize(volume);
        #[cfg(not(windows))]
        let player_tx = {
            unix_audio::write_earcon_files(&buffers);
            unix_audio::spawn_player_thread()
        };
        Self {
            enabled: AtomicBool::new(enabled),
            buffers: Mutex::new(buffers),
            #[cfg(not(windows))]
            player_tx,
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn update(&self, enabled: bool, volume: f32) {
        self.enabled.store(enabled, Ordering::Relaxed);
        let vol = volume.clamp(0.0, 1.0);
        let mut guard = self.buffers.lock().unwrap();
        if (guard.volume - vol).abs() > 1e-4 {
            #[cfg(windows)]
            unsafe {
                // Halt any async in-flight playback before replacing the WAV buffers.
                let _ = PlaySoundW(PCWSTR::null(), None, Default::default());
            }
            let new_bufs = EarconBuffers::synthesize(vol);
            #[cfg(not(windows))]
            unix_audio::write_earcon_files(&new_bufs);
            *guard = new_bufs;
        }
    }

    pub fn play(&self, earcon: Earcon) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        #[cfg(windows)]
        {
            let guard = self.buffers.lock().unwrap();
            let wav = guard.get(earcon);
            if wav.len() < 44 {
                return;
            }
            unsafe {
                let _ = PlaySoundW(
                    PCWSTR(wav.as_ptr() as *const u16),
                    None,
                    SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
                );
            }
        }
        #[cfg(not(windows))]
        {
            let path = unix_audio::earcon_file_path(earcon);
            if !path.is_file() {
                let guard = self.buffers.lock().unwrap();
                unix_audio::write_earcon_files(&guard);
            }
            let _ = self.player_tx.send(path);
        }
    }

    pub fn wav_bytes(&self, earcon: Earcon) -> Vec<u8> {
        self.buffers.lock().unwrap().get(earcon).to_vec()
    }
}

#[cfg(not(windows))]
mod unix_audio {
    use super::{Earcon, EarconBuffers};
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, Sender};
    use std::thread;

    fn cache_dir() -> PathBuf {
        std::env::temp_dir().join("tinyquill-earcons")
    }

    pub fn earcon_file_path(earcon: Earcon) -> PathBuf {
        let name = match earcon {
            Earcon::Ready => "ready.wav",
            Earcon::Locked => "locked.wav",
            Earcon::Done => "done.wav",
            Earcon::Cancel => "cancel.wav",
        };
        cache_dir().join(name)
    }

    pub fn write_earcon_files(bufs: &EarconBuffers) {
        let dir = cache_dir();
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        for earcon in [Earcon::Ready, Earcon::Locked, Earcon::Done, Earcon::Cancel] {
            let path = earcon_file_path(earcon);
            let _ = fs::write(path, bufs.get(earcon));
        }
    }

    pub fn spawn_player_thread() -> Sender<PathBuf> {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let _ = thread::Builder::new()
            .name("tinyquill-earcon".into())
            .spawn(move || {
                while let Ok(path) = rx.recv() {
                    play_wav_file(&path);
                }
            });
        tx
    }

    #[cfg(target_os = "macos")]
    fn play_wav_file(path: &PathBuf) {
        let _ = Command::new("afplay")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    #[cfg(not(target_os = "macos"))]
    fn play_wav_file(path: &PathBuf) {
        static PLAYER: std::sync::OnceLock<Option<(&'static str, &'static [&'static str])>> =
            std::sync::OnceLock::new();
        let player = PLAYER.get_or_init(|| {
            let candidates: [(&'static str, &'static [&'static str]); 3] = [
                ("pw-play", &[]),
                ("paplay", &[]),
                ("aplay", &["-q"]),
            ];
            candidates
                .into_iter()
                .find(|(bin, _)| find_in_path(bin))
        });
        let Some((bin, args)) = player else {
            return;
        };
        let _ = Command::new(bin)
            .args(*args)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    #[cfg(not(target_os = "macos"))]
    fn find_in_path(bin: &str) -> bool {
        let Some(paths) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
    }
}

pub fn build_earcon_wav(earcon: Earcon, volume: f32) -> Vec<u8> {
    let segments = match earcon {
        Earcon::Ready => vec![
            ToneSegment { freq_hz: 587.33, duration_ms: 40.0, gap_ms: 5.0, gain: 0.9 },
            ToneSegment { freq_hz: 880.0, duration_ms: 45.0, gap_ms: 0.0, gain: 1.0 },
        ],
        Earcon::Locked => vec![
            ToneSegment { freq_hz: 587.33, duration_ms: 32.0, gap_ms: 5.0, gain: 0.85 },
            ToneSegment { freq_hz: 739.99, duration_ms: 32.0, gap_ms: 5.0, gain: 0.95 },
            ToneSegment { freq_hz: 880.0, duration_ms: 42.0, gap_ms: 0.0, gain: 1.0 },
        ],
        Earcon::Done => vec![
            ToneSegment { freq_hz: 659.25, duration_ms: 30.0, gap_ms: 4.0, gain: 0.85 },
            ToneSegment { freq_hz: 440.0, duration_ms: 35.0, gap_ms: 0.0, gain: 0.7 },
        ],
        Earcon::Cancel => vec![
            ToneSegment { freq_hz: 329.63, duration_ms: 32.0, gap_ms: 14.0, gain: 0.8 },
            ToneSegment { freq_hz: 293.66, duration_ms: 35.0, gap_ms: 0.0, gain: 0.7 },
        ],
    };
    synthesize_wav(&segments, volume.clamp(0.0, 1.0))
}

fn synthesize_wav(segments: &[ToneSegment], volume: f32) -> Vec<u8> {
    let sr = EARCON_SAMPLE_RATE as f32;
    let fade_samples = (sr * 0.008) as usize; // 8 ms cosine fade-in/out to prevent clicks
    let mut pcm: Vec<i16> = Vec::new();

    for seg in segments {
        let len = (sr * seg.duration_ms / 1000.0).round() as usize;
        let fade = fade_samples.min(len / 2);
        for i in 0..len {
            let env = if i < fade {
                0.5 * (1.0 - (PI * i as f32 / fade as f32).cos())
            } else if i >= len - fade {
                let rem = len - 1 - i;
                0.5 * (1.0 - (PI * rem as f32 / fade as f32).cos())
            } else {
                1.0
            };
            let t = i as f32 / sr;
            let s = (2.0 * PI * seg.freq_hz * t).sin() * env * seg.gain * volume;
            pcm.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        let gap = (sr * seg.gap_ms / 1000.0).round() as usize;
        pcm.resize(pcm.len() + gap, 0);
    }

    let data_bytes = (pcm.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&EARCON_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(EARCON_SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for sample in pcm {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earcon_wav_has_valid_header_and_no_clipping() {
        for earcon in [Earcon::Ready, Earcon::Locked, Earcon::Done, Earcon::Cancel] {
            let wav = build_earcon_wav(earcon, 0.25);
            assert!(wav.len() > 44);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[12..16], b"fmt ");
            assert_eq!(&wav[36..40], b"data");
            let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
            assert_eq!(data_len, wav.len() - 44);
            let mut max_abs = 0i32;
            for chunk in wav[44..].chunks_exact(2) {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
                max_abs = max_abs.max(s.abs());
            }
            assert!(max_abs > 1000 && max_abs < 12000, "unexpected peak {max_abs} for {earcon:?}");
            // Ends near zero due to fade-out envelope
            let last = i16::from_le_bytes([wav[wav.len() - 2], wav[wav.len() - 1]]);
            assert!(last.abs() < 200, "expected faded tail, got {last}");
        }
    }
}
