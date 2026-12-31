A free, no-frills, native Rust, 100% offline dictation and meeting-transcription app with speaker diarization powered by [tinyasr](https://github.com/dkaraush/tinyasr) (zero subscriptions, zero Electron/WebView, zero cloud telemetry, open source for inspection). All three platform builds are compiled and unit-tested with `RUSTFLAGS=-D warnings` in GitHub Actions.

## What's New in v0.1.1

- **Fast two-stage centroid-linkage speaker diarization:** Replaces pairwise average-linkage clustering ($O(N^3 \cdot D)$) with a maintained-matrix $O(N^2)$ centroid-linkage AHC pass, cutting finalization for 3-hour meetings from minutes to under a second.
- **Much cleaner speaker labels on group calls:** Lowers default `diarization_threshold` from `0.58` to `0.55`, adaptively selects major speakers while preserving all saved voiceprints in `speakers.json`, softly absorbs nearby noisy fragments into frozen Stage-1 centroids (no centroid drift), and routes remaining unconfident 1–2 turn clips through 3 s inheritance / app-label fallback instead of spawning hundreds of singleton speakers.
- **Non-blocking Meeting Mode finalization:** Moves `MeetingRecorder::stop()` onto a background worker thread with a `"Finalizing meeting..."` indicator (still joins cleanly on `Quit` / window close so transcripts are never truncated).
- **Fixed tray-menu re-entrancy crash (`0xc0000409`):** Releases `APP`'s `RefCell` borrow before `TrackPopupMenu` pumps nested Win32 messages and guards against concurrent menu opens.

## Downloads

| Platform | Asset | Status |
| --- | --- | --- |
| Windows (`x86_64`) | `tinyquill-<tag>-windows-x86_64.zip` | Full native system tray, floating overlay pill, and per-app WASAPI Meeting Mode |
| macOS (Apple Silicon / `arm64`) | `tinyquill-<tag>-macos-arm64.tar.gz` | Experimental CLI (`--dictate`) and IPC shortcut daemon (`--daemon` / `--toggle`) |
| Linux (`x86_64`) | `tinyquill-<tag>-linux-x86_64.tar.gz` | Experimental CLI (`--dictate`), IPC daemon, and PipeWire/PulseAudio loopback |
| Checksums | `SHA256SUMS.txt` | SHA-256 digests for all three release archives |

## Windows Quick Start

1. Download `tinyquill-<tag>-windows-x86_64.zip` and extract it to a folder you'd like to keep.
2. Double-click `tinyquill.exe`. Because binaries are currently unsigned, Windows SmartScreen may show *"Windows protected your PC"* — click **More info → Run anyway**.
3. On first launch, TinyQuill automatically downloads its offline speech models (~40 MB total) to `%LOCALAPPDATA%\tinyquill\models\`. Meeting Mode speaker diarization lazily downloads an additional ~25 MB ONNX model the first time you record a meeting.
4. **Dictate:** Hold `Ctrl+Win` to speak and release to paste at cursor (quick double-tap locks hands-free mode; `Esc` cancels).
5. **Meeting Mode:** Press `Ctrl+Alt+M` or right-click the system tray icon → **Record Meeting** to capture a single app plus your microphone into chronological Markdown. Right-click the tray icon for hotkeys, **Start with Windows**, **Dictionary**, and **Label Last Meeting Speakers**.

## macOS (Apple Silicon) & Linux Quick Start (Experimental)

Extract the matching `.tar.gz` archive and follow `EXPERIMENTAL.md` (included inside the archive and in the repository):

- **macOS (Apple Silicon):**
  ```bash
  tar -xzf tinyquill-*-macos-arm64.tar.gz
  cd tinyquill-macos-arm64
  xattr -d com.apple.quarantine ./tinyquill
  chmod +x ./tinyquill
  ./tinyquill --download-models
  ./tinyquill --smoke-check
  ```
  Grant **Microphone** permission to your terminal/TinyQuill in System Settings → Privacy & Security. **Accessibility** permission is optional (needed only for auto-paste via `osascript`; otherwise transcripts are copied to the clipboard for `Cmd+V`).
- **Linux (`x86_64`):** Install runtime clipboard/paste tools (`wl-clipboard` + `wtype` on Wayland, or `xclip` + `xdotool` on X11) and optionally `pipewire-utils` / `pulseaudio-utils`, then run `./tinyquill --download-models` and `./tinyquill --smoke-check`.

See `EXPERIMENTAL.md` for global shortcut bindings (Shortcuts/Raycast/Hammerspoon on macOS; Hyprland/GNOME/KDE/Sway on Linux), mic-only meeting recording, and platform feature matrix.

## Highlights

- **100% offline speech-to-text:** `TelegramMessenger/TinyASR` (`en-ru-uk.tzf.gz`), Silero VAD, and optional `tinypar.tpar` paragraphing.
- **Instant-ready dictation:** Warm 300 ms RAM pre-roll, automatic WASAPI stream recovery across headset switches and sleep/wake, and configurable `tail_hold_ms`.
- **Clipboard-safe paste modes:** Default clipboard snapshot/restore with `Ctrl+V`, or optional `[paste] method = "type_unicode"` (`SendInput`) so copied images/files stay intact.
- **Custom dictionary & suggestions:** Hot-reloading `dictionary.txt` (plain words, `heard => Canonical`, `!ignore`), conservative fuzzy/phonetic matching, and `--scan-suggestions` / tray **Suggestions**.
- **Trailing ellipsis control:** Configurable `trailing_ellipsis = "period" | "strip" | "keep"` in `config.toml` (auto hot-reloads and cleans live previews).
- **Per-app Windows Meeting Mode & offline speaker diarization:** Native WASAPI Process Loopback captures a single app without virtual audio cables, running dual concurrent streams into Markdown. Pure-Rust `tract-onnx` + WeSpeaker ResNet34-LM (~25 MB lazy download; zero DLLs, zero audio saved) labels speakers live, refines with AHC on stop, and saves only frozen float voiceprints in `speakers.json`.
- **Experimental macOS & Linux CLI / IPC daemon:** Interactive `--dictate`, bindable `--daemon` / `--toggle` / `--cancel` / `--status`, and `--record-meeting --mic-only` (plus experimental PipeWire/PulseAudio loopback on Linux).

## Verify Checksums

- **Windows (PowerShell):**
  ```powershell
  Get-FileHash tinyquill-<tag>-windows-x86_64.zip -Algorithm SHA256
  ```
- **Linux:**
  ```bash
  sha256sum -c SHA256SUMS.txt
  ```
- **macOS:**
  ```bash
  shasum -a 256 -c SHA256SUMS.txt
  ```

## Feedback & Bug Reports

Please open an issue at https://github.com/sudravirodhin/tinyquill/issues and include:

1. Your OS version (and on Linux: distro, Wayland vs. X11, PipeWire vs. PulseAudio).
2. Output of `tinyquill --smoke-check` (and `--list-audio-apps` if testing Meeting Mode).
3. Any relevant error lines from your log file (`%LOCALAPPDATA%\tinyquill\tinyquill.log` on Windows, `~/.local/share/tinyquill/tinyquill.log` on Linux, or `~/Library/Application Support/tinyquill/` on macOS).
