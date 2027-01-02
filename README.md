# TinyQuill

A free, no-frills, native Rust, 100% offline dictation and meeting-transcription tool with speaker diarization powered by [tinyasr](https://github.com/dkaraush/tinyasr) — Windows system-tray app, Android public beta (`arm64-v8a`), plus experimental macOS & Linux CLI/IPC support. Zero subscriptions, zero Electron/WebView, zero cloud telemetry, and open source for inspection.

## Quick Start (Download & Run)

### Windows (Recommended — Full Tray App & Meeting Mode)
1. Download `tinyquill-v0.2.0-windows-x86_64.zip` (or the latest `*-windows-x86_64.zip`) from [GitHub Releases](https://github.com/sudravirodhin/tinyquill/releases/latest) and extract it.
2. Double-click `tinyquill.exe`. Because binaries are currently unsigned, Windows SmartScreen may show *"Windows protected your PC"* — click **More info → Run anyway**.
3. On first launch, TinyQuill automatically downloads its offline speech models (~40 MB total) to `%LOCALAPPDATA%\tinyquill\models\`. Meeting Mode speaker diarization lazily downloads an additional ~25 MB ONNX model the first time you record a meeting.
4. Hold `Ctrl+Win` to dictate and release to paste (quick double-tap for hands-free; `Esc` cancels). Right-click the system tray icon for hotkeys, **Start with Windows**, **Dictionary**, and **Record Meeting** (`Ctrl+Alt+M`).

### macOS (Apple Silicon) & Linux (Experimental CLI / IPC Daemon)
- Download the matching `.tar.gz` from [GitHub Releases](https://github.com/sudravirodhin/tinyquill/releases/latest) and follow [EXPERIMENTAL.md](EXPERIMENTAL.md) (on macOS, run `xattr -d com.apple.quarantine ./tinyquill` for the unsigned build and grant Microphone + optional Accessibility permissions).

### Android (Public Beta — `arm64-v8a`, English STT-Only)
- Android releases ship independently on `android-v*` tags (keeping desktop `v*` releases as **Latest**): [TinyQuill Android Releases](https://github.com/sudravirodhin/tinyquill/releases?q=android-v).
- **What's included:** 100% offline English STT (~35 MB SHA-256 verified first-launch download), Wispr-style `56×56dp` floating square overlay + thumb-anchored recording pill with live IME lift & drag-to-bottom `✕` dismiss, browser/`contenteditable` paste support with `EXTRA_IS_SENSITIVE` clipboard privacy + 500 ms restore/clear, `dictionary.txt` + linked SAF file sync (Syncthing/Drive), 3-take **Teach Word**, **History**, and `RecognitionService` / `ACTION_RECOGNIZE_SPEECH`.
- **Sideload Quick Start (Android 9+, `arm64-v8a`, 16 KB aligned):**
  1. Download the signed `tinyquill-android-v*-arm64-v8a.apk`, tap to install, download models (~35 MB), and grant **Microphone**, **Display over other apps**, and **Battery → Unrestricted**.
  2. **Android 13+ Restricted Settings:** Tap **Accessibility** once, then open **Settings → Apps → TinyQuill → ⋮ → Allow restricted settings**, and return to **Settings → Accessibility → TinyQuill Dictation → ON**.
  3. **Android 16/17 Advanced Protection:** If Accessibility shows *"Restricted by Advanced Protection"*, turn off **Advanced Protection** under **Settings → Security & privacy → Advanced Protection** to allow sideloaded `AccessibilityService` access.
  4. **Obtainium:** Add `https://github.com/sudravirodhin/tinyquill` with tag filter regex `^android-v` and **Include prereleases** enabled.

## Features

### Dictation
- **100% offline speech-to-text** using `TelegramMessenger/TinyASR` (`en-ru-uk.tzf.gz`, Silero VAD, optional `tinypar.tpar` paragraphing).
- **Hold-to-talk & hands-free hotkey:** Hold `Ctrl+Win` (default; also `Right Alt` or `Ctrl+Shift+Space`) to dictate and release to paste at cursor (`trailing_space = true` by default). Quick double-tap locks hands-free mode (`Ctrl+Win` stops, `Esc` cancels). Virtual desktop shortcuts (`Ctrl+Win+Left/Right/D`) pass through untouched.
- **Warm 300 ms Pre-Roll + auto-recovery:** Defaults to a RAM-only ring buffer for instant ready chimes and zero clipped opening syllables, plus `350 ms` post-release `tail_hold_ms` and automatic WASAPI stream recovery across headset switches, USB unplugs, and sleep-wake. Toggle **Open on Press** from the tray to drop the persistent mic indicator when idle.
- **Clipboard-safe paste modes:** Default clipboard snapshot/restore + `Ctrl+V`, or optional `[paste] method = "type_unicode"` (`SendInput` with `KEYEVENTF_UNICODE`) so images or copied files on your clipboard are never touched.
- **Trailing ellipsis control:** Configurable `trailing_ellipsis = "period"` *(default)* | `"strip"` | `"keep"` in `config.toml` (auto hot-reloads; live preview strips pause `...` whenever mode is `"period"` or `"strip"`).
- **Floating live overlay pill:** Click-through, non-focus-stealing topmost pill positioned on the active monitor with 6 anchor presets (`Bottom Center`, `Top Center`, and all four corners) and a trailing live word preview (`… most recent words`) snapped to word boundaries.
- **Custom dictionary, Teach Word & suggestions:** Auto-reloading `dictionary.txt` (canonical hotwords, `heard => Canonical` mappings, `!ignore` rules), **Teach Word...** 3-take spoken pronunciation trainer (native tray dialog + `--teach [word]` CLI with dual hotword/raw `tinyasr` passes and collision warnings), conservative fuzzy/phonetic matching across both canonical words and taught aliases, 1-click tray **Suggestions**, and **Ignore Last Auto-Fix**.
- **Daily-driver controls:** **Start with Windows** tray toggle (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, no admin required), live `config.toml` hot-reload, **Open Log File**, and local JSONL transcript history.

### Per-App Meeting Mode (`Ctrl+Alt+M` / `Record Meeting >`)
- **Single-app isolation with zero virtual audio cables:** Uses native Windows 10 (build 20348+) / Windows 11 WASAPI Process Loopback (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`) to capture a single application's process tree (e.g., Discord, Teams, Zoom, Chrome, Edge, Firefox) so music, videos, and notifications from other apps stay out of your transcript. Includes an **All System Audio** fallback.
- **Multi-process & headset aware:** Resolves Electron/Chromium audio subprocesses to the app's root PID and scans both `Console` and `Communications` render endpoints.
- **Dual-stream verbatim Markdown:** Runs two concurrent `tinyasr::Session` streams sharing the loaded models (`[You]` + `[<App>]` or `[System]`) with wall-clock `[HH:MM:SS]` timestamps, crash-safe live flushing to `Documents\TinyQuill\Meetings\YYYY-MM-DD_HH-MM_<slug>.md`, and chronological re-sorting on stop. Zero audio files are written to disk.
- **Non-disruptive workflow:** `Ctrl+Win` dictation continues working mid-call without interrupting meeting capture. Shows a red tray dot, brief 2.5-second start/stop pill toasts, headphone earcons only, and a configurable 15-minute idle auto-stop (`idle_stop_minutes = 0` disables).
- **Offline speaker diarization (pure Rust, zero DLLs):** On first Meeting Mode start (`[meetings] diarization = true`), lazily downloads the Apache-2.0 WeSpeaker ResNet34-LM ONNX model (~25 MB) via pure-Rust `tract-onnx` (zero extra download for dictation-only users; graceful fallback to app label if offline). Labels turns live (`**You:**`, `**DM:**`, `**Speaker 1:**`, or app label fallback for `< 1 s` interjections > 3 s after the previous speaker), refines globally with average-linkage AHC on stop, and stores only frozen L2-normalized float voiceprints in `speakers.json` (zero audio saved). Use tray **Label Last Meeting Speakers** (opens editable `label_speakers.txt` with sample quotes) or CLI speaker commands to name voices across calls.

## Paths

- Config: `%APPDATA%\tinyquill\config.toml`
- Dictionary: `%APPDATA%\tinyquill\dictionary.txt` (auto-reloads on save; plain words, `heard => Canonical`, `!ignore`)
- Models: `%LOCALAPPDATA%\tinyquill\models\`
- History: `%LOCALAPPDATA%\tinyquill\history.jsonl`
- Suggestions: `%LOCALAPPDATA%\tinyquill\suggestions.json`
- Log: `%LOCALAPPDATA%\tinyquill\tinyquill.log`
- Speakers: `%APPDATA%\tinyquill\speakers.json` (frozen float voiceprints only; zero audio)
- Speaker Labeling: `%APPDATA%\tinyquill\label_speakers.txt`
- Meetings: `Documents\TinyQuill\Meetings\YYYY-MM-DD_HH-MM_<slug>.md`

## CLI Commands

- `tinyquill.exe` — launch system-tray app (auto-downloads models on first run)
- `tinyquill.exe --download-models [--with-diarization]` — download and unpack models to `%LOCALAPPDATA%\tinyquill\models\` (optionally include speaker-embedding model)
- `tinyquill.exe --transcribe-wav <path>` — transcribe a WAV file verbatim and print latency/RTF
- `tinyquill.exe --scan-suggestions` — scan `history.jsonl` against `dictionary.txt` for near-miss suggestions
- `tinyquill.exe --teach [word]` — record up to 3 spoken takes to teach a word's pronunciation into `dictionary.txt`
- `tinyquill.exe --list-audio-apps` — list active WASAPI render audio sessions detected for Meeting Mode
- `tinyquill.exe --label-speaker "<Speaker 1>" "<Name>"` — save voiceprint from the last meeting and rewrite labels in its `.md`
- `tinyquill.exe --enroll-speaker "<Name>" <path.wav>` — enroll a speaker voiceprint from a WAV sample
- `tinyquill.exe --list-speakers` — list saved voiceprints
- `tinyquill.exe --forget-speaker "<Name>"` — delete a saved voiceprint
- `tinyquill.exe --smoke-check` — verify config, earcon synthesis, and model loading

## Build

```powershell
cargo test
cargo build --release
```

## Roadmap

- Platform abstraction layer for macOS (CoreAudio Process Taps) and Linux (PipeWire) while keeping core config, dictionary, history, model, and ASR modules OS-agnostic.
- Code signing for Windows/macOS release binaries and a multilingual model pack guide.

## License

Licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for third-party attributions.

---

## Development Methodology & AI Disclosure

> **Disclosure — AI-Assisted Development:**  
> AI / LLMs were used in the development of this tool. I'm a developer by trade and worked on this with an LLM in my free time alongside testing and polish. Included here for transparency — the full desktop and Android source, build workflows, and tests are open to inspect.
