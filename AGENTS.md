# TinyQuill — Agent Instructions

**Purpose:** Lightweight native Rust, offline-first Windows system-tray dictation and meeting-transcription app powered by `dkaraush/tinyasr` (`Apache-2.0`; Silero VAD `MIT`; zero Electron/WebView).

## Hard Rules

1. **Public OSS hygiene:** Never commit work/company names, internal acronyms, tokens, or personal AppData contents into this repository. Personal `config.toml` and `dictionary.txt` live strictly in `%APPDATA%\tinyquill\`.
2. **Never run `git push`** without explicit user approval.
3. **Stop running binary before release builds:** `Get-Process tinyquill -ErrorAction SilentlyContinue | Stop-Process -Force` before `cargo build --release` (Windows locks running `.exe` files).
4. **Zero warnings bar:** Keep both `cargo test` and `cargo build --release` at **0 compiler warnings**.

## Architecture & Invariants

- **OS-agnostic core (`crates/core/`):** Pure-Rust `tinyquill-core` workspace crate (`asr.rs`, `config_types.rs`, `dictionary.rs`, `history.rs`, `resampler.rs`, `teach.rs`) with zero OS/`cpal`/`tract-onnx`/`ureq`/`dirs` imports. Desktop `src/` keeps thin platform wrappers and `src/errors.rs` (`MicErrorInfo`).
- **Android STT-only app (`android/`):** Standalone `android/native/` JNI crate (`[workspace]` opt-out so `panic = "abort"` never conflicts with desktop `cargo test`, 16 KB ELF aligned `arm64-v8a` `.so`) + Kotlin/Jetpack Compose app (`com.sudravirodhin.tinyquill`, `minSdk 28`, `compileSdk 36`, `targetSdk 35`). Releases publish independently on `android-v*` tags via `.github/workflows/android-release.yml` (keeping desktop `v*` as `Latest`).
- **English model pack:** MUST remain `en-ru-uk.tzf.gz` (`tinyasr` only treats English as primary in `en-ru-uk`, not `en-es-it-pt`).
- **Audio & meeting capture (`src/audio/mic.rs`, `src/audio/loopback.rs`, `src/meeting.rs`):** WASAPI `cpal::Stream` is `!Send` on Windows; keep it owned on its dedicated thread with multi-subscriber fan-out (`SubscriberId`) so dictation and Meeting Mode share the mic concurrently. `src/audio/loopback.rs` captures per-app WASAPI Process Loopback (or `All System Audio` fallback) on an MTA COM thread with wall-clock silence padding; `src/meeting.rs` runs dual `tinyasr::Session` streams into chronological Markdown.
- **Startup & config (`src/startup.rs`, `src/config.rs`):** `src/startup.rs` manages `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\TinyQuill` (no admin). `ConfigManager` hot-reloads `config.toml` live without resetting hotkey state on unrelated edits.
- **Earcons (`src/audio/earcon.rs`):** Pre-rendered 44.1 kHz WAV `Vec<u8>` buffers must stay allocated for process lifetime (`PlaySoundW(SND_MEMORY | SND_ASYNC)`).
- **Hotkey hook (`src/hotkey.rs`):** Keep `HotkeyStateMachine` pure and unit-testable. `WH_KEYBOARD_LL` must never block. Suppress Windows Start Menu via unassigned VK `0xE8` + `TINYQUILL_EXTRA_INFO`. **Never** call `notify_manual_stop()` on hotkey-driven cancels or `TranscriptDone` (breaks double-tap `Ctrl+Win` hands-free lock).
- **Overlay pill (`src/overlay.rs`):** Click-through `WS_EX_NOACTIVATE | WS_EX_TRANSPARENT` GDI window positioned from the foreground monitor's `MONITORINFO.rcWork` (supports negative coordinates on left/top monitors).

## Commands

```powershell
cargo test --workspace
cargo build --release
cargo test --manifest-path android/native/Cargo.toml
.\target\release\tinyquill.exe --smoke-check
.\target\release\tinyquill.exe --list-audio-apps
.\target\release\tinyquill.exe --scan-suggestions
.\target\release\tinyquill.exe --transcribe-wav <path.wav>
```
