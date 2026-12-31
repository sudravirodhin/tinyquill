# TinyQuill

> **Experimental Branch (`experimental/macos-linux`)**: Includes experimental macOS & Linux CLI/IPC support and 3-OS GitHub Actions builds. See [EXPERIMENTAL.md](EXPERIMENTAL.md) for setup and testing instructions. `main` remains the primary Windows branch.

A lightweight, native Rust, 100% offline Windows system-tray dictation and per-app meeting transcription app powered by [tinyasr](https://github.com/dkaraush/tinyasr) (zero Electron, zero WebView, zero cloud telemetry).

## Features

### Dictation
- **100% offline speech-to-text** using `TelegramMessenger/TinyASR` (`en-ru-uk.tzf.gz`, Silero VAD, optional `tinypar.tpar` paragraphing).
- **Hold-to-talk & hands-free hotkey:** Hold `Ctrl+Win` (default; also `Right Alt` or `Ctrl+Shift+Space`) to dictate and release to paste at cursor (`trailing_space = true` by default). Quick double-tap locks hands-free mode (`Ctrl+Win` stops, `Esc` cancels). Virtual desktop shortcuts (`Ctrl+Win+Left/Right/D`) pass through untouched.
- **Warm 300 ms Pre-Roll + auto-recovery:** Defaults to a RAM-only ring buffer for instant ready chimes and zero clipped opening syllables, plus `350 ms` post-release `tail_hold_ms` and automatic WASAPI stream recovery across headset switches, USB unplugs, and sleep-wake. Toggle **Open on Press** from the tray to drop the persistent mic indicator when idle.
- **Clipboard-safe paste modes:** Default clipboard snapshot/restore + `Ctrl+V`, or optional `[paste] method = "type_unicode"` (`SendInput` with `KEYEVENTF_UNICODE`) so images or copied files on your clipboard are never touched.
- **Floating live overlay pill:** Click-through, non-focus-stealing topmost pill positioned on the active monitor with 6 anchor presets (`Bottom Center`, `Top Center`, and all four corners) and a trailing live word preview (`… most recent words`) snapped to word boundaries.
- **Custom dictionary & suggestions:** Auto-reloading `dictionary.txt` (canonical hotwords, `heard => Canonical` mappings, `!ignore` rules), conservative fuzzy/phonetic matching with span-swallowing and onset safeguards, 1-click tray **Suggestions**, and **Ignore Last Auto-Fix**.
- **Daily-driver controls:** **Start with Windows** tray toggle (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, no admin required), live `config.toml` hot-reload, **Open Log File**, and local JSONL transcript history.

### Per-App Meeting Mode (`Ctrl+Alt+M` / `Record Meeting >`)
- **Single-app isolation with zero virtual audio cables:** Uses native Windows 10 (build 20348+) / Windows 11 WASAPI Process Loopback (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`) to capture a single application's process tree (e.g., Discord, Teams, Zoom, Chrome, Edge, Firefox) so music, videos, and notifications from other apps stay out of your transcript. Includes an **All System Audio** fallback.
- **Multi-process & headset aware:** Resolves Electron/Chromium audio subprocesses to the app's root PID and scans both `Console` and `Communications` render endpoints.
- **Dual-stream verbatim Markdown:** Runs two concurrent `tinyasr::Session` streams sharing the loaded models (`[You]` + `[<App>]` or `[System]`) with wall-clock `[HH:MM:SS]` timestamps, crash-safe live flushing to `Documents\TinyQuill\Meetings\YYYY-MM-DD_HH-MM_<slug>.md`, and chronological re-sorting on stop. Zero audio files are written to disk.
- **Non-disruptive workflow:** `Ctrl+Win` dictation continues working mid-call without interrupting meeting capture. Shows a red tray dot, brief 2.5-second start/stop pill toasts, headphone earcons only, and a configurable 15-minute idle auto-stop (`idle_stop_minutes = 0` disables).

## Paths

- Config: `%APPDATA%\tinyquill\config.toml`
- Dictionary: `%APPDATA%\tinyquill\dictionary.txt` (auto-reloads on save; plain words, `heard => Canonical`, `!ignore`)
- Models: `%LOCALAPPDATA%\tinyquill\models\`
- History: `%LOCALAPPDATA%\tinyquill\history.jsonl`
- Suggestions: `%LOCALAPPDATA%\tinyquill\suggestions.json`
- Log: `%LOCALAPPDATA%\tinyquill\tinyquill.log`
- Meetings: `Documents\TinyQuill\Meetings\YYYY-MM-DD_HH-MM_<slug>.md`

## CLI Commands

- `tinyquill.exe` — launch system-tray app (auto-downloads models on first run)
- `tinyquill.exe --download-models` — download and unpack models to `%LOCALAPPDATA%\tinyquill\models\`
- `tinyquill.exe --transcribe-wav <path>` — transcribe a WAV file verbatim and print latency/RTF
- `tinyquill.exe --scan-suggestions` — scan `history.jsonl` against `dictionary.txt` for near-miss suggestions
- `tinyquill.exe --list-audio-apps` — list active WASAPI render audio sessions detected for Meeting Mode
- `tinyquill.exe --smoke-check` — verify config, earcon synthesis, and model loading

## Build

```powershell
cargo test
cargo build --release
```

## Roadmap

- Platform abstraction layer for macOS (CoreAudio Process Taps) and Linux (PipeWire) while keeping core config, dictionary, history, model, and ASR modules OS-agnostic.
- Automated release packaging via GitHub Actions and a multilingual model pack guide.

## License

Licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for third-party attributions.
